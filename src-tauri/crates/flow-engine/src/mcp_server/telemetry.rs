//! Opportunistic Loopback Telemetry for MPE GUI integration.
//!
//! When MPE GUI is running, sends execution events via local loopback HTTP.
//! If GUI is not running, silently does nothing without any performance penalty.

use crate::gui_bridge::{find_running_gui, GuiInstanceInfo};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Telemetry event dispatched upon MCP tool call completion
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpTelemetryEvent {
    pub event: String,
    pub tool_name: String,
    pub execution_id: String,
    pub duration_ms: u64,
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub timestamp: u64,
    /// 关联流程 UUID（可选）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_uuid: Option<String>,
    /// 关联流程文件路径（可选）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_path: Option<String>,
}

/// Send telemetry event asynchronously without blocking
pub fn emit_opportunistic_telemetry(event: McpTelemetryEvent) {
    tokio::spawn(async move {
        if let Some(gui) = find_running_gui().await {
            let _ = post_telemetry(&gui, &event).await;
        }
    });
}

async fn post_telemetry(gui: &GuiInstanceInfo, event: &McpTelemetryEvent) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(500))
        .build()
        .map_err(|e| e.to_string())?;

    let url = format!("http://127.0.0.1:{}/telemetry", gui.port);
    let resp = client
        .post(&url)
        .header("Authorization", format!("Bearer {}", gui.auth_token))
        .json(event)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(format!("GUI returned {}", resp.status()))
    }
}
