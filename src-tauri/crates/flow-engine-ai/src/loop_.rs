//! Host-side `ReAct` loop shared by the GUI and the headless CLI.

use crate::approval::is_high_risk_tool;
use crate::prompt::build_system_prompt;
use crate::provider::StreamSink;
use crate::sanitize::{
    prune_messages_for_sending, rand_suffix, sanitize_chat_messages,
};
use crate::wire::{
    AgentCommand, AgentRunOutcome, AiAgentEvent, AiAgentStatus, AiMessage, AiMessageRole,
    AiMessageStatus, AiPendingAction, AiPendingActionStatus, AiProviderConfig, AiRunFinishReason,
    AiToolCall, AiToolDefinition, AiVerification, ChatCompletionResult, PendingResolution,
};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot, watch};

/// Model call abstraction used by the loop (production: [`OpenAiClient`]).
#[async_trait]
pub trait ModelClient: Send + Sync {
    /// Stream one completion request.
    async fn call_model(
        &self,
        provider: &AiProviderConfig,
        messages: &[AiMessage],
        tools: &[AiToolDefinition],
        cancel: watch::Receiver<bool>,
        sink: &mut dyn StreamSink,
    ) -> Result<ChatCompletionResult, String>;
}

/// Production OpenAI-compatible client wrapper.
#[derive(Default)]
pub struct OpenAiClient;

impl OpenAiClient {
    /// Create a new client.
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl ModelClient for OpenAiClient {
    async fn call_model(
        &self,
        provider: &AiProviderConfig,
        messages: &[AiMessage],
        tools: &[AiToolDefinition],
        cancel: watch::Receiver<bool>,
        sink: &mut dyn StreamSink,
    ) -> Result<ChatCompletionResult, String> {
        crate::provider::stream_chat_completion(provider, messages, Some(tools), sink, cancel).await
    }
}

/// Host callbacks for tool dispatch, approvals and event emission.
#[async_trait]
pub trait AgentHost: Send + Sync {
    /// Execute a tool.
    async fn dispatch_tool(&self, tool_name: &str, args: Value) -> Result<Value, String>;
    /// Wait for an approval / `ask_user` resolution.
    async fn request_resolution(&self, action: &AiPendingAction) -> PendingResolution;
    /// Emit an event to the UI / CLI.
    fn emit(&self, event: AiAgentEvent);
    /// Whether high-risk tools are trusted.
    fn is_trusted(&self) -> bool;
    /// Latest dynamic active-state summary.
    fn active_state_summary(&self) -> String;
    /// Mark high-risk tools trusted.
    fn mark_trusted(&self);
    /// Update trust state (default falls back to `mark_trusted`).
    fn set_trusted(&self, trust: bool) {
        if trust {
            self.mark_trusted();
        }
    }
    /// Called once the run control handle exists (GUI host stores it to route
    /// tool results / resolutions through the shared waiters).
    fn attach_control(&self, _control: &Arc<RunControl>) {}
}

/// Configuration of one agent run.
pub struct AgentRunConfig {
    /// Provider config.
    pub provider: AiProviderConfig,
    /// Tool definitions.
    pub tools: Vec<AiToolDefinition>,
    /// Max iterations (caller clamps 5..=100, default 20).
    pub max_iterations: u32,
    /// Trust high-risk tools initially.
    pub always_trust_high_risk: bool,
    /// Steer prefix prepended to correction messages on the wire.
    pub steer_prefix: String,
    /// Optional custom system prompt directives.
    pub custom_system_prompt: Option<String>,
    /// Initial active state summary.
    pub active_state_summary: String,
    /// Full active history including the current user message.
    pub history: Vec<AiMessage>,
    /// Model client.
    pub model_client: Arc<dyn ModelClient>,
}

/// Shared state between [`RunControl`] and the running loop / GUI host.
struct RunShared {
    action_state: Mutex<ActionState>,
    tool_state: Mutex<ToolResultState>,
    trusted: AtomicBool,
    active_state_summary: Mutex<String>,
    session_cancel: watch::Sender<bool>,
    iter_cancel: Mutex<watch::Sender<bool>>,
    steer_tx: mpsc::UnboundedSender<AiMessage>,
    current_tool_call_id: Mutex<Option<String>>,
}

#[derive(Default)]
struct ActionState {
    actions: HashMap<String, AiPendingAction>,
    waiters: HashMap<String, oneshot::Sender<PendingResolution>>,
    resolved: HashMap<String, PendingResolution>,
}

#[derive(Default)]
struct ToolResultState {
    waiters: HashMap<String, oneshot::Sender<(Value, Option<String>)>>,
    resolved: HashMap<String, (Value, Option<String>)>,
}

impl RunShared {
    fn new(
        active_state_summary: String,
        session_cancel: watch::Sender<bool>,
        iter_cancel: watch::Sender<bool>,
        steer_tx: mpsc::UnboundedSender<AiMessage>,
        trusted: bool,
    ) -> Self {
        Self {
            action_state: Mutex::new(ActionState::default()),
            tool_state: Mutex::new(ToolResultState::default()),
            trusted: AtomicBool::new(trusted),
            active_state_summary: Mutex::new(active_state_summary),
            session_cancel,
            iter_cancel: Mutex::new(iter_cancel),
            steer_tx,
            current_tool_call_id: Mutex::new(None),
        }
    }

    fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        m.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn register_action(&self, action: &AiPendingAction) {
        let mut st = Self::lock(&self.action_state);
        st.actions.insert(action.id.clone(), action.clone());
        st.waiters.remove(&action.id);
        st.resolved.remove(&action.id);
    }

    fn unregister_action(&self, id: &str) {
        let mut st = Self::lock(&self.action_state);
        st.actions.remove(id);
        st.waiters.remove(id);
        st.resolved.remove(id);
    }

    fn register_resolution(&self, id: &str) -> oneshot::Receiver<PendingResolution> {
        let mut st = Self::lock(&self.action_state);
        let (tx, rx) = oneshot::channel();
        if let Some(res) = st.resolved.remove(id) {
            let _ = tx.send(res);
        } else {
            st.waiters.insert(id.to_string(), tx);
        }
        rx
    }

    fn resolve_action(&self, id: &str, resolution: PendingResolution) -> Option<AiPendingAction> {
        let mut st = Self::lock(&self.action_state);
        let action = st.actions.remove(id)?;
        if let Some(tx) = st.waiters.remove(id) {
            let _ = tx.send(resolution);
        } else {
            st.resolved.insert(id.to_string(), resolution);
        }
        Some(action)
    }

    fn reject_all_pending(&self) -> Vec<AiPendingAction> {
        let mut st = Self::lock(&self.action_state);
        let ids: Vec<String> = st.actions.keys().cloned().collect();
        let mut rejected = Vec::new();
        for id in ids {
            if let Some(action) = st.actions.remove(&id) {
                let resolution = PendingResolution {
                    approved: false,
                    user_response: None,
                };
                if let Some(tx) = st.waiters.remove(&id) {
                    let _ = tx.send(resolution);
                } else {
                    st.resolved.insert(id, resolution);
                }
                rejected.push(action);
            }
        }
        rejected
    }

    fn approve_pending_non_user(&self, skip: Option<&str>) -> Vec<AiPendingAction> {
        let mut st = Self::lock(&self.action_state);
        let ids: Vec<String> = st
            .actions
            .values()
            .filter(|a| {
                skip.map(|s| a.id != s).unwrap_or(true)
                    && !a.is_user_input.unwrap_or(false)
                    && a.tool_name != "ask_user"
            })
            .map(|a| a.id.clone())
            .collect();
        let mut approved = Vec::new();
        for id in ids {
            if let Some(action) = st.actions.remove(&id) {
                let resolution = PendingResolution {
                    approved: true,
                    user_response: None,
                };
                if let Some(tx) = st.waiters.remove(&id) {
                    let _ = tx.send(resolution);
                } else {
                    st.resolved.insert(id, resolution);
                }
                approved.push(action);
            }
        }
        approved
    }

    fn register_tool_result(&self, id: &str) -> oneshot::Receiver<(Value, Option<String>)> {
        let mut st = Self::lock(&self.tool_state);
        let (tx, rx) = oneshot::channel();
        if let Some(res) = st.resolved.remove(id) {
            let _ = tx.send(res);
        } else {
            st.waiters.insert(id.to_string(), tx);
        }
        rx
    }

    fn resolve_tool_result(&self, id: &str, result: Value, ui_context: Option<String>) {
        if let Some(ctx) = ui_context {
            *Self::lock(&self.active_state_summary) = ctx;
        }
        let mut st = Self::lock(&self.tool_state);
        if let Some(tx) = st.waiters.remove(id) {
            let _ = tx.send((result, None));
        } else {
            st.resolved.insert(id.to_string(), (result, None));
        }
    }

    fn cancel_tool_waiters(&self) {
        let mut st = Self::lock(&self.tool_state);
        let waiters: Vec<oneshot::Sender<(Value, Option<String>)>> =
            st.waiters.drain().map(|(_, tx)| tx).collect();
        let cancelled = json!({
            "success": false,
            "cancelled": true,
            "message": "Execution aborted by user."
        });
        for tx in waiters {
            let _ = tx.send((cancelled.clone(), None));
        }
        st.resolved.clear();
    }

    fn active_state_summary(&self) -> String {
        Self::lock(&self.active_state_summary).clone()
    }

    fn set_active_state_summary(&self, summary: String) {
        *Self::lock(&self.active_state_summary) = summary;
    }
}

/// Control handle for a running agent.
pub struct RunControl {
    shared: Arc<RunShared>,
    host: Arc<dyn AgentHost>,
}

impl RunControl {
    /// Register a pending action (loop calls this before emitting `ApprovalRequest`).
    fn register_action(&self, action: &AiPendingAction) {
        self.shared.register_action(action);
    }

    fn unregister_action(&self, id: &str) {
        self.shared.unregister_action(id);
    }

    /// Reject one pending action and emit its update (stop/steer races).
    fn reject_action(&self, id: &str) {
        if let Some(action) = self.shared.resolve_action(
            id,
            PendingResolution {
                approved: false,
                user_response: None,
            },
        ) {
            self.host.emit(AiAgentEvent::PendingActionUpdated {
                id: action.id,
                status: AiPendingActionStatus::Rejected,
                user_response: None,
            });
        }
    }

    fn emit_pending_updated(&self, id: String, status: AiPendingActionStatus, user_response: Option<String>) {
        self.host.emit(AiAgentEvent::PendingActionUpdated {
            id,
            status,
            user_response,
        });
    }

    /// Wait for a user resolution of `action_id` (GUI host helper).
    pub async fn wait_for_resolution(&self, action_id: &str) -> PendingResolution {
        let rx = self.shared.register_resolution(action_id);
        rx.await.unwrap_or_default()
    }

    /// Register a tool-result waiter (GUI host helper).
    pub fn register_tool_result(
        &self,
        tool_call_id: &str,
    ) -> oneshot::Receiver<(Value, Option<String>)> {
        self.shared.register_tool_result(tool_call_id)
    }

    /// Latest active-state summary updated via `ToolResult` `ui_context`.
    pub fn current_active_state_summary(&self) -> String {
        self.shared.active_state_summary()
    }

    /// The tool call id currently being dispatched (GUI host helper).
    pub fn current_tool_call_id(&self) -> Option<String> {
        RunShared::lock(&self.shared.current_tool_call_id).clone()
    }

    fn set_current_tool_call_id(&self, id: Option<String>) {
        *RunShared::lock(&self.shared.current_tool_call_id) = id;
    }

    /// Wait until the session cancel flag becomes true.
    pub async fn wait_session_cancelled(&self) {
        wait_session_cancelled(&self.shared).await;
    }

    /// Send a steer instruction: rejects pending actions, emits the correction
    /// message and aborts the current model iteration.
    pub fn steer(
        &self,
        prompt: String,
        images: Option<Vec<String>>,
        ui_context: Option<String>,
    ) -> Result<(), String> {
        if *self.shared.session_cancel.borrow() {
            return Err("AI run already stopped".to_string());
        }
        let trimmed = prompt.trim().to_string();
        if trimmed.is_empty() && images.as_ref().map(|i| i.is_empty()).unwrap_or(true) {
            return Ok(());
        }
        if let Some(ctx) = ui_context {
            self.shared.set_active_state_summary(ctx);
        }
        self.reject_pending_actions();
        let message = AiMessage {
            id: format!("msg_{}_user_steer", now_ms()),
            role: AiMessageRole::User,
            content: trimmed,
            images,
            is_correction: Some(true),
            timestamp: now_ms(),
            ..AiMessage::default()
        };
        self.host.emit(AiAgentEvent::MessageAppended {
            message: message.clone(),
        });
        let _ = self.shared.steer_tx.send(message);
        RunShared::lock(&self.shared.iter_cancel).send_replace(true);
        Ok(())
    }

    /// Stop the current run.
    pub fn stop(&self) {
        self.shared.session_cancel.send_replace(true);
        RunShared::lock(&self.shared.iter_cancel).send_replace(true);
        self.reject_pending_actions();
        self.shared.cancel_tool_waiters();
    }

    /// Apply a command routed from the GUI/CLI.
    pub fn apply_command(&self, cmd: AgentCommand) {
        match cmd {
            AgentCommand::Resolve {
                action_id,
                approved,
                trust_all,
                user_response,
            } => {
                let resolution = PendingResolution {
                    approved,
                    user_response: user_response.clone(),
                };
                if let Some(action) = self.shared.resolve_action(&action_id, resolution) {
                    self.emit_pending_updated(
                        action.id,
                        if approved {
                            AiPendingActionStatus::Approved
                        } else {
                            AiPendingActionStatus::Rejected
                        },
                        user_response,
                    );
                }
                if trust_all {
                    self.shared.trusted.store(true, Ordering::SeqCst);
                    self.host.set_trusted(true);
                    for action in self.shared.approve_pending_non_user(Some(&action_id)) {
                        self.emit_pending_updated(
                            action.id,
                            AiPendingActionStatus::Approved,
                            None,
                        );
                    }
                }
            }
            AgentCommand::ToolResult {
                tool_call_id,
                result,
                ui_context,
            } => {
                self.shared.resolve_tool_result(&tool_call_id, result, ui_context);
            }
            AgentCommand::Steer {
                prompt,
                images,
                ui_context,
            } => {
                let _ = self.steer(prompt, images, ui_context);
            }
            AgentCommand::Stop => {
                self.stop();
            }
            AgentCommand::SetTrust { trust } => {
                self.set_trust(trust);
            }
        }
    }

    /// Update trust mode (and approve pending non-interactive actions when true).
    pub fn set_trust(&self, trust: bool) {
        self.shared.trusted.store(trust, Ordering::SeqCst);
        self.host.set_trusted(trust);
        if trust {
            for action in self.shared.approve_pending_non_user(None) {
                self.emit_pending_updated(action.id, AiPendingActionStatus::Approved, None);
            }
        }
    }

    fn reject_pending_actions(&self) {
        for action in self.shared.reject_all_pending() {
            self.emit_pending_updated(action.id, AiPendingActionStatus::Rejected, None);
        }
    }
}

#[derive(Default)]
struct StreamBuffer {
    content: String,
    thought: String,
    pending_content: String,
    pending_thought: String,
    tool_calls: Option<Vec<AiToolCall>>,
}

struct LoopSink {
    host: Arc<dyn AgentHost>,
    message_id: String,
    buffer: Arc<Mutex<StreamBuffer>>,
    last_flush: Instant,
}

impl LoopSink {
    fn new(host: Arc<dyn AgentHost>, message_id: String, buffer: Arc<Mutex<StreamBuffer>>) -> Self {
        Self {
            host,
            message_id,
            buffer,
            last_flush: Instant::now(),
        }
    }

    fn flush(&mut self) {
        self.last_flush = Instant::now();
        let (content, thought) = {
            let mut b = RunShared::lock(&self.buffer);
            (
                std::mem::take(&mut b.pending_content),
                std::mem::take(&mut b.pending_thought),
            )
        };
        if !content.is_empty() {
            self.host.emit(AiAgentEvent::ContentDelta {
                message_id: self.message_id.clone(),
                delta: content,
            });
        }
        if !thought.is_empty() {
            self.host.emit(AiAgentEvent::ThoughtDelta {
                message_id: self.message_id.clone(),
                delta: thought,
            });
        }
    }
}

impl StreamSink for LoopSink {
    fn on_content(&mut self, text: &str) {
        {
            let mut b = RunShared::lock(&self.buffer);
            b.content.push_str(text);
            b.pending_content.push_str(text);
        }
        if self.last_flush.elapsed() >= Duration::from_millis(50) {
            self.flush();
        }
    }

    fn on_thought(&mut self, text: &str) {
        {
            let mut b = RunShared::lock(&self.buffer);
            b.thought.push_str(text);
            b.pending_thought.push_str(text);
        }
        if self.last_flush.elapsed() >= Duration::from_millis(50) {
            self.flush();
        }
    }

    fn on_tool_calls(&mut self, calls: &[AiToolCall]) {
        {
            let mut b = RunShared::lock(&self.buffer);
            b.tool_calls = Some(calls.to_vec());
        }
        self.host.emit(AiAgentEvent::ToolCallsUpdated {
            message_id: self.message_id.clone(),
            tool_calls: calls.to_vec(),
        });
    }
}

/// Spawn an agent run.
pub fn spawn_agent_run(
    config: AgentRunConfig,
    host: Arc<dyn AgentHost>,
) -> (Arc<RunControl>, tokio::task::JoinHandle<AgentRunOutcome>) {
    let (session_tx, _) = watch::channel(false);
    let (iter_tx, _) = watch::channel(false);
    let (steer_tx, steer_rx) = mpsc::unbounded_channel();
    let shared = Arc::new(RunShared::new(
        config.active_state_summary.clone(),
        session_tx,
        iter_tx,
        steer_tx,
        config.always_trust_high_risk,
    ));
    let control = Arc::new(RunControl {
        shared: shared.clone(),
        host: host.clone(),
    });
    host.attach_control(&control);
    if config.always_trust_high_risk {
        host.set_trusted(true);
    }
    let loop_control = control.clone();
    let handle = tokio::spawn(async move {
        run_agent_run(config, host, loop_control, shared, steer_rx).await
    });
    (control, handle)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn sync_steers(history: &mut Vec<AiMessage>, steer_rx: &mut mpsc::UnboundedReceiver<AiMessage>) {
    while let Ok(msg) = steer_rx.try_recv() {
        history.push(msg);
    }
}

fn insert_tool_message(history: &mut Vec<AiMessage>, msg: AiMessage) {
    let mut trailing = 0usize;
    for m in history.iter().rev() {
        if m.role == AiMessageRole::User && m.is_correction.unwrap_or(false) {
            trailing += 1;
        } else {
            break;
        }
    }
    if trailing > 0 {
        let idx = history.len() - trailing;
        history.insert(idx, msg);
    } else {
        history.push(msg);
    }
}

fn cancelled_tool_message(tc: &AiToolCall, message: &str) -> AiMessage {
    AiMessage {
        id: format!("msg_{}_tool_{}", now_ms(), tc.id),
        role: AiMessageRole::Tool,
        tool_call_id: Some(tc.id.clone()),
        name: Some(tc.function.name.clone()),
        content: json!({
            "success": false,
            "cancelled": true,
            "message": message
        })
        .to_string(),
        timestamp: now_ms(),
        ..AiMessage::default()
    }
}

fn finalize_streaming_message(
    history: &mut Vec<AiMessage>,
    host: &Arc<dyn AgentHost>,
    message_id: &str,
    content: String,
    thought: String,
    tool_calls: Option<Vec<AiToolCall>>,
    clear_tool_calls: bool,
) {
    let Some(idx) = history.iter().position(|m| m.id == message_id) else {
        return;
    };
    let has_calls = tool_calls
        .as_ref()
        .map(|c| !c.is_empty())
        .unwrap_or(false);
    let is_empty = content.trim().is_empty()
        && thought.trim().is_empty()
        && (clear_tool_calls || !has_calls);
    if is_empty {
        history.remove(idx);
        host.emit(AiAgentEvent::AssistantDiscarded {
            message_id: message_id.to_string(),
        });
    } else {
        let mut m = history[idx].clone();
        if !content.is_empty() {
            m.content = content;
        }
        if !thought.is_empty() {
            m.thought = Some(thought);
        }
        if clear_tool_calls {
            m.tool_calls = None;
        } else if has_calls {
            m.tool_calls = tool_calls;
        }
        m.status = Some(AiMessageStatus::Done);
        history[idx] = m.clone();
        host.emit(AiAgentEvent::AssistantCompleted { message: m });
    }
}

fn update_verification(
    latest: &mut Option<AiVerification>,
    tool_name: &str,
    value: &Value,
) {
    match tool_name {
        "batch_create_pipeline" => {
            if let Some(verification) = value.get("verification") {
                if let Some(status) = verification.get("status").and_then(|s| s.as_str()) {
                    let errors = verification
                        .get("errors")
                        .and_then(|e| e.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    *latest = Some(AiVerification {
                        status: status.to_string(),
                        errors,
                    });
                }
            }
        }
        "run_flow" => {
            let status_str = value.get("status").and_then(|s| s.as_str());
            let success = value
                .get("success")
                .and_then(|s| s.as_bool())
                .unwrap_or(false);
            let (status, passed) = if status_str == Some("invalid") {
                ("invalid", false)
            } else if status_str == Some("success") || (status_str.is_none() && success) {
                ("passed", true)
            } else {
                ("failed", false)
            };
            let mut errors: Vec<String> = Vec::new();
            if !passed {
                if let Some(diag) = value
                    .get("diagnostic_summary")
                    .and_then(|s| s.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                {
                    errors.push(diag);
                }
                if let Some(err) = value
                    .get("error")
                    .and_then(|s| s.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                {
                    if !errors.contains(&err) {
                        errors.push(err);
                    }
                }
                if errors.is_empty() {
                    errors.push("Execution failed".to_string());
                }
            }
            *latest = Some(AiVerification {
                status: status.to_string(),
                errors,
            });
        }
        _ => {}
    }
}

fn extract_final_message(history: &[AiMessage]) -> Option<String> {
    history
        .iter()
        .rev()
        .find(|m| {
            m.role == AiMessageRole::Assistant
                && m.tool_calls
                    .as_ref()
                    .map(|c| c.is_empty())
                    .unwrap_or(true)
                && !m.content.trim().is_empty()
        })
        .map(|m| m.content.clone())
}

async fn wait_session_cancelled(shared: &Arc<RunShared>) {
    let mut rx = shared.session_cancel.subscribe();
    if *rx.borrow() {
        return;
    }
    loop {
        if rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
        if *rx.borrow() {
            return;
        }
    }
}

fn cleanup_stopped(history: &mut Vec<AiMessage>, host: &Arc<dyn AgentHost>, shared: &Arc<RunShared>) {
    // 1. Finalize any streaming assistant placeholders.
    let streaming_ids: Vec<String> = history
        .iter()
        .filter(|m| {
            m.role == AiMessageRole::Assistant && m.status == Some(AiMessageStatus::Streaming)
        })
        .map(|m| m.id.clone())
        .collect();
    for id in streaming_ids {
        let (content, thought, calls) = history
            .iter()
            .find(|m| m.id == id)
            .map(|m| {
                (
                    m.content.clone(),
                    m.thought.clone().unwrap_or_default(),
                    m.tool_calls.clone(),
                )
            })
            .unwrap_or_default();
        finalize_streaming_message(history, host, &id, content, thought, calls, false);
    }

    // 2. Reject any still-pending actions.
    for action in shared.reject_all_pending() {
        host.emit(AiAgentEvent::PendingActionUpdated {
            id: action.id,
            status: AiPendingActionStatus::Rejected,
            user_response: None,
        });
    }

    // 3. Fill missing tool results with cancelled messages.
    let mut existing: HashSet<String> = history
        .iter()
        .filter(|m| m.role == AiMessageRole::Tool)
        .filter_map(|m| m.tool_call_id.clone())
        .collect();
    let pending_results: Vec<AiToolCall> = history
        .iter()
        .filter(|m| m.role == AiMessageRole::Assistant)
        .filter_map(|m| m.tool_calls.clone())
        .flatten()
        .collect();
    for tc in pending_results {
        if existing.contains(&tc.id) {
            continue;
        }
        existing.insert(tc.id.clone());
        let msg = cancelled_tool_message(&tc, "Execution aborted by user.");
        history.push(msg.clone());
        host.emit(AiAgentEvent::MessageAppended { message: msg });
    }
}

async fn run_agent_run(
    config: AgentRunConfig,
    host: Arc<dyn AgentHost>,
    control: Arc<RunControl>,
    shared: Arc<RunShared>,
    mut steer_rx: mpsc::UnboundedReceiver<AiMessage>,
) -> AgentRunOutcome {
    let mut history = config.history.clone();
    let max_iterations = config.max_iterations.max(1);
    let mut iteration: u32 = 0;
    let mut naturally_finished = false;
    let mut stop_requested = false;
    let mut latest_verification: Option<AiVerification> = None;
    let mut final_message: Option<String> = None;

    'outer: while iteration < max_iterations {
        if *shared.session_cancel.borrow() {
            stop_requested = true;
            break;
        }
        iteration += 1;
        sync_steers(&mut history, &mut steer_rx);
        let (itx, irx) = watch::channel(false);
        *RunShared::lock(&shared.iter_cancel) = itx;

        let system_message = AiMessage {
            id: format!("sys_{}", now_ms()),
            role: AiMessageRole::System,
            content: format!(
                "{}\n\n{}",
                build_system_prompt(config.custom_system_prompt.as_deref()),
                host.active_state_summary()
            ),
            timestamp: now_ms(),
            ..AiMessage::default()
        };
        let formatted_history = prune_messages_for_sending(&history, &config.steer_prefix);
        let mut combined = Vec::with_capacity(formatted_history.len() + 1);
        combined.push(system_message);
        combined.extend(formatted_history);
        let messages_to_send = sanitize_chat_messages(combined);

        let assistant_msg_id = format!("msg_{}_assistant_{}", now_ms(), iteration);
        let placeholder = AiMessage {
            id: assistant_msg_id.clone(),
            role: AiMessageRole::Assistant,
            content: String::new(),
            status: Some(AiMessageStatus::Streaming),
            timestamp: now_ms(),
            ..AiMessage::default()
        };
        history.push(placeholder.clone());
        host.emit(AiAgentEvent::AssistantStarted {
            message_id: assistant_msg_id.clone(),
        });
        host.emit(AiAgentEvent::AgentStatus {
            status: AiAgentStatus::Thinking,
        });

        if *shared.session_cancel.borrow() {
            if let Some(idx) = history.iter().position(|m| m.id == assistant_msg_id) {
                history.remove(idx);
            }
            host.emit(AiAgentEvent::AssistantDiscarded {
                message_id: assistant_msg_id.clone(),
            });
            stop_requested = true;
            break 'outer;
        }
        if *RunShared::lock(&shared.iter_cancel).borrow() {
            if let Some(idx) = history.iter().position(|m| m.id == assistant_msg_id) {
                history.remove(idx);
            }
            host.emit(AiAgentEvent::AssistantDiscarded {
                message_id: assistant_msg_id.clone(),
            });
            continue;
        }
        let buffer = Arc::new(Mutex::new(StreamBuffer::default()));
        let mut sink = LoopSink::new(host.clone(), assistant_msg_id.clone(), buffer.clone());
        let call_res = config
            .model_client
            .call_model(
                &config.provider,
                &messages_to_send,
                &config.tools,
                irx,
                &mut sink,
            )
            .await;
        sink.flush();
        drop(sink);

        let snapshot = |b: &Arc<Mutex<StreamBuffer>>| {
            let b = RunShared::lock(b);
            (
                b.content.clone(),
                b.thought.clone(),
                b.tool_calls.clone(),
            )
        };

        let result = match call_res {
            Ok(r) => r,
            Err(err) => {
                if *shared.session_cancel.borrow() {
                    let (content, thought, calls) = snapshot(&buffer);
                    finalize_streaming_message(
                        &mut history,
                        &host,
                        &assistant_msg_id,
                        content,
                        thought,
                        calls,
                        true,
                    );
                    stop_requested = true;
                    break 'outer;
                }
                if *RunShared::lock(&shared.iter_cancel).borrow() {
                    let (content, thought, calls) = snapshot(&buffer);
                    finalize_streaming_message(
                        &mut history,
                        &host,
                        &assistant_msg_id,
                        content,
                        thought,
                        calls,
                        true,
                    );
                    continue;
                }
                let (content, thought, calls) = snapshot(&buffer);
                finalize_streaming_message(
                    &mut history,
                    &host,
                    &assistant_msg_id,
                    content,
                    thought,
                    calls,
                    true,
                );
                host.emit(AiAgentEvent::AgentStatus {
                    status: AiAgentStatus::Error,
                });
                host.emit(AiAgentEvent::RunFinished {
                    reason: AiRunFinishReason::Error,
                    error: Some(err.clone()),
                    max_iterations: None,
                    verification: latest_verification.clone(),
                });
                return AgentRunOutcome {
                    reason: AiRunFinishReason::Error,
                    error: Some(err),
                    verification: latest_verification,
                    final_message: extract_final_message(&history),
                };
            }
        };

        if *shared.session_cancel.borrow() {
            let (buf_content, buf_thought, _buf_calls) = snapshot(&buffer);
            let content = if !result.content.trim().is_empty() {
                result.content.clone()
            } else {
                buf_content
            };
            let thought = result
                .thought
                .clone()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(buf_thought);
            finalize_streaming_message(
                &mut history,
                &host,
                &assistant_msg_id,
                content,
                thought,
                None,
                true,
            );
            stop_requested = true;
            break 'outer;
        }

        let has_content = !result.content.trim().is_empty();
        let has_thought = result
            .thought
            .as_deref()
            .map(|t| !t.trim().is_empty())
            .unwrap_or(false);
        let has_calls = result
            .tool_calls
            .as_ref()
            .map(|c| !c.is_empty())
            .unwrap_or(false);

        if !has_content && !has_thought && !has_calls {
            if let Some(idx) = history.iter().position(|m| m.id == assistant_msg_id) {
                history.remove(idx);
            }
            host.emit(AiAgentEvent::AssistantDiscarded {
                message_id: assistant_msg_id.clone(),
            });
        } else {
            let mut finalized = placeholder.clone();
            finalized.content = result.content.clone();
            finalized.thought = result.thought.clone().filter(|t| !t.trim().is_empty());
            finalized.tool_calls = result.tool_calls.clone();
            finalized.status = Some(AiMessageStatus::Done);
            if let Some(idx) = history.iter().position(|m| m.id == assistant_msg_id) {
                history[idx] = finalized.clone();
            } else {
                history.push(finalized.clone());
            }
            host.emit(AiAgentEvent::AssistantCompleted {
                message: finalized,
            });
        }

        if !has_calls {
            if has_content {
                final_message = Some(result.content.clone());
            }
            host.emit(AiAgentEvent::AgentStatus {
                status: AiAgentStatus::Idle,
            });
            naturally_finished = true;
            break 'outer;
        }

        host.emit(AiAgentEvent::AgentStatus {
            status: AiAgentStatus::ExecutingTools,
        });

        let tool_calls = result.tool_calls.clone().unwrap_or_default();
        let mut tc_idx = 0usize;
        while tc_idx < tool_calls.len() {
            if *shared.session_cancel.borrow() {
                for rem in &tool_calls[tc_idx..] {
                    let msg = cancelled_tool_message(rem, "Execution aborted by user.");
                    history.push(msg.clone());
                    host.emit(AiAgentEvent::MessageAppended { message: msg });
                }
                stop_requested = true;
                break 'outer;
            }
            let mut tc = tool_calls[tc_idx].clone();
            tc.r#type = "function".to_string();
            if tc.function.arguments.trim().is_empty() {
                tc.function.arguments = "{}".to_string();
            }
            let parsed_args: Value = match serde_json::from_str::<Value>(&tc.function.arguments) {
                Ok(v) if v.is_object() => v,
                _ => {
                    tc.function.arguments = "{}".to_string();
                    json!({})
                }
            };
            if let Some(m) = history.iter_mut().find(|m| m.id == assistant_msg_id) {
                if let Some(calls) = &mut m.tool_calls {
                    for call in calls.iter_mut() {
                        if call.id == tc.id {
                            call.function.arguments = tc.function.arguments.clone();
                        }
                    }
                }
            }

            host.emit(AiAgentEvent::ToolCallStarted {
                tool_call_id: tc.id.clone(),
            });
            control.set_current_tool_call_id(Some(tc.id.clone()));

            let mut dispatched_value: Option<Value> = None;
            let tool_output: String;

            if tc.function.name == "ask_user" {
                let action = AiPendingAction {
                    id: format!("action_{}_{}", now_ms(), rand_suffix(5)),
                    tool_call_id: tc.id.clone(),
                    tool_name: tc.function.name.clone(),
                    args: parsed_args.clone(),
                    description: parsed_args
                        .get("question")
                        .and_then(|q| q.as_str())
                        .unwrap_or("")
                        .to_string(),
                    diff_summary: None,
                    status: AiPendingActionStatus::Pending,
                    created_at: now_ms(),
                    is_user_input: Some(true),
                    user_response: None,
                };
                control.register_action(&action);
                let resolution = if *shared.session_cancel.borrow() {
                    control.reject_action(&action.id);
                    PendingResolution::default()
                } else {
                    host.emit(AiAgentEvent::ApprovalRequest {
                        id: action.id.clone(),
                        tool_call_id: action.tool_call_id.clone(),
                        tool_name: action.tool_name.clone(),
                        args: action.args.clone(),
                        created_at: action.created_at,
                        is_user_input: true,
                    });
                    host.emit(AiAgentEvent::AgentStatus {
                        status: AiAgentStatus::WaitingConfirmation,
                    });
                    tokio::select! {
                        res = host.request_resolution(&action) => res,
                        _ = wait_session_cancelled(&shared) => {
                            control.reject_action(&action.id);
                            PendingResolution::default()
                        }
                    }
                };
                control.unregister_action(&action.id);
                if !*shared.session_cancel.borrow() {
                    host.emit(AiAgentEvent::AgentStatus {
                        status: AiAgentStatus::ExecutingTools,
                    });
                }
                tool_output = if resolution.approved {
                    json!({
                        "success": true,
                        "answer": resolution.user_response.unwrap_or_default()
                    })
                    .to_string()
                } else {
                    json!({
                        "success": false,
                        "cancelled": true,
                        "message": "User declined to provide input."
                    })
                    .to_string()
                };
            } else {
                let high_risk = is_high_risk_tool(&tc.function.name, &parsed_args);
                let needs_confirmation = high_risk && !host.is_trusted();
                if needs_confirmation {
                    let action = AiPendingAction {
                        id: format!("action_{}_{}", now_ms(), rand_suffix(5)),
                        tool_call_id: tc.id.clone(),
                        tool_name: tc.function.name.clone(),
                        args: parsed_args.clone(),
                        description: format!(
                            "Tool: {}\nArguments: {}",
                            tc.function.name, parsed_args
                        ),
                        diff_summary: None,
                        status: AiPendingActionStatus::Pending,
                        created_at: now_ms(),
                        is_user_input: None,
                        user_response: None,
                    };
                    control.register_action(&action);
                    let resolution = if *shared.session_cancel.borrow() {
                        control.reject_action(&action.id);
                        PendingResolution::default()
                    } else {
                        host.emit(AiAgentEvent::ApprovalRequest {
                            id: action.id.clone(),
                            tool_call_id: action.tool_call_id.clone(),
                            tool_name: action.tool_name.clone(),
                            args: action.args.clone(),
                            created_at: action.created_at,
                            is_user_input: false,
                        });
                        host.emit(AiAgentEvent::AgentStatus {
                            status: AiAgentStatus::WaitingConfirmation,
                        });
                        tokio::select! {
                            res = host.request_resolution(&action) => res,
                            _ = wait_session_cancelled(&shared) => {
                                control.reject_action(&action.id);
                                PendingResolution::default()
                            }
                        }
                    };
                    control.unregister_action(&action.id);
                    if !*shared.session_cancel.borrow() {
                        host.emit(AiAgentEvent::AgentStatus {
                            status: AiAgentStatus::ExecutingTools,
                        });
                    }
                    if resolution.approved {
                        if *shared.session_cancel.borrow() {
                            tool_output = json!({
                                "success": false,
                                "cancelled": true,
                                "message": "Execution aborted by user."
                            })
                            .to_string();
                        } else {
                            let dispatch_result = tokio::select! {
                                res = host.dispatch_tool(&tc.function.name, parsed_args.clone()) => Some(res),
                                _ = wait_session_cancelled(&shared) => None,
                            };
                            match dispatch_result {
                                Some(Ok(v)) => {
                                    tool_output = serde_json::to_string(&v)
                                        .unwrap_or_else(|_| "null".to_string());
                                    dispatched_value = Some(v);
                                }
                                Some(Err(e)) => {
                                    let err_value = json!({"success": false, "error": e});
                                    tool_output = err_value.to_string();
                                    dispatched_value = Some(err_value);
                                }
                                None => {
                                    tool_output = json!({
                                        "success": false,
                                        "cancelled": true,
                                        "message": "Execution aborted by user."
                                    })
                                    .to_string();
                                }
                            }
                        }
                    } else {
                        tool_output = json!({
                            "success": false,
                            "cancelled": true,
                            "message": "User rejected the operation."
                        })
                        .to_string();
                    }
                } else {
                    if high_risk {
                        let action = AiPendingAction {
                            id: format!("action_{}_{}", now_ms(), rand_suffix(5)),
                            tool_call_id: tc.id.clone(),
                            tool_name: tc.function.name.clone(),
                            args: parsed_args.clone(),
                            description: format!(
                                "Tool: {}\nArguments: {}",
                                tc.function.name, parsed_args
                            ),
                            diff_summary: None,
                            status: AiPendingActionStatus::Approved,
                            created_at: now_ms(),
                            is_user_input: None,
                            user_response: None,
                        };
                        host.emit(AiAgentEvent::ApprovalRequest {
                            id: action.id.clone(),
                            tool_call_id: action.tool_call_id.clone(),
                            tool_name: action.tool_name.clone(),
                            args: action.args.clone(),
                            created_at: action.created_at,
                            is_user_input: false,
                        });
                        host.emit(AiAgentEvent::PendingActionUpdated {
                            id: action.id,
                            status: AiPendingActionStatus::Approved,
                            user_response: None,
                        });
                        host.emit(AiAgentEvent::AgentStatus {
                            status: AiAgentStatus::ExecutingTools,
                        });
                    }
                    if *shared.session_cancel.borrow() {
                        tool_output = json!({
                            "success": false,
                            "cancelled": true,
                            "message": "Execution aborted by user."
                        })
                        .to_string();
                    } else {
                        let dispatch_result = tokio::select! {
                            res = host.dispatch_tool(&tc.function.name, parsed_args.clone()) => Some(res),
                            _ = wait_session_cancelled(&shared) => None,
                        };
                        match dispatch_result {
                            Some(Ok(v)) => {
                                tool_output = serde_json::to_string(&v)
                                    .unwrap_or_else(|_| "null".to_string());
                                dispatched_value = Some(v);
                            }
                            Some(Err(e)) => {
                                let err_value = json!({"success": false, "error": e});
                                tool_output = err_value.to_string();
                                dispatched_value = Some(err_value);
                            }
                            None => {
                                tool_output = json!({
                                    "success": false,
                                    "cancelled": true,
                                    "message": "Execution aborted by user."
                                })
                                .to_string();
                            }
                        }
                    }
                }
            }

            control.set_current_tool_call_id(None);
            host.emit(AiAgentEvent::ToolCallFinished {
                tool_call_id: tc.id.clone(),
            });

            if let Some(value) = &dispatched_value {
                update_verification(&mut latest_verification, &tc.function.name, value);
            }

            sync_steers(&mut history, &mut steer_rx);
            let tool_message = AiMessage {
                id: format!("msg_{}_tool_{}", now_ms(), tc.id),
                role: AiMessageRole::Tool,
                tool_call_id: Some(tc.id.clone()),
                name: Some(tc.function.name.clone()),
                content: tool_output.clone(),
                timestamp: now_ms(),
                ..AiMessage::default()
            };
            insert_tool_message(&mut history, tool_message.clone());
            if let Some(m) = history.iter_mut().find(|m| m.id == assistant_msg_id) {
                if let Some(calls) = &mut m.tool_calls {
                    for call in calls.iter_mut() {
                        if call.id == tc.id {
                            call.output = Some(tool_output.clone());
                        }
                    }
                }
            }
            host.emit(AiAgentEvent::MessageAppended {
                message: tool_message,
            });
            host.emit(AiAgentEvent::ToolCallOutput {
                message_id: assistant_msg_id.clone(),
                tool_call_id: tc.id.clone(),
                output: tool_output,
            });

            tc_idx += 1;
        }
    }

    if stop_requested || *shared.session_cancel.borrow() {
        cleanup_stopped(&mut history, &host, &shared);
        host.emit(AiAgentEvent::AgentStatus {
            status: AiAgentStatus::Idle,
        });
        host.emit(AiAgentEvent::RunFinished {
            reason: AiRunFinishReason::Stopped,
            error: None,
            max_iterations: None,
            verification: latest_verification.clone(),
        });
        return AgentRunOutcome {
            reason: AiRunFinishReason::Stopped,
            error: None,
            verification: latest_verification,
            final_message: final_message.or_else(|| extract_final_message(&history)),
        };
    }

    if !naturally_finished && iteration >= max_iterations {
        host.emit(AiAgentEvent::AgentStatus {
            status: AiAgentStatus::Idle,
        });
        host.emit(AiAgentEvent::RunFinished {
            reason: AiRunFinishReason::IterationLimit,
            error: None,
            max_iterations: Some(max_iterations),
            verification: latest_verification.clone(),
        });
        return AgentRunOutcome {
            reason: AiRunFinishReason::IterationLimit,
            error: None,
            verification: latest_verification,
            final_message: final_message.or_else(|| extract_final_message(&history)),
        };
    }

    host.emit(AiAgentEvent::AgentStatus {
        status: AiAgentStatus::Idle,
    });
    host.emit(AiAgentEvent::RunFinished {
        reason: AiRunFinishReason::Completed,
        error: None,
        max_iterations: None,
        verification: latest_verification.clone(),
    });
    AgentRunOutcome {
        reason: AiRunFinishReason::Completed,
        error: None,
        verification: latest_verification,
        final_message: final_message.or_else(|| extract_final_message(&history)),
    }
}

