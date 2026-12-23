//! Wire contracts shared by the GUI (Tauri channel), the CLI and the agent loop.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// OpenAI-compatible provider configuration (camelCase JSON, `snake_case` TOML aliases).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiProviderConfig {
    /// Unique provider id (GUI settings).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// API base URL.
    #[serde(default, alias = "base_url")]
    pub base_url: String,
    /// API key.
    #[serde(default, alias = "api_key")]
    pub api_key: String,
    /// Model name.
    #[serde(default)]
    pub model: String,
    /// Sampling temperature (defaults to 0.1 on the wire).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// Max output tokens.
    #[serde(default, alias = "max_tokens", skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// Custom request headers.
    #[serde(default, alias = "custom_headers", skip_serializing_if = "Option::is_none")]
    pub custom_headers: Option<BTreeMap<String, String>>,
}

/// Message role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum AiMessageRole {
    /// System prompt.
    System,
    /// User message.
    #[default]
    User,
    /// Assistant message.
    Assistant,
    /// Tool result message.
    Tool,
}


/// Message streaming/UI status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AiMessageStatus {
    /// Being sent.
    Sending,
    /// Streaming.
    Streaming,
    /// Done.
    Done,
    /// Error card.
    Error,
}

/// Compaction metadata attached to a summary message.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiCompactMeta {
    /// Number of compressed messages.
    pub compressed_message_count: usize,
    /// Original token estimate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_token_estimate: Option<u32>,
    /// Compaction timestamp.
    pub timestamp: i64,
}

/// One tool call attached to an assistant message.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AiToolCall {
    /// Tool call id.
    pub id: String,
    /// Tool call type ("function").
    #[serde(rename = "type", default = "default_function_type")]
    pub r#type: String,
    /// Function call payload.
    pub function: AiFunctionCall,
    /// Tool execution output string (populated after execution).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

/// Function name + JSON string arguments.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AiFunctionCall {
    /// Function name.
    pub name: String,
    /// Arguments as JSON text.
    pub arguments: String,
}

fn default_function_type() -> String {
    "function".to_string()
}

/// Conversation message (matches `src/types/ai.ts` `AIMessage`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiMessage {
    /// Message id.
    pub id: String,
    /// Role.
    pub role: AiMessageRole,
    /// Text content.
    #[serde(default)]
    pub content: String,
    /// Image data URLs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<Vec<String>>,
    /// Tool calls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<AiToolCall>>,
    /// Tool call id for tool messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// Tool name for tool messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Reasoning/thought text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought: Option<String>,
    /// Timestamp (ms).
    #[serde(default)]
    pub timestamp: i64,
    /// Status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<AiMessageStatus>,
    /// Whether this user message is a mid-run steer correction.
    #[serde(rename = "isCorrection", default, skip_serializing_if = "Option::is_none")]
    pub is_correction: Option<bool>,
    /// Whether this is a compaction summary.
    #[serde(rename = "isSummary", default, skip_serializing_if = "Option::is_none")]
    pub is_summary: Option<bool>,
    /// Compaction metadata.
    #[serde(rename = "compactMeta", default, skip_serializing_if = "Option::is_none")]
    pub compact_meta: Option<AiCompactMeta>,
    /// Archived flag (skipped when sending).
    #[serde(rename = "isArchived", default, skip_serializing_if = "Option::is_none")]
    pub is_archived: Option<bool>,
    /// Error text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Default for AiMessage {
    fn default() -> Self {
        Self {
            id: String::new(),
            role: AiMessageRole::User,
            content: String::new(),
            images: None,
            tool_calls: None,
            tool_call_id: None,
            name: None,
            thought: None,
            timestamp: 0,
            status: None,
            is_correction: None,
            is_summary: None,
            compact_meta: None,
            is_archived: None,
            error: None,
        }
    }
}

/// Tool definition in `OpenAI` function-calling format.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiToolDefinition {
    /// Always "function".
    #[serde(rename = "type", default = "default_function_type")]
    pub r#type: String,
    /// Function schema.
    pub function: AiToolFunctionDefinition,
}

/// Function schema of a tool definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiToolFunctionDefinition {
    /// Tool name.
    pub name: String,
    /// Human description.
    pub description: String,
    /// JSON schema parameters.
    pub parameters: Value,
}

/// Pending action status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AiPendingActionStatus {
    /// Awaiting user decision.
    Pending,
    /// Approved.
    Approved,
    /// Rejected.
    Rejected,
}

/// High-risk operation approval record.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiPendingAction {
    /// Action id.
    pub id: String,
    /// Related tool call id.
    pub tool_call_id: String,
    /// Tool name.
    pub tool_name: String,
    /// Parsed arguments.
    pub args: Value,
    /// Human readable description.
    pub description: String,
    /// Optional diff summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_summary: Option<String>,
    /// Status.
    pub status: AiPendingActionStatus,
    /// Created timestamp (ms).
    pub created_at: i64,
    /// Whether this is a human-input request (`ask_user`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_user_input: Option<bool>,
    /// User response text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_response: Option<String>,
}

/// Verification status tracked across the `ReAct` loop.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiVerification {
    /// passed | failed | invalid | `not_run`
    pub status: String,
    /// Error strings.
    #[serde(default)]
    pub errors: Vec<String>,
}

/// Agent status reported to the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiAgentStatus {
    /// Idle.
    Idle,
    /// Waiting on model.
    Thinking,
    /// Executing tools.
    ExecutingTools,
    /// Waiting for confirmation/input.
    WaitingConfirmation,
    /// Error.
    Error,
}

/// Run finish reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiRunFinishReason {
    /// Natural completion (no more tool calls).
    Completed,
    /// Iteration budget exhausted.
    IterationLimit,
    /// Cancelled by user.
    Stopped,
    /// Unhandled error.
    Error,
}

/// Streamed events emitted by the host-side `ReAct` loop.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AiAgentEvent {
    /// A streaming assistant placeholder was created.
    AssistantStarted {
        /// Message id.
        message_id: String,
    },
    /// Content delta chunk.
    ContentDelta {
        /// Message id.
        message_id: String,
        /// Delta text.
        delta: String,
    },
    /// Thought delta chunk.
    ThoughtDelta {
        /// Message id.
        message_id: String,
        /// Delta text.
        delta: String,
    },
    /// Streaming tool call snapshot update.
    ToolCallsUpdated {
        /// Message id.
        message_id: String,
        /// Current tool calls.
        tool_calls: Vec<AiToolCall>,
    },
    /// Assistant message finalized.
    AssistantCompleted {
        /// Final message.
        message: AiMessage,
    },
    /// Empty assistant placeholder discarded.
    AssistantDiscarded {
        /// Message id.
        message_id: String,
    },
    /// A message (tool result, steer user message, etc.) appended to history.
    MessageAppended {
        /// Appended message.
        message: AiMessage,
    },
    /// Tool call output attached to the assistant message.
    ToolCallOutput {
        /// Assistant message id.
        message_id: String,
        /// Tool call id.
        tool_call_id: String,
        /// Output string.
        output: String,
    },
    /// Tool call started executing.
    ToolCallStarted {
        /// Tool call id.
        tool_call_id: String,
    },
    /// Tool call finished executing.
    ToolCallFinished {
        /// Tool call id.
        tool_call_id: String,
    },
    /// GUI must execute a tool and send back the result.
    ExecutionRequest {
        /// Tool call id.
        tool_call_id: String,
        /// Tool name.
        name: String,
        /// Parsed arguments.
        arguments: Value,
    },
    /// Approval or `ask_user` request.
    ApprovalRequest {
        /// Action id.
        id: String,
        /// Tool call id.
        tool_call_id: String,
        /// Tool name.
        tool_name: String,
        /// Parsed arguments.
        args: Value,
        /// Created timestamp (ms).
        created_at: i64,
        /// Human input request flag.
        is_user_input: bool,
    },
    /// Pending action status update.
    PendingActionUpdated {
        /// Action id.
        id: String,
        /// New status.
        status: AiPendingActionStatus,
        /// Optional user response.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user_response: Option<String>,
    },
    /// Agent status change.
    AgentStatus {
        /// Status.
        status: AiAgentStatus,
    },
    /// Run finished.
    RunFinished {
        /// Finish reason.
        reason: AiRunFinishReason,
        /// Error message for reason=error.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// Max iteration count for `reason=iteration_limit`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_iterations: Option<u32>,
        /// Final verification snapshot.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        verification: Option<AiVerification>,
    },
}

/// Commands sent into a running agent.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "camelCase")]
pub enum AgentCommand {
    /// Resolve a pending approval / `ask_user` action.
    Resolve {
        /// Action id.
        action_id: String,
        /// Approved flag.
        approved: bool,
        /// Trust all future high-risk actions.
        trust_all: bool,
        /// User response text.
        user_response: Option<String>,
    },
    /// Deliver a tool execution result from the GUI.
    ToolResult {
        /// Tool call id.
        tool_call_id: String,
        /// Result JSON.
        result: Value,
        /// Optional latest UI state summary.
        ui_context: Option<String>,
    },
    /// Steer the agent mid-run.
    Steer {
        /// Prompt text.
        prompt: String,
        /// Optional images.
        images: Option<Vec<String>>,
        /// Optional latest UI state summary.
        ui_context: Option<String>,
    },
    /// Stop the run.
    Stop,
    /// Change trust mode.
    SetTrust {
        /// Trust flag.
        trust: bool,
    },
}

/// Resolution of a pending action.
#[derive(Debug, Clone, Default)]
pub struct PendingResolution {
    /// Approved flag.
    pub approved: bool,
    /// Optional user input.
    pub user_response: Option<String>,
}

/// Streaming model completion result.
#[derive(Debug, Clone, Default)]
pub struct ChatCompletionResult {
    /// Content text.
    pub content: String,
    /// Thought text.
    pub thought: Option<String>,
    /// Tool calls.
    pub tool_calls: Option<Vec<AiToolCall>>,
    /// Finish reason.
    pub finish_reason: Option<String>,
}

/// Connection test result.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AiTestConnectionResult {
    /// Success flag.
    pub success: bool,
    /// Latency ms.
    pub latency_ms: u64,
    /// Error text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Compaction result.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactResult {
    /// Summary content.
    pub content: String,
    /// Estimated tokens of the original messages.
    pub estimated_tokens: u32,
}

/// Outcome of one agent run.
#[derive(Debug, Clone)]
pub struct AgentRunOutcome {
    /// Finish reason.
    pub reason: AiRunFinishReason,
    /// Error text.
    pub error: Option<String>,
    /// Verification snapshot.
    pub verification: Option<AiVerification>,
    /// Final assistant text (last assistant message without tool calls).
    pub final_message: Option<String>,
}
