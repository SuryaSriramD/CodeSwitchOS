use super::*;
const NODES: usize = 64;
const EDGES: usize = 256;
const DEPTH: usize = 16;
const FACTS: usize = 1024;

struct Walk<'a> {
    records: &'a BTreeMap<String, StoredVersion>,
    target: &'a SkillTarget,
    seen: BTreeSet<String>,
    active: BTreeSet<String>,
    resolved: Vec<SkillVersionRef>,
    facts: Vec<SkillFact>,
    blockers: BTreeSet<String>,
    edges: usize,
    mismatch: bool,
}
impl Walk<'_> {
    fn fact(&mut self, basis: SkillFactBasis, code: &str, hash: &str, detail: String) {
        if self.facts.len() >= FACTS {
            self.blockers.insert("inspectionFactLimit".into());
            return;
        }
        self.facts.push(SkillFact {
            basis,
            code: code.into(),
            bundle_hash: hash.into(),
            detail,
        });
    }
    fn block(&mut self, code: &str, hash: &str, detail: &str) {
        self.blockers.insert(code.into());
        self.fact(SkillFactBasis::Unverified, code, hash, detail.into());
    }
    fn visit(&mut self, r: &SkillVersionRef, depth: usize) {
        let hash = &r.bundle_hash;
        let Some(record) = self
            .records
            .get(hash)
            .filter(|v| v.reference == *r)
            .cloned()
        else {
            self.block(
                "missingExactDependency",
                hash,
                "The exact declared version and hash are not imported",
            );
            return;
        };
        if self.active.contains(hash) {
            self.block("dependencyCycle", hash, "Exact declared dependency cycle");
            return;
        }
        if self.seen.contains(hash) {
            return;
        }
        if depth > DEPTH {
            self.block(
                "dependencyDepthLimit",
                hash,
                "Dependency traversal depth exceeds 16",
            );
            return;
        }
        if self.seen.len() >= NODES {
            self.block(
                "dependencyNodeLimit",
                hash,
                "Dependency traversal exceeds 64 distinct versions",
            );
            return;
        }
        self.seen.insert(hash.clone());
        self.active.insert(hash.clone());
        self.resolved.push(r.clone());
        self.fact(
            SkillFactBasis::Inspected,
            "authenticatedImportManifest",
            hash,
            format!(
                "Original quarantined import inspected {} files and {} decoded bytes; no current filesystem observation",
                record.file_count, record.raw_bytes
            ),
        );
        self.fact(
            SkillFactBasis::Declared,
            "originAndLicense",
            hash,
            format!(
                "Origin: {}; license: {}",
                record.sidecar.origin, record.sidecar.license
            ),
        );
        if record.unverified_path_portability {
            self.block("pathPortabilityUnverified",hash,"Exact path bytes are preserved; target filesystem normalization, case aliases and component spelling rules are unverified");
        }
        // Even ASCII-only names are not a native path capability.
        self.block(
            "nativeMaterializationUnverified",
            hash,
            "No target filesystem reader or materialization evidence is supplied",
        );
        if record.classes.contains(&SkillFileClass::ProviderMetadata)
            || record.classes.contains(&SkillFileClass::Other)
        {
            self.block("providerMetadataUninterpreted",hash,"Opaque provider metadata or unclassified file bytes are retained without compatibility interpretation");
        }
        if record.classes.contains(&SkillFileClass::Script) {
            self.block(
                "scriptPrerequisitesUnverified",
                hash,
                "Scripts were retained and never executed or adapted",
            );
        }
        if let Some(provider) = record.sidecar.native_only {
            self.fact(
                SkillFactBasis::Declared,
                "nativeOnly",
                hash,
                format!("Declared provider: {provider:?}"),
            );
            if provider != self.target.provider {
                self.mismatch = true;
                self.block(
                    "nativeTargetUnavailable",
                    hash,
                    "Declared native-only provider differs from requested provider",
                );
            }
        }
        if !record.sidecar.declared_permissions.is_empty() {
            self.fact(
                SkillFactBasis::Declared,
                "permissions",
                hash,
                record.sidecar.declared_permissions.join("; "),
            );
            self.block(
                "permissionsUnverified",
                hash,
                "Declared permissions have not been approved by a native execution policy",
            );
        }
        let dependencies = record.sidecar.dependencies.clone();
        let overlay = record.sidecar.overlay_base.clone();
        for d in dependencies {
            match d {
                SkillDependency::Skill { reference } => {
                    self.fact(
                        SkillFactBasis::Declared,
                        "exactSkillDependency",
                        hash,
                        format!(
                            "{}/{}/{}@{}",
                            reference.namespace,
                            reference.name,
                            reference.version,
                            reference.bundle_hash
                        ),
                    );
                    self.edge(&reference, depth);
                }
                SkillDependency::Tool { name, constraint } => {
                    self.fact(
                        SkillFactBasis::Declared,
                        "toolDependency",
                        hash,
                        format!("{name}: {constraint}"),
                    );
                    self.block(
                        "toolDependencyUnverified",
                        hash,
                        "No executable lookup, version process or installation was performed",
                    );
                }
                SkillDependency::Runtime {
                    provider,
                    constraint,
                } => {
                    self.fact(
                        SkillFactBasis::Declared,
                        "runtimeDependency",
                        hash,
                        format!("{provider:?}: {constraint}"),
                    );
                    self.block(
                        "runtimeDependencyUnverified",
                        hash,
                        "No provider runtime or native skill mechanism was inspected",
                    );
                }
                SkillDependency::AuthenticatedMcp {
                    server,
                    capabilities,
                } => {
                    self.fact(
                        SkillFactBasis::Declared,
                        "authenticatedMcpDependency",
                        hash,
                        format!("{server}: {}", capabilities.join(", ")),
                    );
                    self.block(
                        "authenticatedMcpUnverified",
                        hash,
                        "No MCP server, authentication or capability handshake was accessed",
                    );
                }
            }
        }
        if let Some(base) = overlay {
            self.fact(
                SkillFactBasis::Declared,
                "overlayBase",
                hash,
                base.bundle_hash.clone(),
            );
            self.edge(&base, depth);
        }
        self.active.remove(hash);
    }
    fn edge(&mut self, r: &SkillVersionRef, depth: usize) {
        if self.edges >= EDGES {
            self.block(
                "dependencyEdgeLimit",
                &r.bundle_hash,
                "Dependency traversal exceeds 256 edges",
            );
            return;
        }
        self.edges += 1;
        self.visit(r, depth + 1);
    }
}
fn walk(
    records: &BTreeMap<String, StoredVersion>,
    reference: &SkillVersionRef,
    target: &SkillTarget,
    revision: u64,
) -> Result<SkillInspection> {
    let mut w = Walk {
        records,
        target,
        seen: BTreeSet::new(),
        active: BTreeSet::new(),
        resolved: vec![],
        facts: vec![],
        blockers: BTreeSet::new(),
        edges: 0,
        mismatch: false,
    };
    w.visit(reference, 0);
    w.block(
        "nativeInvocationUnverified",
        &reference.bundle_hash,
        "No native invocation, authenticated execution or tested adaptation evidence exists",
    );
    w.resolved.retain(|r| r != reference);
    w.resolved.sort_by(|a, b| a.bundle_hash.cmp(&b.bundle_hash));
    let mut out = SkillInspection {
        reference: reference.clone(),
        target: target.clone(),
        registry_revision: revision,
        facts: w.facts,
        resolved_dependencies: w.resolved,
        blockers: w.blockers.into_iter().collect(),
        graph_nodes: w.seen.len(),
        graph_edges: w.edges,
        compatibility: if w.mismatch {
            SkillCompatibility::NativeTargetUnavailable
        } else {
            SkillCompatibility::Unverified
        },
        inspection_digest: String::new(),
        effective_enabled: false,
        execution_available: false,
    };
    // Freshness is a commit guard, not a semantic compatibility fact. Approval
    // itself must not invalidate the unchanged inspection it records.
    let semantic = serde_json::to_vec(&(
        &out.reference,
        &out.target,
        &out.facts,
        &out.resolved_dependencies,
        &out.blockers,
        out.graph_nodes,
        out.graph_edges,
        out.compatibility,
        out.effective_enabled,
        out.execution_available,
    ))
    .map_err(persist)?;
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS/skill-static-inspection/v1\0");
    hash.update(semantic);
    out.inspection_digest = format!("{:x}", hash.finalize());
    Ok(out)
}
pub(super) fn inspect(
    store: &Store,
    h: &Head,
    reference: &SkillVersionRef,
    target: &SkillTarget,
) -> Result<SkillInspection> {
    exact(h, reference)?;
    let report = walk(&h.versions, reference, target, h.revision)?;
    // Authenticate every resolved original import, including the root. Neither
    // deserialized summary metadata nor a caller pin can fabricate a saved version.
    version_receipt(store, h, exact(h, reference)?)?;
    for r in &report.resolved_dependencies {
        version_receipt(store, h, exact(h, r)?)?;
    }
    Ok(report)
}
#[cfg(test)]
pub(super) fn inspect_graph(
    records: &BTreeMap<String, StoredVersion>,
    reference: &SkillVersionRef,
    target: &SkillTarget,
) -> Result<SkillInspection> {
    walk(records, reference, target, 1)
}
