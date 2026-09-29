use serde::{Deserialize, Serialize};
use uuid::Uuid;

macro_rules! dto {
    ($name:ident { $($field:ident : $ty:ty),* $(,)? }) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all="camelCase", deny_unknown_fields)]
        pub struct $name { $(pub $field: $ty),* }
    };
}
macro_rules! strings {
    ($name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from="String")]
        pub enum $name { $(#[serde(rename=$text)] $variant),+ }
        impl TryFrom<String> for $name {
            type Error = &'static str;
            fn try_from(v: String) -> std::result::Result<Self, Self::Error> {
                match v.as_str() { $($text => Ok(Self::$variant),)+ _ => Err("Unknown fixed skill value") }
            }
        }
    };
}
strings!(SkillFileClass { Instruction=>"instruction", Script=>"script", Reference=>"reference", Asset=>"asset", ProviderMetadata=>"providerMetadata", Other=>"other" });
strings!(SkillProvider { Claude=>"claude", Codex=>"codex" });
strings!(SkillRole { Supervisor=>"supervisor", Worker=>"worker", Conversation=>"conversation" });
strings!(SkillFactBasis { Declared=>"declared", Inspected=>"inspected", Unverified=>"unverified" });
strings!(SkillCompatibility { Unverified=>"unverified", NativeTargetUnavailable=>"nativeTargetUnavailable" });

dto!(SkillVersionRef {
    namespace: String,
    name: String,
    version: String,
    bundle_hash: String
});
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum SkillDependency {
    Skill {
        reference: SkillVersionRef,
    },
    Tool {
        name: String,
        constraint: String,
    },
    Runtime {
        provider: SkillProvider,
        constraint: String,
    },
    AuthenticatedMcp {
        server: String,
        capabilities: Vec<String>,
    },
}
dto!(SkillSidecar {
    namespace:String, name:String, version:String, origin:String, license:String,
    entrypoints:Vec<String>, dependencies:Vec<SkillDependency>,
    declared_permissions:Vec<String>, native_only:Option<SkillProvider>,
    overlay_base:Option<SkillVersionRef>
});
dto!(SkillBundleFile {
    path: String,
    class: SkillFileClass,
    mode: u32,
    data_base64: String
});
// Portable package data only. No source path, credential or approval is an authority field.
dto!(PortableSkillBundle { format:String, sidecar:SkillSidecar, files:Vec<SkillBundleFile> });
dto!(SkillScope {
    expected_project_id: Uuid,
    expected_project_revision: u64
});
dto!(SkillTarget {
    provider: SkillProvider,
    role: SkillRole
});
dto!(SkillFileView {
    path: String,
    class: SkillFileClass,
    mode: u32,
    bytes: usize,
    sha256: String
});
dto!(SkillFact {
    basis: SkillFactBasis,
    code: String,
    bundle_hash: String,
    detail: String
});
dto!(SkillInspection {
    reference:SkillVersionRef, target:SkillTarget, registry_revision:u64,
    facts:Vec<SkillFact>, resolved_dependencies:Vec<SkillVersionRef>,
    blockers:Vec<String>, graph_nodes:usize, graph_edges:usize,
    compatibility:SkillCompatibility, inspection_digest:String,
    effective_enabled:bool, execution_available:bool
});
dto!(SkillPreview {
    project_id:Uuid, project_revision:u64, preview_id:Uuid, input_hash:String,
    reference:SkillVersionRef, sidecar:SkillSidecar, files:Vec<SkillFileView>,
    raw_bytes:usize, quarantine:bool, effective_enabled:bool, execution_available:bool
});
dto!(SkillImportRequest {
    command_id: Uuid,
    scope: SkillScope,
    expected_registry_revision: u64,
    preview_id: Uuid,
    input_hash: String,
    reference: SkillVersionRef
});
dto!(SkillScopeRequest {
    command_id: Uuid,
    scope: SkillScope,
    expected_registry_revision: u64,
    reference: SkillVersionRef,
    target: SkillTarget,
    inspection_digest: String,
    desired_enabled: bool
});
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "request",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum SkillMutation {
    Import(SkillImportRequest),
    ScopeApproval(SkillScopeRequest),
}
dto!(SkillSource {
    command_id: String,
    event_id: String,
    event_sequence: u64,
    revision: u64
});
dto!(SkillApproval {
    reference: SkillVersionRef,
    target: SkillTarget,
    desired_enabled: bool,
    inspection_digest: String,
    generation: u64,
    command_id: Uuid,
    core_instance: Uuid,
    core_generation: u64,
    effective_enabled: bool,
    execution_available: bool
});
dto!(SkillReceipt {
    project_id: Uuid,
    command_id: Uuid,
    registry_revision: u64,
    mutation: SkillMutation,
    source: SkillSource,
    core_instance: Uuid,
    core_generation: u64,
    duplicate: bool,
    effective_enabled: bool,
    execution_available: bool
});
dto!(SkillSummary {
    reference: SkillVersionRef,
    sidecar: SkillSidecar,
    file_count: usize,
    raw_bytes: usize,
    import_source: SkillSource,
    quarantine: bool,
    effective_enabled: bool,
    execution_available: bool
});
dto!(SkillRegistryPage {
    project_id:Uuid, registry_revision:u64, total:usize, items:Vec<SkillSummary>,
    approvals:Vec<SkillApproval>, next_after:Option<usize>,
    effective_enabled:bool, execution_available:bool
});
dto!(SkillExport {
    reference: SkillVersionRef,
    content: String,
    content_hash: String,
    file_count: usize,
    raw_bytes: usize,
    effective_enabled: bool,
    execution_available: bool
});
// Inert checkpoint shape for future consumers; no run or context injection is supplied here.
dto!(SkillSelectionPin {
    project_id:Uuid, scope_command_id:Uuid,
    reference:SkillVersionRef, overlay_base:Option<SkillVersionRef>, target:SkillTarget,
    registry_revision:u64, scope_generation:u64, scope_approval_inspection_digest:String, inspection_digest:String,
    dependency_versions:Vec<SkillVersionRef>,
    effective_enabled:bool, execution_available:bool
});
