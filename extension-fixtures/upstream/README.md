# Named upstream compatibility fixture

**Dracula Official** (`dracula-theme.theme-dracula`) **2.24.3** is the actual published VSIX from the upstream GitHub release, not a regenerated imitation. The upstream repository is maintained; this is its pinned published release used for reproducible tests.

- Release: https://github.com/dracula/visual-studio-code/releases/tag/v2.24.3
- Asset: https://github.com/dracula/visual-studio-code/releases/download/v2.24.3/dracula.vsix
- Release commit: `9726e1f6b51a4382334bc36e03128fcf02c3fb45`
- SHA-256: `03f3b92496dd7f9983bbeed0864681e049d7a94e459430b299f47b3e2e8e3a75`
- License: MIT; original license copied to `DRACULA-LICENSE.txt` and retained inside the unmodified VSIX.

The fixture validates local VSIX inspection, theme JSON loading and editor theme activation. No marketplace/gallery fetch runs in the application. Compatibility with this release does not imply compatibility with all extensions or newer releases.

## Pinned browser packages

The following unmodified archives were downloaded from the publishers' GitHub releases on 2026-09-26. Native inspection admits these exact archive hashes. Browser activation and installed-app qualification are tracked separately; native package acceptance alone does not establish runtime compatibility.

### Prettier — Code formatter 12.4.0

- Identity: `esbenp.prettier-vscode`
- Release: https://github.com/prettier/prettier-vscode/releases/tag/v12.4.0
- Asset: https://github.com/prettier/prettier-vscode/releases/download/v12.4.0/prettier-vscode-12.4.0.vsix
- SHA-256: `fb730ea4306d09cdc0a3aaa9e9baae28058cc97a4fbfce8b056b377a0639a9fe`
- Bytes: `3643663`
- Browser entry: `dist/web-extension.cjs` (`4920462` bytes, unchanged).
- License: MIT; original top-level license copied to `PRETTIER-LICENSE.txt`. Dependency notices remain in the archive.
- Compatibility profile: `prettier-web-12.4.0`; bundled browser formatting only. Project-installed Prettier, plugins and local configuration resolution are outside this browser profile.

### Red Hat YAML 1.24.0

- Identity: `redhat.vscode-yaml`
- Release: https://github.com/redhat-developer/vscode-yaml/releases/tag/1.24.0
- Asset: https://github.com/redhat-developer/vscode-yaml/releases/download/1.24.0/vscode-yaml-1.24.0-298.vsix
- SHA-256: `0668758312a7fa6beda259ca5a6849d90c5d519df6415edbe246c135e06d7168`
- Bytes: `1052814`
- Browser entry: `dist/extension-web.js`; manifest declares `./dist/extension-web`, resolved with the standard `.js` suffix. Its nested language-server worker is `dist/languageserver-web.js`.
- License: MIT; original top-level license copied to `YAML-LICENSE.txt`. The language-server bundle's notices remain in the archive.
- Compatibility profile: `yaml-web-1.24.0`; local schemas with automatic schema downloads and telemetry disabled. Prettier provides YAML formatting.

Repacking, modifying, or installing a different version does not inherit these executable profiles. The application has no Marketplace or Open VSX fetch flow.
