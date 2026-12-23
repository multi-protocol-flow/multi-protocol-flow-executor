//! Tauri AI commands: host-side ReAct loop over the GUI channel.
//!
//! The provider HTTP/SSE forwarding and the ReAct loop live in the
//! `flow-engine-ai` crate. These commands only bridge the frontend event
//! channel and route tool results / approvals back into the running loop.

use flow_engine::ai::{
    build_compaction_system_prompt, build_compaction_user_prompt,
    estimate_tokens, fetch_models as ai_fetch_models_impl, stream_chat_completion,
    test_connection as ai_test_connection_impl, tool_definitions, AgentCommand, AgentHost,
    AgentRunConfig, AiAgentEvent, AiMessage, AiMessageRole, AiMessageStatus, AiPendingAction,
    AiProviderConfig, AiTestConnectionResult, AiToolDefinition, CompactResult, OpenAiClient,
    PendingResolution, RunControl, RunRegistry, StreamSink,
};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use tauri::ipc::Channel;
use tauri::State;

/// Managed Tauri state wrapper around the active-run registry.
#[derive(Clone, Default)]
pub struct AiRunRegistry(pub RunRegistry);

/// Parameters for `ai_agent_start`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStartParams {
    /// Frontend-generated run id.
    pub run_id: String,
    /// Provider configuration.
    pub provider: AiProviderConfig,
    /// Full active history including the current user message.
    pub history: Vec<AiMessage>,
    /// Initial active-state summary.
    pub active_state_summary: String,
    /// Prefix for correction messages.
    pub steer_prefix: String,
    /// Optional user custom system prompt.
    pub custom_system_prompt: Option<String>,
    /// Max iterations (clamped 5..=100).
    pub max_iterations: u32,
    /// Whether high-risk tools are trusted.
    pub always_trust_high_risk: bool,
}

struct TauriAgentHost {
    on_event: Channel<AiAgentEvent>,
    control: Mutex<Option<Weak<RunControl>>>,
    trusted: AtomicBool,
    disconnected: AtomicBool,
}

impl TauriAgentHost {
    fn new(on_event: Channel<AiAgentEvent>) -> Self {
        Self {
            on_event,
            control: Mutex::new(None),
            trusted: AtomicBool::new(false),
            disconnected: AtomicBool::new(false),
        }
    }

    fn lock_control(&self) -> Option<Arc<RunControl>> {
        self.control
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(Weak::upgrade)
    }
}

#[async_trait]
impl AgentHost for TauriAgentHost {
    async fn dispatch_tool(&self, tool_name: &str, args: Value) -> Result<Value, String> {
        let Some(control) = self.lock_control() else {
            return Err("AI run control not attached".to_string());
        };
        let tool_call_id = control
            .current_tool_call_id()
            .ok_or_else(|| "No active tool call id".to_string())?;
        let rx = control.register_tool_result(&tool_call_id);
        self.emit(AiAgentEvent::ExecutionRequest {
            tool_call_id,
            name: tool_name.to_string(),
            arguments: args,
        });
        match rx.await {
            Ok((value, _ui_context)) => Ok(value),
            Err(_) => Ok(serde_json::json!({
                "success": false,
                "cancelled": true,
                "message": "Execution aborted by user."
            })),
        }
    }

    async fn request_resolution(&self, action: &AiPendingAction) -> PendingResolution {
        let Some(control) = self.lock_control() else {
            return PendingResolution::default();
        };
        control.wait_for_resolution(&action.id).await
    }

    fn emit(&self, event: AiAgentEvent) {
        if self.disconnected.load(Ordering::SeqCst) {
            return;
        }
        if self.on_event.send(event).is_err() && !self.disconnected.swap(true, Ordering::SeqCst) {
            if let Some(control) = self.lock_control() {
                control.stop();
            }
        }
    }

    fn is_trusted(&self) -> bool {
        self.trusted.load(Ordering::SeqCst)
    }

    fn active_state_summary(&self) -> String {
        self.lock_control()
            .map(|c| c.current_active_state_summary())
            .unwrap_or_default()
    }

    fn mark_trusted(&self) {
        self.trusted.store(true, Ordering::SeqCst);
    }

    fn set_trusted(&self, trust: bool) {
        self.trusted.store(trust, Ordering::SeqCst);
    }

    fn attach_control(&self, control: &Arc<RunControl>) {
        *self.control.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(control));
    }
}

/// Start a host-side agent run streaming events over `on_event`.
#[tauri::command]
pub async fn ai_agent_start(
    state: State<'_, AiRunRegistry>,
    on_event: Channel<AiAgentEvent>,
    params: AgentStartParams,
) -> Result<(), String> {
    let host = Arc::new(TauriAgentHost::new(on_event));
    let config = AgentRunConfig {
        provider: params.provider,
        tools: tool_definitions(flow_engine::ai::AgentToolMode::Gui),
        max_iterations: params.max_iterations.clamp(5, 100),
        always_trust_high_risk: params.always_trust_high_risk,
        steer_prefix: params.steer_prefix,
        custom_system_prompt: params.custom_system_prompt,
        active_state_summary: params.active_state_summary,
        history: params.history,
        model_client: Arc::new(OpenAiClient::new()),
    };
    state.0.start(params.run_id, config, host)
}

/// Resolve a pending approval / ask_user request.
#[tauri::command]
pub fn ai_agent_resolve(
    state: State<'_, AiRunRegistry>,
    run_id: String,
    action_id: String,
    approved: bool,
    trust_all: bool,
    user_response: Option<String>,
) -> Result<(), String> {
    state.0.apply_command(
        &run_id,
        AgentCommand::Resolve {
            action_id,
            approved,
            trust_all,
            user_response,
        },
    )
}

/// Deliver a GUI tool execution result back to the running loop.
#[tauri::command]
pub fn ai_agent_tool_result(
    state: State<'_, AiRunRegistry>,
    run_id: String,
    tool_call_id: String,
    result: Value,
    ui_context: Option<String>,
) -> Result<(), String> {
    state.0.apply_command(
        &run_id,
        AgentCommand::ToolResult {
            tool_call_id,
            result,
            ui_context,
        },
    )
}

/// Steer an active run with a mid-run correction prompt.
#[tauri::command]
pub fn ai_agent_steer(
    state: State<'_, AiRunRegistry>,
    run_id: String,
    prompt: String,
    images: Option<Vec<String>>,
    ui_context: Option<String>,
) -> Result<(), String> {
    state.0.apply_command(
        &run_id,
        AgentCommand::Steer {
            prompt,
            images,
            ui_context,
        },
    )
}

/// Stop an active run.
#[tauri::command]
pub fn ai_agent_stop(state: State<'_, AiRunRegistry>, run_id: String) -> Result<(), String> {
    state.0.apply_command(&run_id, AgentCommand::Stop)
}

/// Update the trust mode of an active run.
#[tauri::command]
pub fn ai_agent_set_trust(
    state: State<'_, AiRunRegistry>,
    run_id: String,
    trust: bool,
) -> Result<(), String> {
    state.0.apply_command(&run_id, AgentCommand::SetTrust { trust })
}

struct NoopSink;
impl StreamSink for NoopSink {}

/// Compact conversation history into a summary via the host model client.
#[tauri::command]
pub async fn ai_compact(
    provider: AiProviderConfig,
    messages: Vec<AiMessage>,
) -> Result<CompactResult, String> {
    let unarchived: Vec<AiMessage> = messages
        .into_iter()
        .filter(|m| {
            !m.is_archived.unwrap_or(false)
                && m.role != AiMessageRole::System
                && m.status != Some(AiMessageStatus::Error)
        })
        .collect();
    let estimated_tokens = estimate_tokens(&unarchived);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let system = AiMessage {
        id: format!("sys_compact_{}", now),
        role: AiMessageRole::System,
        content: build_compaction_system_prompt(),
        timestamp: now,
        ..AiMessage::default()
    };
    let user = AiMessage {
        id: format!("user_compact_{}", now),
        role: AiMessageRole::User,
        content: build_compaction_user_prompt(&unarchived),
        timestamp: now,
        ..AiMessage::default()
    };
    let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let mut sink = NoopSink;
    let result = stream_chat_completion(
        &provider,
        &[system, user],
        None::<&[AiToolDefinition]>,
        &mut sink,
        cancel_rx,
    )
    .await?;
    let content = result.content.trim().to_string();
    if content.is_empty() {
        return Err("Compaction returned empty summary".to_string());
    }
    Ok(CompactResult {
        content,
        estimated_tokens,
    })
}

/// Test provider connectivity.
#[tauri::command]
pub async fn ai_test_connection(
    provider: AiProviderConfig,
) -> Result<AiTestConnectionResult, String> {
    Ok(ai_test_connection_impl(&provider).await)
}

/// Fetch available models.
#[tauri::command]
pub async fn ai_fetch_models(provider: AiProviderConfig) -> Result<Vec<String>, String> {
    ai_fetch_models_impl(&provider).await
}
