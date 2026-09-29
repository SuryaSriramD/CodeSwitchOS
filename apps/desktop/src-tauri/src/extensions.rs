//! Local, immutable VSIX packages. Archive members are never extracted or
//! executed during installation. Browser execution is an exact native allowlist.
use super::DesktopState;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{File, OpenOptions},
    io::{Cursor, Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tauri::State;
static GATE: Mutex<()> = Mutex::new(());
const ARCHIVE_MAX: u64 = 16 * 1024 * 1024;
const FILE_MAX: u64 = 4 * 1024 * 1024;
const EXECUTABLE_MAX: u64 = 8 * 1024 * 1024;
const TOTAL_MAX: u64 = 64 * 1024 * 1024;
struct BrowserProfile {
    name: &'static str,
    id: &'static str,
    version: &'static str,
    hash: &'static str,
}
const BROWSER_PROFILES: &[BrowserProfile] = &[
    BrowserProfile {
        name: "codeswitch-demo-v1",
        id: "codeswitchos.demo-language",
        version: "0.1.0",
        hash: "44b99c0e4de72867f14ce0af9ae2ee043b04b2ae197435219aefa15b0d5b81f7",
    },
    BrowserProfile {
        name: "prettier-web-12.4.0",
        id: "esbenp.prettier-vscode",
        version: "12.4.0",
        hash: "fb730ea4306d09cdc0a3aaa9e9baae28058cc97a4fbfce8b056b377a0639a9fe",
    },
    BrowserProfile {
        name: "yaml-web-1.24.0",
        id: "redhat.vscode-yaml",
        version: "1.24.0",
        hash: "0668758312a7fa6beda259ca5a6849d90c5d519df6415edbe246c135e06d7168",
    },
];
type Result<T> = std::result::Result<T, String>;
fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionInspection {
    pub id: String,
    pub version: String,
    pub display_name: String,
    pub hash: String,
    pub compatible: bool,
    pub reasons: Vec<String>,
    pub capabilities: Vec<String>,
    pub archive_bytes: u64,
    pub unpacked_bytes: u64,
}
struct Package {
    view: ExtensionInspection,
    manifest: Value,
    files: BTreeMap<String, Vec<u8>>,
    profile: &'static str,
    browser_entry: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledExtension {
    pub id: String,
    pub enabled: bool,
    pub selected_hash: String,
    pub versions: Vec<ExtensionInspection>,
    #[serde(default)]
    pub activation_generation: Option<String>,
}
#[derive(Default, Serialize, Deserialize)]
struct Catalog {
    entries: Vec<InstalledExtension>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionRuntime {
    pub id: String,
    pub version: String,
    pub hash: String,
    pub manifest: Value,
    pub assets: BTreeMap<String, Value>,
    pub profile: String,
    pub activation_generation: String,
    pub browser_entry: Option<String>,
    pub files: Vec<ExtensionAsset>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionAsset {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    pub mime_type: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssetRequest {
    id: String,
    hash: String,
    activation_generation: String,
    path: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InspectRequest {
    path: PathBuf,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstallRequest {
    path: PathBuf,
    expected_hash: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangeRequest {
    id: String,
    action: Change,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Change {
    Enable,
    Disable,
    SelectVersion { hash: String },
    Uninstall,
}

fn safe_member(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 1024
        && !name.starts_with('/')
        && !name.contains(['\\', ':', '\0'])
        && !name.chars().any(char::is_control)
        && name
            .trim_end_matches('/')
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..")
}
fn asset_path(path: &str) -> Result<String> {
    let path = path.strip_prefix("./").unwrap_or(path);
    if !safe_member(path) || path.ends_with('/') {
        return Err("Unsupported extension asset path.".into());
    }
    Ok(format!("extension/{path}"))
}
fn browser_path(files: &BTreeMap<String, Vec<u8>>, path: &str) -> Result<String> {
    let path = asset_path(path)?;
    let path = if files.contains_key(&path) {
        path
    } else if files.contains_key(&format!("{path}.js")) {
        format!("{path}.js")
    } else {
        return Err("Browser entry is missing".into());
    };
    Ok(path.strip_prefix("extension/").unwrap().into())
}
fn member_limit(profile: Option<&BrowserProfile>, path: &str) -> u64 {
    if profile.is_some()
        && [".js", ".cjs", ".mjs", ".wasm"]
            .iter()
            .any(|suffix| path.ends_with(suffix))
    {
        EXECUTABLE_MAX
    } else {
        FILE_MAX
    }
}
fn mime_type(path: &str) -> &'static str {
    match path
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "js" | "cjs" | "mjs" => "application/javascript",
        "json" | "map" => "application/json",
        "wasm" => "application/wasm",
        "css" => "text/css",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "txt" | "md" => "text/plain",
        _ => "application/octet-stream",
    }
}
fn read_file(path: &Path) -> Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(error)?;
    let metadata = file.metadata().map_err(error)?;
    if !metadata.is_file() || metadata.len() > ARCHIVE_MAX {
        return Err("Choose a local VSIX file smaller than 16 MiB.".into());
    }
    let mut bytes = Vec::new();
    file.take(ARCHIVE_MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    if bytes.len() as u64 > ARCHIVE_MAX {
        return Err("VSIX grew beyond the supported limit.".into());
    }
    Ok(bytes)
}
fn inspect(bytes: &[u8]) -> Result<Package> {
    if bytes.len() as u64 > ARCHIVE_MAX {
        return Err("VSIX exceeds 16 MiB.".into());
    }
    let archive_hash = hash(bytes);
    let profile = BROWSER_PROFILES
        .iter()
        .find(|profile| profile.hash == archive_hash);
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(error)?;
    if archive.len() > 4096 {
        return Err("VSIX has too many entries.".into());
    }
    let mut files = BTreeMap::new();
    let mut spellings = BTreeSet::new();
    let mut total = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(error)?;
        let name = entry.name().to_owned();
        if !safe_member(&name) || !spellings.insert(name.trim_end_matches('/').to_lowercase()) {
            return Err("VSIX contains traversal, duplicate, or case-colliding paths.".into());
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| ![0, 0o100000, 0o040000].contains(&(mode & 0o170000)))
        {
            return Err("VSIX symlinks and special files are unsupported.".into());
        }
        if entry.is_dir() {
            continue;
        }
        if !name.starts_with("extension/")
            && name != "extension.vsixmanifest"
            && name != "[Content_Types].xml"
        {
            return Err("VSIX contains an unexpected archive root.".into());
        }
        let file_max = member_limit(profile, &name);
        if entry.size() > file_max || entry.size() > entry.compressed_size().max(1) * 200 {
            return Err("VSIX entry exceeds the size or compression-ratio limit.".into());
        }
        total = total
            .checked_add(entry.size())
            .ok_or("VSIX size overflow")?;
        if total > TOTAL_MAX {
            return Err("VSIX expands beyond 64 MiB.".into());
        }
        let mut data = Vec::new();
        entry
            .by_ref()
            .take(file_max + 1)
            .read_to_end(&mut data)
            .map_err(error)?;
        if data.len() as u64 != entry.size() {
            return Err("VSIX entry length or integrity is invalid.".into());
        }
        files.insert(name, data);
    }
    let manifest: Value = serde_json::from_slice(
        files
            .get("extension/package.json")
            .ok_or("VSIX lacks extension/package.json")?,
    )
    .map_err(error)?;
    let field = |name: &str| {
        manifest
            .get(name)
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty() && v.len() <= 200)
            .map(str::to_owned)
            .ok_or_else(|| format!("Invalid extension {name}."))
    };
    let name = field("name")?;
    let publisher = field("publisher")?;
    let version = field("version")?;
    if ![&name, &publisher].iter().all(|s| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    }) || !version
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
    {
        return Err("Invalid extension identity.".into());
    }
    let id = format!("{publisher}.{name}");
    let mut reasons = Vec::new();
    let mut capabilities = Vec::new();
    if manifest
        .pointer("/engines/vscode")
        .and_then(Value::as_str)
        .is_none()
    {
        reasons.push("Missing VS Code engine declaration.".into());
    }
    for dependency in ["extensionDependencies", "extensionPack"] {
        if manifest
            .get(dependency)
            .and_then(Value::as_array)
            .is_some_and(|v| !v.is_empty())
        {
            reasons.push(format!(
                "{dependency} requires unsupported dependency activation."
            ));
        }
    }
    if manifest.get("enabledApiProposals").is_some() {
        reasons.push("Proposed APIs are unsupported.".into());
    }
    if let Some(platform) = manifest
        .pointer("/__metadata/targetPlatform")
        .and_then(Value::as_str)
    {
        if platform != "universal" && platform != "undefined" {
            reasons.push(format!(
                "Platform-specific extension ({platform}) is unsupported."
            ));
        }
    }
    if let Some(xml) = files.get("extension.vsixmanifest") {
        let xml = String::from_utf8_lossy(xml);
        if xml.contains("TargetPlatform=") && !xml.contains("TargetPlatform=\"universal\"") {
            reasons.push("Platform-specific VSIX is unsupported.".into());
        }
    }
    let qualified = profile.is_some_and(|profile| profile.id == id && profile.version == version);
    let expanded = qualified && profile.is_some_and(|profile| profile.name != "codeswitch-demo-v1");
    if let Some(contributes) = manifest.get("contributes").and_then(Value::as_object) {
        for (kind, items) in contributes {
            if expanded
                && [
                    "configuration",
                    "configurationDefaults",
                    "commands",
                    "jsonValidation",
                ]
                .contains(&kind.as_str())
            {
                let valid = match kind.as_str() {
                    "configuration" => {
                        items.is_object() || items.as_array().is_some_and(|a| a.len() <= 128)
                    }
                    "configurationDefaults" => items.is_object(),
                    _ => items.as_array().is_some_and(|a| a.len() <= 128),
                };
                if !valid {
                    return Err("Invalid qualified contribution.".into());
                }
                capabilities.push(kind.clone());
                continue;
            }
            if !["themes", "languages", "grammars", "snippets"].contains(&kind.as_str()) {
                reasons.push(format!("Contribution '{kind}' is unsupported."));
                continue;
            }
            let Some(items) = items.as_array().filter(|a| a.len() <= 128) else {
                return Err("Invalid or excessive contribution list.".into());
            };
            if !items.is_empty() {
                capabilities.push(kind.clone());
            }
            for item in items {
                if kind != "languages" {
                    let path = asset_path(
                        item.get("path")
                            .and_then(Value::as_str)
                            .ok_or("Missing contribution path")?,
                    )?;
                    let data = files.get(&path).ok_or("Contribution asset is missing")?;
                    let value: Value = serde_json::from_slice(data).map_err(|_| {
                        "Only JSON theme, grammar and snippet assets are supported."
                    })?;
                    if kind == "themes" && value.get("include").is_some() {
                        reasons.push("Themes with external include files are unsupported.".into());
                    }
                } else if let Some(configuration) = item.get("configuration") {
                    if expanded {
                        let path = asset_path(
                            configuration
                                .as_str()
                                .ok_or("Invalid language configuration path")?,
                        )?;
                        if !files.contains_key(&path) {
                            return Err("Language configuration asset is missing".into());
                        }
                    } else {
                        reasons.push(
                            "Language configuration files are not supported by this profile."
                                .into(),
                        );
                    }
                }
            }
        }
    }
    let browser = manifest.get("browser").and_then(Value::as_str);
    let browser_entry = browser.map(|path| browser_path(&files, path)).transpose()?;
    if browser.is_some() {
        if qualified {
            capabilities.push(format!("{} (pinned)", profile.unwrap().name));
        } else {
            reasons.push(
                "This browser entry is outside the tested native compatibility allowlist.".into(),
            );
        }
    } else if manifest.get("main").is_some() {
        reasons.push("Node.js extension hosts are not available.".into());
    }
    if capabilities.is_empty() {
        reasons.push("No supported contributions.".into());
    }
    let view = ExtensionInspection {
        id,
        version,
        display_name: manifest
            .get("displayName")
            .and_then(Value::as_str)
            .unwrap_or(&name)
            .chars()
            .take(200)
            .collect(),
        hash: archive_hash,
        compatible: reasons.is_empty(),
        reasons,
        capabilities,
        archive_bytes: bytes.len() as u64,
        unpacked_bytes: total,
    };
    Ok(Package {
        view,
        manifest,
        files,
        profile: if qualified {
            profile.unwrap().name
        } else {
            "declarative-v1"
        },
        browser_entry,
    })
}
fn catalog(root: &Path) -> Result<Catalog> {
    let path = root.join("catalog.json");
    if !path.exists() {
        return Ok(Catalog::default());
    }
    let bytes = read_file(&path)?;
    serde_json::from_slice(&bytes).map_err(error)
}
fn save_catalog(root: &Path, catalog: &Catalog) -> Result<()> {
    let path = root.join(format!("catalog-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(error)?;
    file.write_all(&serde_json::to_vec(catalog).map_err(error)?)
        .map_err(error)?;
    file.sync_all().map_err(error)?;
    std::fs::rename(path, root.join("catalog.json")).map_err(error)?;
    File::open(root).and_then(|f| f.sync_all()).map_err(error)
}
fn package_path(root: &Path, hash: &str) -> Result<PathBuf> {
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err("Invalid package identity.".into());
    }
    Ok(root.join(format!("{hash}.vsix")))
}
fn installed_package(root: &Path, hash: &str) -> Result<Package> {
    let bytes = read_file(&package_path(root, hash)?)?;
    if self::hash(&bytes) != hash {
        return Err(
            "Installed package changed. Disable it and reinstall the original VSIX.".into(),
        );
    }
    inspect(&bytes)
}
fn install(root: &Path, bytes: &[u8], expected: &str) -> Result<InstalledExtension> {
    let package = inspect(bytes)?;
    if package.view.hash != expected {
        return Err("VSIX changed after inspection. Inspect it again.".into());
    }
    if !package.view.compatible {
        return Err(package.view.reasons.join(" "));
    }
    let mut catalog = catalog(root)?;
    if catalog.entries.len() >= 128 && !catalog.entries.iter().any(|e| e.id == package.view.id) {
        return Err("Installed extension limit reached.".into());
    }
    let path = package_path(root, expected)?;
    if path.exists() {
        installed_package(root, expected)?;
    } else {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
            .map_err(error)?;
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(error)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).map_err(error)?;
    }
    let entry = if let Some(entry) = catalog.entries.iter_mut().find(|e| e.id == package.view.id) {
        if !entry.versions.iter().any(|v| v.hash == expected) {
            if entry.versions.len() >= 16 {
                return Err("Extension version limit reached.".into());
            }
            entry.versions.push(package.view.clone());
        }
        entry.selected_hash = expected.into();
        entry.enabled = false;
        entry.activation_generation = None;
        entry.clone()
    } else {
        let entry = InstalledExtension {
            id: package.view.id.clone(),
            enabled: false,
            selected_hash: expected.into(),
            versions: vec![package.view],
            activation_generation: None,
        };
        catalog.entries.push(entry.clone());
        entry
    };
    save_catalog(root, &catalog)?;
    Ok(entry)
}
fn change(root: &Path, request: ChangeRequest) -> Result<Vec<InstalledExtension>> {
    let mut catalog = catalog(root)?;
    let entry = catalog
        .entries
        .iter_mut()
        .find(|e| e.id == request.id)
        .ok_or("Extension is not installed")?;
    match request.action {
        Change::Enable => {
            let package = installed_package(root, &entry.selected_hash)?;
            if !package.view.compatible || package.view.id != entry.id {
                return Err("This extension is not eligible for activation.".into());
            }
            entry.enabled = true;
            entry.activation_generation = Some(uuid::Uuid::new_v4().to_string());
        }
        Change::Disable => {
            entry.enabled = false;
            entry.activation_generation = None;
        }
        Change::SelectVersion { hash } => {
            if !entry.versions.iter().any(|v| v.hash == hash) {
                return Err("Choose a retained installed version.".into());
            }
            let package = installed_package(root, &hash)?;
            if !package.view.compatible || package.view.id != entry.id {
                return Err("Retained version is incompatible.".into());
            }
            entry.selected_hash = hash;
            entry.enabled = false;
            entry.activation_generation = None;
        }
        Change::Uninstall => {
            catalog.entries.retain(|e| e.id != request.id);
        }
    }
    // Uninstall removes activation/catalog registration; immutable archives stay
    // inert for forensic recovery. No arbitrary directory deletion is performed.
    save_catalog(root, &catalog)?;
    Ok(catalog.entries)
}
fn runtimes(root: &Path) -> Result<Vec<ExtensionRuntime>> {
    let mut output = Vec::new();
    let mut catalog = catalog(root)?;
    let mut migrated = false;
    for entry in catalog.entries.iter_mut().filter(|e| e.enabled) {
        let package = installed_package(root, &entry.selected_hash)?;
        if !package.view.compatible || package.view.id != entry.id {
            return Err("Enabled package no longer matches its compatibility profile.".into());
        }
        // Existing enabled declarative packages acquire a durable generation once;
        // reading descriptors again must not invalidate an already running host.
        let activation_generation = match &entry.activation_generation {
            Some(value) => {
                uuid::Uuid::parse_str(value)
                    .map_err(|_| "Extension activation is invalid. Disable and enable it again.")?;
                value.clone()
            }
            None => {
                let value = uuid::Uuid::new_v4().to_string();
                entry.activation_generation = Some(value.clone());
                migrated = true;
                value
            }
        };
        let mut assets = BTreeMap::new();
        if let Some(contributions) = package
            .manifest
            .get("contributes")
            .and_then(Value::as_object)
        {
            for kind in ["themes", "grammars", "snippets"] {
                for item in contributions
                    .get(kind)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let path = item["path"].as_str().ok_or("Missing asset path")?;
                    let data = package
                        .files
                        .get(&asset_path(path)?)
                        .ok_or("Missing package asset")?;
                    assets.insert(path.into(), serde_json::from_slice(data).map_err(error)?);
                }
            }
        }
        let files = package
            .files
            .iter()
            .filter_map(|(path, bytes)| {
                path.strip_prefix("extension/").map(|path| ExtensionAsset {
                    path: path.into(),
                    size: bytes.len() as u64,
                    sha256: hash(bytes),
                    mime_type: mime_type(path).into(),
                })
            })
            .collect();
        output.push(ExtensionRuntime {
            id: entry.id.clone(),
            version: package.view.version,
            hash: package.view.hash,
            manifest: package.manifest,
            assets,
            profile: package.profile.into(),
            activation_generation,
            browser_entry: package.browser_entry,
            files,
        });
    }
    if migrated {
        save_catalog(root, &catalog)?;
    }
    Ok(output)
}
fn read_asset(root: &Path, request: AssetRequest) -> Result<Vec<u8>> {
    if !safe_member(&request.path) || request.path.ends_with('/') {
        return Err("Choose an exact package-relative asset path.".into());
    }
    uuid::Uuid::parse_str(&request.activation_generation)
        .map_err(|_| "Invalid extension activation identity.")?;
    let entry = catalog(root)?
        .entries
        .into_iter()
        .find(|entry| entry.id == request.id)
        .ok_or("Extension is not installed")?;
    if !entry.enabled
        || entry.selected_hash != request.hash
        || entry.activation_generation.as_deref() != Some(&request.activation_generation)
    {
        return Err("Extension activation changed. Refresh the extension host.".into());
    }
    // Read, rehash and inspect the entire immutable archive before exposing any
    // member. The returned bytes come from that verified in-memory snapshot.
    let mut package = installed_package(root, &request.hash)?;
    if !package.view.compatible || package.view.id != request.id {
        return Err("Extension package no longer matches its compatibility profile.".into());
    }
    package
        .files
        .remove(&asset_path(&request.path)?)
        .ok_or_else(|| "Package asset is missing.".into())
}

async fn native<T: Send + 'static>(
    state: State<'_, DesktopState>,
    action: impl FnOnce(&Path) -> Result<T> + Send + 'static,
) -> Result<T> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let (service, session, root, _lock) = {
            let r = runtime
                .lock()
                .map_err(|_| "Extension runtime unavailable")?;
            (
                Arc::clone(&r.service),
                Arc::clone(&r.execution_session),
                r.application_directory.join("local-extensions"),
                r._application_lock.try_clone().map_err(error)?,
            )
        };
        let _gate = GATE.lock().map_err(|_| "Extension operation interrupted")?;
        service.project_catalog(&session).map_err(error)?;
        std::fs::create_dir_all(&root).map_err(error)?;
        let m = std::fs::symlink_metadata(&root).map_err(error)?;
        if !m.is_dir() || m.file_type().is_symlink() {
            return Err("Extension directory changed.".into());
        }
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).map_err(error)?;
        action(&root)
    })
    .await
    .map_err(|_| {
        "Extension operation reply interrupted. Refresh installed extensions.".to_string()
    })?
}
#[tauri::command]
pub async fn inspect_local_extension(
    state: State<'_, DesktopState>,
    request: InspectRequest,
) -> Result<ExtensionInspection> {
    native(
        state,
        move |_| Ok(inspect(&read_file(&request.path)?)?.view),
    )
    .await
}
#[tauri::command]
pub async fn install_local_extension(
    state: State<'_, DesktopState>,
    request: InstallRequest,
) -> Result<InstalledExtension> {
    native(state, move |root| {
        install(root, &read_file(&request.path)?, &request.expected_hash)
    })
    .await
}
#[tauri::command]
pub async fn list_local_extensions(
    state: State<'_, DesktopState>,
) -> Result<Vec<InstalledExtension>> {
    native(state, move |root| Ok(catalog(root)?.entries)).await
}
#[tauri::command]
pub async fn change_local_extension(
    state: State<'_, DesktopState>,
    request: ChangeRequest,
) -> Result<Vec<InstalledExtension>> {
    native(state, move |root| change(root, request)).await
}
#[tauri::command]
pub async fn get_extension_runtime(
    state: State<'_, DesktopState>,
) -> Result<Vec<ExtensionRuntime>> {
    native(state, runtimes).await
}
#[tauri::command]
pub async fn read_extension_asset(
    state: State<'_, DesktopState>,
    request: AssetRequest,
) -> Result<tauri::ipc::Response> {
    native(state, move |root| read_asset(root, request))
        .await
        .map(tauri::ipc::Response::new)
}
#[tauri::command]
pub async fn choose_local_extension(app: tauri::AppHandle) -> Result<Option<String>> {
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let _ = send.send(choose());
    })
    .map_err(error)?;
    tauri::async_runtime::spawn_blocking(move || receive.recv().map_err(error)?)
        .await
        .map_err(error)?
}
#[cfg(target_os = "macos")]
fn choose() -> Result<Option<String>> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
    use objc2_foundation::NSString;
    let panel =
        NSOpenPanel::openPanel(MainThreadMarker::new().ok_or("Chooser requires the main thread")?);
    panel.setTitle(Some(&NSString::from_str("Install Local VSIX")));
    panel.setCanChooseDirectories(false);
    panel.setCanChooseFiles(true);
    panel.setAllowsMultipleSelection(false);
    panel.setCanCreateDirectories(false);
    if panel.runModal() != NSModalResponseOK {
        return Ok(None);
    }
    let url = panel.URL().ok_or("No VSIX selected")?;
    if !url.isFileURL() {
        return Err("Choose a local VSIX.".into());
    }
    let path = url
        .path()
        .ok_or("Selected file is unavailable")?
        .to_string();
    if !path.to_lowercase().ends_with(".vsix") {
        return Err("Choose a .vsix extension package.".into());
    }
    Ok(Some(path))
}
#[cfg(not(target_os = "macos"))]
fn choose() -> Result<Option<String>> {
    Err("Native VSIX picker requires macOS.".into())
}

#[cfg(test)]
#[path = "extensions_tests.rs"]
mod tests;
