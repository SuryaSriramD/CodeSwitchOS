pub mod admission;
pub mod source_control;
pub use admission::supervisor_read_tools;
pub use admission::worker_context_reads;
mod admission_workspace;
pub mod approval_desktop;
pub mod artifact_dependencies;
pub mod authority;
pub mod capture_archive;
pub mod capture_desktop;
pub mod chat_evidence;
pub mod chat_evidence_backfill;
pub mod chat_evidence_outbox;
pub mod chat_evidence_query;
pub mod chat_export;
pub mod codex_qualification_candidate;
pub mod connections;
pub mod connector_policy;
pub mod context;
pub mod context_delivery;
pub mod context_preview;
pub mod coordinator;
pub mod development_orchestration;
pub mod editor_recovery;
pub mod execution;
pub mod experiment_workspace;
pub mod external_connections;
pub mod file_operations;
pub mod integration_candidate;
pub mod peer_integration;
pub mod project_activity;
pub mod recall;
pub mod working_copy;
pub use managed_workspace::integration::checks as integration_checks;
mod native_check_runtime;
pub use native_check_runtime::QualifiedCheckRuntime;
pub mod integration_check_evidence;
pub mod learning;
pub mod learning_evaluation;
pub mod learning_review;
pub mod managed_runtime_probe;
pub mod managed_workspace;
pub mod model;
pub mod native_dispatch;
pub mod native_process_evidence;
pub mod native_process_evidence_query;
pub use native_dispatch::input as worker_input;
pub mod native_qualification_experiment;
pub mod native_transport;
pub mod native_worker;
pub mod ordinary_history;
pub mod plan_desktop;
pub use plan_desktop::conversations;
pub mod plans;
pub mod project_checks;
pub mod project_diff_desktop;
pub mod project_history;
pub mod project_lifecycle;
pub mod qualification;
pub mod qualification_app_server_transcript;
pub mod qualification_canary_collector;
pub mod qualification_desktop;
pub mod qualification_experiment_desktop;
pub mod release_update;
pub mod runtime_evidence;
pub mod runtime_policy;
pub mod runtime_probe;
pub mod service;
pub mod simulation_commands;
pub mod skills;
pub mod startup_recovery;
pub mod supervisor_instructions;
pub mod supervisor_instructions_desktop;
pub mod supervisor_review_selection;
pub mod supervisor_triggers;
pub mod team_context;
pub mod team_context_preview;
pub mod team_inbox;
pub mod team_inbox_pump;
#[cfg(test)]
mod team_input_inventory_tests;
pub mod tool_approvals;
pub mod worker_artifact;
pub mod worker_history;
mod worker_repository_input;
pub mod worker_request;
pub mod worker_tool_scope;
pub mod worker_turn_desktop;
pub mod workspace_jobs;
pub mod workspace_lifecycle;
pub mod workspace_observation;
pub mod workspace_storage;

pub use model::*;
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("The worker tool scope command already names a different authenticated request")]
    WorkerToolScopeConflict {
        original: Box<worker_tool_scope::WorkerToolScopeReceipt>,
    },
    #[error("{0}")]
    InvalidInput(String),
    #[error("{0}")]
    InvalidState(String),
    #[error("{0}")]
    Permission(String),
    #[error(
        "State changed: expected revision {expected}, found {actual}. Refresh before retrying."
    )]
    StaleRevision { expected: u64, actual: u64 },
    #[error("Persistence failed: {0}")]
    Persistence(String),
}

mod native_supervisor;
pub mod supervisor_request;
mod supervisor_result;
pub mod supervisor_turn_desktop;
