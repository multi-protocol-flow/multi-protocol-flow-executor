//! CLI active-state summary builder.

use flow_engine_core::flow::Flow;
use std::path::Path;

/// Build the fixed English active-state summary used by `mpe ai`.
pub fn cli_active_state_summary(
    flow: Option<&Flow>,
    env: Option<&str>,
    workspace: &Path,
    flow_path: Option<&Path>,
) -> String {
    let flow_line = match flow {
        Some(f) => {
            let path = flow_path
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            format!("Active flow: {} ({})", f.name, path)
        }
        None => "Active flow: none".to_string(),
    };
    let env_line = format!("Active environment: {}", env.unwrap_or("none"));
    let ws_line = format!("Workspace: {}", workspace.display());
    format!("{}\n{}\n{}", flow_line, env_line, ws_line)
}
