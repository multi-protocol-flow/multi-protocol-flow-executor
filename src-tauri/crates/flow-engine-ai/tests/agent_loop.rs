//! Agent loop behavioural tests (ported from `agentLoop.test.ts` plus
//! verification / registry coverage).

use async_trait::async_trait;
use flow_engine_ai::loop_::{
    spawn_agent_run, AgentHost, AgentRunConfig, ModelClient, RunControl,
};
use flow_engine_ai::provider::StreamSink;
use flow_engine_ai::runs::RunRegistry;
use flow_engine_ai::tools::definitions::{tool_definitions, AgentToolMode};
use flow_engine_ai::wire::{
    AgentCommand, AgentRunOutcome, AiAgentEvent, AiMessage, AiMessageRole, AiPendingAction,
    AiProviderConfig, AiRunFinishReason, AiToolCall, AiToolDefinition, ChatCompletionResult,
    PendingResolution,
};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

// ── Scripted model ───────────────────────────────────────────────────

enum ScriptedTurn {
    Reply {
        content: String,
        thought: Option<String>,
        tool_calls: Option<Vec<AiToolCall>>,
    },
    Error(String),
    WaitCancelThenError,
}

#[derive(Clone)]
struct CallRecord {
    messages: Vec<AiMessage>,
    tools: Vec<String>,
}

struct ScriptedModel {
    turns: Mutex<VecDeque<ScriptedTurn>>,
    calls: Mutex<Vec<CallRecord>>,
    call_count: watch::Sender<usize>,
}

impl ScriptedModel {
    fn new(turns: Vec<ScriptedTurn>) -> Arc<Self> {
        let (tx, _) = watch::channel(0usize);
        Arc::new(Self {
            turns: Mutex::new(turns.into()),
            calls: Mutex::new(Vec::new()),
            call_count: tx,
        })
    }

    fn call_subscription(&self) -> watch::Receiver<usize> {
        self.call_count.subscribe()
    }

    fn calls(&self) -> Vec<CallRecord> {
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[async_trait]
impl ModelClient for ScriptedModel {
    async fn call_model(
        &self,
        _provider: &AiProviderConfig,
        messages: &[AiMessage],
        tools: &[AiToolDefinition],
        mut cancel: watch::Receiver<bool>,
        sink: &mut dyn StreamSink,
    ) -> Result<ChatCompletionResult, String> {
        {
            let mut calls = lock(&self.calls);
            calls.push(CallRecord {
                messages: messages.to_vec(),
                tools: tools.iter().map(|t| t.function.name.clone()).collect(),
            });
            let _ = self.call_count.send_replace(calls.len());
        }
        let turn = lock(&self.turns).pop_front().unwrap_or(ScriptedTurn::Reply {
            content: "done".to_string(),
            thought: None,
            tool_calls: None,
        });
        match turn {
            ScriptedTurn::Reply {
                content,
                thought,
                tool_calls,
            } => {
                if !content.is_empty() {
                    sink.on_content(&content);
                }
                if let Some(t) = &thought {
                    sink.on_thought(t);
                }
                if let Some(calls) = &tool_calls {
                    sink.on_tool_calls(calls);
                }
                Ok(ChatCompletionResult {
                    content,
                    thought,
                    tool_calls,
                    finish_reason: Some("stop".to_string()),
                })
            }
            ScriptedTurn::Error(e) => Err(e),
            ScriptedTurn::WaitCancelThenError => {
                loop {
                    if *cancel.borrow() {
                        return Err("aborted".to_string());
                    }
                    if cancel.changed().await.is_err() {
                        return Err("aborted".to_string());
                    }
                }
            }
        }
    }
}

// ── Fake host ────────────────────────────────────────────────────────

struct FakeHost {
    events: Mutex<Vec<AiAgentEvent>>,
    dispatched: Mutex<Vec<(String, Value)>>,
    tool_results: Mutex<HashMap<String, VecDeque<Result<Value, String>>>>,
    resolutions: Mutex<VecDeque<PendingResolution>>,
    resolution_calls: AtomicUsize,
    trusted: AtomicBool,
    summary: Mutex<String>,
    control: Mutex<Option<Arc<RunControl>>>,
    stop_on_dispatch: AtomicBool,
}

impl FakeHost {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            events: Mutex::new(Vec::new()),
            dispatched: Mutex::new(Vec::new()),
            tool_results: Mutex::new(HashMap::new()),
            resolutions: Mutex::new(VecDeque::new()),
            resolution_calls: AtomicUsize::new(0),
            trusted: AtomicBool::new(false),
            summary: Mutex::new("### Active State\n- test".to_string()),
            control: Mutex::new(None),
            stop_on_dispatch: AtomicBool::new(false),
        })
    }

    fn push_result(&self, tool: &str, result: Result<Value, String>) {
        lock(&self.tool_results)
            .entry(tool.to_string())
            .or_default()
            .push_back(result);
    }

    fn push_resolution(&self, approved: bool, user_response: Option<&str>) {
        lock(&self.resolutions).push_back(PendingResolution {
            approved,
            user_response: user_response.map(|s| s.to_string()),
        });
    }

    fn events(&self) -> Vec<AiAgentEvent> {
        lock(&self.events).clone()
    }

    fn dispatched_tools(&self) -> Vec<String> {
        lock(&self.dispatched)
            .iter()
            .map(|(name, _)| name.clone())
            .collect()
    }

    fn tool_messages(&self) -> Vec<AiMessage> {
        self.events()
            .into_iter()
            .filter_map(|ev| match ev {
                AiAgentEvent::MessageAppended { message } if message.role == AiMessageRole::Tool => {
                    Some(message)
                }
                _ => None,
            })
            .collect()
    }

    fn finished(&self) -> Option<(AiRunFinishReason, Option<u32>, Option<String>)> {
        self.events().into_iter().rev().find_map(|ev| match ev {
            AiAgentEvent::RunFinished {
                reason,
                max_iterations,
                error,
                ..
            } => Some((reason, max_iterations, error)),
            _ => None,
        })
    }
}

#[async_trait]
impl AgentHost for FakeHost {
    async fn dispatch_tool(&self, tool_name: &str, args: Value) -> Result<Value, String> {
        lock(&self.dispatched).push((tool_name.to_string(), args));
        if self.stop_on_dispatch.swap(false, Ordering::SeqCst) {
            if let Some(control) = lock(&self.control).clone() {
                control.stop();
            }
        }
        let queued = lock(&self.tool_results)
            .get_mut(tool_name)
            .and_then(|q| q.pop_front());
        match queued {
            Some(res) => res,
            None => Ok(json!({"success": true})),
        }
    }

    async fn request_resolution(&self, _action: &AiPendingAction) -> PendingResolution {
        self.resolution_calls.fetch_add(1, Ordering::SeqCst);
        lock(&self.resolutions).pop_front().unwrap_or_default()
    }

    fn emit(&self, event: AiAgentEvent) {
        lock(&self.events).push(event);
    }

    fn is_trusted(&self) -> bool {
        self.trusted.load(Ordering::SeqCst)
    }

    fn active_state_summary(&self) -> String {
        lock(&self.summary).clone()
    }

    fn mark_trusted(&self) {
        self.trusted.store(true, Ordering::SeqCst);
    }

    fn set_trusted(&self, trust: bool) {
        self.trusted.store(trust, Ordering::SeqCst);
    }

    fn attach_control(&self, control: &Arc<RunControl>) {
        *lock(&self.control) = Some(control.clone());
    }
}

// ── Helpers ──────────────────────────────────────────────────────────

fn provider() -> AiProviderConfig {
    AiProviderConfig {
        base_url: "http://localhost:1/v1".to_string(),
        model: "test".to_string(),
        ..AiProviderConfig::default()
    }
}

fn tool_call(id: &str, name: &str, args: &Value) -> AiToolCall {
    AiToolCall {
        id: id.to_string(),
        r#type: "function".to_string(),
        function: flow_engine_ai::wire::AiFunctionCall {
            name: name.to_string(),
            arguments: args.to_string(),
        },
        output: None,
    }
}

fn user_msg(id: &str, content: &str) -> AiMessage {
    AiMessage {
        id: id.to_string(),
        role: AiMessageRole::User,
        content: content.to_string(),
        timestamp: 1,
        ..AiMessage::default()
    }
}

fn config_with(
    model: Arc<ScriptedModel>,
    history: Vec<AiMessage>,
    max_iterations: u32,
    trust: bool,
) -> AgentRunConfig {
    AgentRunConfig {
        provider: provider(),
        tools: tool_definitions(AgentToolMode::Gui),
        max_iterations,
        always_trust_high_risk: trust,
        steer_prefix: "STEER:".to_string(),
        custom_system_prompt: None,
        active_state_summary: "### Active State\n- test".to_string(),
        history,
        model_client: model,
    }
}

fn reply(content: &str) -> ScriptedTurn {
    ScriptedTurn::Reply {
        content: content.to_string(),
        thought: None,
        tool_calls: None,
    }
}

fn reply_tool(calls: Vec<AiToolCall>) -> ScriptedTurn {
    ScriptedTurn::Reply {
        content: String::new(),
        thought: None,
        tool_calls: Some(calls),
    }
}

async fn run_to_end(
    config: AgentRunConfig,
    host: Arc<FakeHost>,
) -> AgentRunOutcome {
    let (_control, handle) = spawn_agent_run(config, host);
    handle.await.unwrap_or_else(|e| panic!("join error: {e}"))
}

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/agent-replay")
        .join(name)
}

// ── Tests ────────────────────────────────────────────────────────────

#[tokio::test]
async fn basic_tool_loop_fixture_replay() {
    let raw: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture_path("basic-tool-loop.json")).unwrap_or_else(|e| panic!("{e}")),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let history: Vec<AiMessage> =
        serde_json::from_value(raw["history"].clone()).unwrap_or_else(|e| panic!("{e}"));
    let turns: Vec<ScriptedTurn> = raw["turns"]
        .as_array()
        .unwrap_or(&vec![])
        .iter()
        .map(|t| ScriptedTurn::Reply {
            content: t.get("content").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            thought: t.get("thought").and_then(|v| v.as_str()).map(|s| s.to_string()),
            tool_calls: t
                .get("tool_calls")
                .and_then(|v| serde_json::from_value(v.clone()).ok()),
        })
        .collect();
    let model = ScriptedModel::new(turns);
    let host = FakeHost::new();
    host.push_result("list_flows", Ok(json!({"success": true, "flows": []})));
    let config = config_with(
        model.clone(),
        history,
        raw["maxIterations"].as_u64().unwrap_or(5) as u32,
        raw["alwaysTrustHighRisk"].as_bool().unwrap_or(false),
    );
    let outcome = run_to_end(config, host.clone()).await;
    assert_eq!(outcome.reason, AiRunFinishReason::Completed);
    assert_eq!(outcome.final_message.as_deref(), Some("完成"));
    let calls = model.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(host.dispatched_tools(), vec!["list_flows".to_string()]);
    assert_eq!(host.resolution_calls.load(Ordering::SeqCst), 0);
    assert!(calls[0].messages[0].role == AiMessageRole::System);
    assert!(calls[0].messages[0].content.contains("### 0. Tool Hierarchy"));
    assert!(calls[0].messages[0].content.contains("### Active State"));
    assert_eq!(calls[0].tools.len(), 36);
    assert!(calls
        .iter()
        .all(|c| c.messages.iter().all(|m| !m.id.starts_with("synth_tool_"))));
    let completed: Vec<String> = host
        .events()
        .into_iter()
        .filter_map(|ev| match ev {
            AiAgentEvent::AssistantCompleted { message } => Some(message.content),
            _ => None,
        })
        .collect();
    assert!(completed.iter().any(|c| c == "完成"));
}

#[tokio::test]
async fn interrupted_tool_call_fixture_replay_synthesizes_cancelled_result() {
    let raw: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture_path("interrupted-tool-call.json"))
            .unwrap_or_else(|e| panic!("{e}")),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let history: Vec<AiMessage> =
        serde_json::from_value(raw["history"].clone()).unwrap_or_else(|e| panic!("{e}"));
    let model = ScriptedModel::new(vec![reply("完成")]);
    let host = FakeHost::new();
    let config = config_with(model.clone(), history, 5, false);
    let outcome = run_to_end(config, host.clone()).await;
    assert_eq!(outcome.reason, AiRunFinishReason::Completed);
    assert_eq!(outcome.final_message.as_deref(), Some("完成"));
    let calls = model.calls();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].messages.iter().all(|m| m.id != "a2"));
    let synth = calls[0]
        .messages
        .iter()
        .find(|m| m.id == "synth_tool_call_pending")
        .unwrap_or_else(|| panic!("missing synthesized tool result"));
    assert_eq!(synth.role, AiMessageRole::Tool);
    assert_eq!(synth.tool_call_id.as_deref(), Some("call_pending"));
    let payload: Value = serde_json::from_str(&synth.content).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(payload["success"], false);
    assert_eq!(payload["cancelled"], true);
    assert!(payload["message"].as_str().unwrap_or_default().contains("cancelled"));
    assert!(host.dispatched_tools().is_empty());
}

#[tokio::test]
async fn high_risk_tool_rejected_does_not_dispatch() {
    let model = ScriptedModel::new(vec![
        reply_tool(vec![tool_call("c1", "clear_canvas", &json!({}))]),
        reply("done"),
    ]);
    let host = FakeHost::new();
    host.push_resolution(false, None);
    let config = config_with(model, vec![user_msg("u1", "clear")], 5, false);
    let outcome = run_to_end(config, host.clone()).await;
    assert_eq!(outcome.reason, AiRunFinishReason::Completed);
    assert!(host.dispatched_tools().is_empty());
    assert_eq!(host.resolution_calls.load(Ordering::SeqCst), 1);
    let msgs = host.tool_messages();
    assert_eq!(msgs.len(), 1);
    assert!(msgs[0].content.contains("User rejected the operation."));
    assert!(host
        .events()
        .iter()
        .any(|ev| matches!(ev, AiAgentEvent::ApprovalRequest { tool_name, is_user_input: false, .. } if tool_name == "clear_canvas")));
}

#[tokio::test]
async fn trust_mode_executes_high_risk_without_resolution() {
    let model = ScriptedModel::new(vec![
        reply_tool(vec![tool_call("c1", "clear_canvas", &json!({}))]),
        reply("done"),
    ]);
    let host = FakeHost::new();
    let config = config_with(model, vec![user_msg("u1", "clear")], 5, true);
    let outcome = run_to_end(config, host.clone()).await;
    assert_eq!(outcome.reason, AiRunFinishReason::Completed);
    assert_eq!(host.dispatched_tools(), vec!["clear_canvas".to_string()]);
    assert_eq!(host.resolution_calls.load(Ordering::SeqCst), 0);
    assert!(host.events().iter().any(|ev| matches!(
        ev,
        AiAgentEvent::PendingActionUpdated {
            status: flow_engine_ai::wire::AiPendingActionStatus::Approved,
            ..
        }
    )));
}

#[tokio::test]
async fn ask_user_still_waits_in_trust_mode() {
    let model = ScriptedModel::new(vec![
        reply_tool(vec![tool_call(
            "c1",
            "ask_user",
            &json!({"question": "port?", "options": ["8080", "9090"]}),
        )]),
        reply("done"),
    ]);
    let host = FakeHost::new();
    host.push_resolution(true, Some("8080"));
    let config = config_with(model, vec![user_msg("u1", "configure")], 5, true);
    let outcome = run_to_end(config, host.clone()).await;
    assert_eq!(outcome.reason, AiRunFinishReason::Completed);
    assert!(host.dispatched_tools().is_empty());
    assert_eq!(host.resolution_calls.load(Ordering::SeqCst), 1);
    let msgs = host.tool_messages();
    assert_eq!(msgs.len(), 1);
    let parsed: Value = serde_json::from_str(&msgs[0].content).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(parsed["success"], true);
    assert_eq!(parsed["answer"], "8080");
}

#[tokio::test]
async fn steer_interrupts_current_iteration_and_continues() {
    let model = ScriptedModel::new(vec![
        ScriptedTurn::WaitCancelThenError,
        reply("after steer"),
    ]);
    let call_rx = model.call_subscription();
    let host = FakeHost::new();
    let config = config_with(model.clone(), vec![user_msg("u1", "start")], 5, false);
    let (control, handle) = spawn_agent_run(config, host.clone());
    let mut rx = call_rx;
    while *rx.borrow() == 0 {
        rx.changed().await.unwrap_or_else(|e| panic!("{e}"));
    }
    control
        .steer("change plan".to_string(), None, None)
        .unwrap_or_else(|e| panic!("{e}"));
    let outcome = handle.await.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(outcome.reason, AiRunFinishReason::Completed);
    assert_eq!(outcome.final_message.as_deref(), Some("after steer"));
    let calls = model.calls();
    assert_eq!(calls.len(), 2);
    let second = &calls[1];
    assert!(second
        .messages
        .iter()
        .any(|m| m.role == AiMessageRole::User && m.content == "STEER: change plan"));
    assert!(host.events().iter().any(|ev| matches!(
        ev,
        AiAgentEvent::MessageAppended { message }
            if message.role == AiMessageRole::User && message.is_correction == Some(true)
    )));
}

#[tokio::test]
async fn stop_fills_remaining_tool_results_with_cancelled() {
    let model = ScriptedModel::new(vec![reply_tool(vec![
        tool_call("call_a", "list_flows", &json!({})),
        tool_call("call_b", "list_flows", &json!({})),
    ])]);
    let host = FakeHost::new();
    host.stop_on_dispatch.store(true, Ordering::SeqCst);
    let config = config_with(model, vec![user_msg("u1", "run two")], 5, false);
    let outcome = run_to_end(config, host.clone()).await;
    assert_eq!(outcome.reason, AiRunFinishReason::Stopped);
    assert_eq!(host.finished().map(|f| f.0), Some(AiRunFinishReason::Stopped));
    let msgs = host.tool_messages();
    assert!(msgs
        .iter()
        .any(|m| m.tool_call_id.as_deref() == Some("call_b")
            && m.content.contains("Execution aborted by user.")));
    assert!(host
        .events()
        .iter()
        .any(|ev| matches!(ev, AiAgentEvent::AgentStatus { status: flow_engine_ai::wire::AiAgentStatus::Idle })));
}

#[tokio::test]
async fn iteration_limit_stops_without_extra_message() {
    let model = ScriptedModel::new(vec![
        reply_tool(vec![tool_call("c1", "list_flows", &json!({}))]),
        reply_tool(vec![tool_call("c2", "list_flows", &json!({}))]),
        reply("never"),
    ]);
    let host = FakeHost::new();
    let config = config_with(model.clone(), vec![user_msg("u1", "loop")], 2, false);
    let outcome = run_to_end(config, host.clone()).await;
    assert_eq!(outcome.reason, AiRunFinishReason::IterationLimit);
    assert_eq!(model.calls().len(), 2);
    let finished = host.finished().unwrap_or_else(|| panic!("missing RunFinished"));
    assert_eq!(finished.0, AiRunFinishReason::IterationLimit);
    assert_eq!(finished.1, Some(2));
    let assistant_msgs: Vec<AiMessage> = host
        .events()
        .into_iter()
        .filter_map(|ev| match ev {
            AiAgentEvent::AssistantCompleted { message } => Some(message),
            _ => None,
        })
        .collect();
    assert_eq!(assistant_msgs.len(), 2);
    assert!(assistant_msgs.iter().all(|m| m.tool_calls.is_some()));
}

#[tokio::test]
async fn verification_tracks_batch_invalid_result() {
    let model = ScriptedModel::new(vec![
        reply_tool(vec![tool_call("c1", "batch_create_pipeline", &json!({"nodes": []}))]),
        reply("done"),
    ]);
    let host = FakeHost::new();
    host.push_result(
        "batch_create_pipeline",
        Ok(json!({
            "success": true,
            "verification": {"status": "invalid", "errors": ["E_VAL: bad"]}
        })),
    );
    let outcome = run_to_end(
        config_with(model, vec![user_msg("u1", "create")], 5, false),
        host,
    )
    .await;
    assert_eq!(outcome.reason, AiRunFinishReason::Completed);
    let verification = outcome.verification.unwrap_or_else(|| panic!("missing verification"));
    assert_eq!(verification.status, "invalid");
    assert_eq!(verification.errors, vec!["E_VAL: bad".to_string()]);
}

#[tokio::test]
async fn model_error_finishes_with_error_event() {
    let model = ScriptedModel::new(vec![ScriptedTurn::Error("boom".to_string())]);
    let host = FakeHost::new();
    let outcome = run_to_end(
        config_with(model, vec![user_msg("u1", "hi")], 5, false),
        host.clone(),
    )
    .await;
    assert_eq!(outcome.reason, AiRunFinishReason::Error);
    assert_eq!(outcome.error.as_deref(), Some("boom"));
    assert!(host.events().iter().any(|ev| matches!(
        ev,
        AiAgentEvent::AgentStatus {
            status: flow_engine_ai::wire::AiAgentStatus::Error
        }
    )));
    assert!(host.events().iter().any(|ev| matches!(
        ev,
        AiAgentEvent::RunFinished {
            reason: AiRunFinishReason::Error,
            ..
        }
    )));
}

#[tokio::test]
async fn verification_tracks_batch_and_run_flow_status() {
    let model = ScriptedModel::new(vec![
        reply_tool(vec![tool_call("c1", "batch_create_pipeline", &json!({"nodes": []}))]),
        reply_tool(vec![tool_call("c2", "run_flow", &json!({}))]),
        reply("all good"),
    ]);
    let host = FakeHost::new();
    host.push_result(
        "batch_create_pipeline",
        Ok(json!({
            "success": true,
            "verification": {"status": "invalid", "errors": ["E_VAL: bad"]}
        })),
    );
    host.push_result(
        "run_flow",
        Ok(json!({
            "success": true,
            "status": "success",
            "diagnostic_summary": "All executed nodes succeeded."
        })),
    );
    let config = config_with(model, vec![user_msg("u1", "create")], 5, false);
    let outcome = run_to_end(config, host.clone()).await;
    assert_eq!(outcome.reason, AiRunFinishReason::Completed);
    let verification = outcome.verification.unwrap_or_else(|| panic!("missing verification"));
    assert_eq!(verification.status, "passed");
    assert!(verification.errors.is_empty());
    assert_eq!(host.finished().and_then(|f| f.2), None);
    assert!(host.events().iter().any(|ev| matches!(
        ev,
        AiAgentEvent::RunFinished {
            verification: Some(v),
            ..
        } if v.status == "passed"
    )));
}

#[tokio::test]
async fn verification_tracks_run_flow_failure_and_invalid() {
    for (status_value, expected) in [
        (
            json!({"success": false, "status": "failed", "diagnostic_summary": "Node \"x\" failed: boom", "error": "boom"}),
            "failed",
        ),
        (
            json!({"success": false, "status": "invalid", "diagnostic_summary": "Flow validation failed:\n[E] missing", "error": "missing"}),
            "invalid",
        ),
    ] {
        let model = ScriptedModel::new(vec![
            reply_tool(vec![tool_call("c1", "run_flow", &json!({}))]),
            reply("stop"),
        ]);
        let host = FakeHost::new();
        host.push_result("run_flow", Ok(status_value));
        let config = config_with(model, vec![user_msg("u1", "run")], 5, false);
        let outcome = run_to_end(config, host).await;
        let verification = outcome.verification.unwrap_or_else(|| panic!("missing verification"));
        assert_eq!(verification.status, expected);
        assert!(!verification.errors.is_empty());
    }
}

#[tokio::test]
async fn verification_marks_dispatch_error_as_failed() {
    let model = ScriptedModel::new(vec![
        reply_tool(vec![tool_call("c1", "run_flow", &json!({}))]),
        reply("done"),
    ]);
    let host = FakeHost::new();
    host.push_result("run_flow", Err("Environment not found: missing".to_string()));
    let outcome = run_to_end(
        config_with(model, vec![user_msg("u1", "run")], 5, false),
        host,
    )
    .await;
    let verification = outcome.verification.unwrap_or_else(|| panic!("missing verification"));
    assert_eq!(verification.status, "failed");
    assert!(verification
        .errors
        .iter()
        .any(|e| e.contains("Environment not found: missing")));
}

#[tokio::test]
async fn run_registry_errors_and_cleanup() {
    let registry = RunRegistry::new();
    let err = registry
        .apply_command("missing", AgentCommand::Stop)
        .err()
        .unwrap_or_else(|| panic!("expected unknown run error"));
    assert_eq!(err, "unknown AI run: missing");

    let model = ScriptedModel::new(vec![ScriptedTurn::WaitCancelThenError]);
    let host = FakeHost::new();
    let config = config_with(model, vec![user_msg("u1", "wait")], 5, false);
    registry
        .start("run-1".to_string(), config, host)
        .unwrap_or_else(|e| panic!("{e}"));
    let model2 = ScriptedModel::new(vec![ScriptedTurn::WaitCancelThenError]);
    let host2 = FakeHost::new();
    let config2 = config_with(model2, vec![user_msg("u1", "wait")], 5, false);
    let err = registry
        .start("run-1".to_string(), config2, host2)
        .err()
        .unwrap_or_else(|| panic!("expected duplicate run error"));
    assert_eq!(err, "AI run already active: run-1");

    registry
        .apply_command("run-1", AgentCommand::Stop)
        .unwrap_or_else(|e| panic!("{e}"));
    for _ in 0..200 {
        if !registry.is_active("run-1") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(!registry.is_active("run-1"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_registry_concurrent_start_allows_only_one() {
    let registry = Arc::new(RunRegistry::new());
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let mut joins = Vec::new();
    for _ in 0..2 {
        let reg = registry.clone();
        let b = barrier.clone();
        let model = ScriptedModel::new(vec![ScriptedTurn::WaitCancelThenError]);
        let host = FakeHost::new();
        let config = config_with(model, vec![user_msg("u1", "wait")], 5, false);
        joins.push(tokio::task::spawn_blocking(move || {
            b.wait();
            reg.start("run-race".to_string(), config, host)
        }));
    }
    let mut ok = 0usize;
    let mut err = 0usize;
    for join in joins {
        match join.await.unwrap_or_else(|e| panic!("{e}")) {
            Ok(()) => ok += 1,
            Err(_) => err += 1,
        }
    }
    assert_eq!(ok, 1);
    assert_eq!(err, 1);
    registry
        .apply_command("run-race", AgentCommand::Stop)
        .unwrap_or_else(|e| panic!("{e}"));
    for _ in 0..200 {
        if !registry.is_active("run-race") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(!registry.is_active("run-race"));
}
