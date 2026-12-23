//! Host-side AI runtime for MPE.
//!
//! This crate is the single implementation of the OpenAI-compatible client,
//! SSE parser, message sanitization/pruning and the `ReAct` loop shared by the
//! desktop GUI (`ai_agent_*` Tauri commands) and the headless `mpe ai` CLI.

pub mod approval;
pub mod context_summary;
pub mod loop_;
pub mod prompt;
pub mod provider;
pub mod runs;
pub mod sanitize;
pub mod tools;
pub mod wire;

pub use flow_engine_plugin::manager::PluginManager;

pub use approval::{is_high_risk_tool, is_safe_terminal_command};
pub use context_summary::cli_active_state_summary;
pub use loop_::{
    spawn_agent_run, AgentHost, AgentRunConfig, ModelClient, OpenAiClient,
    RunControl,
};
pub use prompt::build_system_prompt;
pub use provider::{
    fetch_models, normalize_base_url, stream_chat_completion, test_connection, StreamSink,
};
pub use runs::RunRegistry;
pub use sanitize::{
    build_compaction_system_prompt, build_compaction_user_prompt, estimate_tokens,
    prune_messages_for_sending, safe_json_arguments, sanitize_chat_messages,
};
pub use tools::definitions::{tool_definitions, AgentToolMode};
pub use tools::host_backend::{DatasourceConfigFile, DatasourceConnection, HostToolContext};
pub use wire::*;
