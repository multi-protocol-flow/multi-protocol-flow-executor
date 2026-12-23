//! Message sanitization, pruning, compaction prompts and token estimation.
//!
//! Ported behaviour-equivalently from `openaiClient.ts` and `contextBuilder.ts`.

use crate::wire::{AiMessage, AiMessageRole, AiMessageStatus, AiToolCall};
use serde_json::json;
use std::collections::{HashMap, HashSet};

/// Return a random lowercase hex suffix of length `n`.
pub(crate) fn rand_suffix(n: usize) -> String {
    let s = uuid::Uuid::new_v4().simple().to_string();
    s.chars().take(n).collect()
}

/// Ensure a tool-call arguments string is valid JSON (defaults to `"{}"`).
pub fn safe_json_arguments(raw: Option<&str>) -> String {
    let Some(raw) = raw else {
        return "{}".to_string();
    };
    if raw.trim().is_empty() {
        return "{}".to_string();
    }
    if serde_json::from_str::<serde_json::Value>(raw).is_ok() {
        raw.trim().to_string()
    } else {
        "{}".to_string()
    }
}

fn has_assistant_payload(m: &AiMessage) -> bool {
    let has_content = !m.content.trim().is_empty();
    let has_thought = m
        .thought
        .as_deref()
        .map(|t| !t.trim().is_empty())
        .unwrap_or(false);
    let has_tool_calls = m
        .tool_calls
        .as_ref()
        .map(|t| !t.is_empty())
        .unwrap_or(false);
    has_content || has_thought || has_tool_calls
}

/// Strictly sanitize the message sequence for OpenAI-compatible wire contracts.
pub fn sanitize_chat_messages(messages: Vec<AiMessage>) -> Vec<AiMessage> {
    let valid: Vec<AiMessage> = messages
        .into_iter()
        .filter(|m| {
            if m.status == Some(AiMessageStatus::Error) {
                return false;
            }
            if m.role == AiMessageRole::Assistant {
                return has_assistant_payload(m);
            }
            true
        })
        .collect();

    let mut result: Vec<AiMessage> = Vec::new();
    let mut i = 0usize;
    while i < valid.len() {
        let current = &valid[i];
        let has_calls = current
            .tool_calls
            .as_ref()
            .map(|c| !c.is_empty())
            .unwrap_or(false);
        if current.role != AiMessageRole::Assistant || !has_calls {
            if current.role == AiMessageRole::Tool {
                i += 1;
                continue;
            }
            result.push(current.clone());
            i += 1;
            continue;
        }

        let now = now_ms();
        let sanitized_tool_calls: Vec<AiToolCall> = current
            .tool_calls
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|tc| AiToolCall {
                id: if tc.id.is_empty() {
                    format!("call_{}_{}", now, rand_suffix(4))
                } else {
                    tc.id
                },
                r#type: "function".to_string(),
                function: crate::wire::AiFunctionCall {
                    name: if tc.function.name.is_empty() {
                        "unknown_tool".to_string()
                    } else {
                        tc.function.name
                    },
                    arguments: safe_json_arguments(Some(&tc.function.arguments)),
                },
                output: tc.output,
            })
            .collect();

        let mut sanitized_assistant = current.clone();
        sanitized_assistant.tool_calls = Some(sanitized_tool_calls.clone());
        result.push(sanitized_assistant);

        let expected_ids: HashSet<&str> =
            sanitized_tool_calls.iter().map(|tc| tc.id.as_str()).collect();
        let mut matched: HashMap<String, AiMessage> = HashMap::new();
        let mut deferred: Vec<AiMessage> = Vec::new();

        let mut j = i + 1;
        while j < valid.len() {
            let next = &valid[j];
            let next_has_calls = next
                .tool_calls
                .as_ref()
                .map(|c| !c.is_empty())
                .unwrap_or(false);
            if next.role == AiMessageRole::Assistant && next_has_calls {
                break;
            }
            let matches_tool = next.role == AiMessageRole::Tool
                && next
                    .tool_call_id
                    .as_deref()
                    .map(|id| expected_ids.contains(id))
                    .unwrap_or(false);
            if matches_tool {
                let id = next.tool_call_id.clone().unwrap_or_default();
                matched.entry(id).or_insert_with(|| next.clone());
            } else {
                deferred.push(next.clone());
            }
            j += 1;
        }

        for tc in &sanitized_tool_calls {
            if let Some(found) = matched.get(&tc.id) {
                let mut m = found.clone();
                if m.content.trim().is_empty() {
                    m.content = "{}".to_string();
                }
                m.name = Some(tc.function.name.clone());
                result.push(m);
            } else {
                result.push(AiMessage {
                    id: format!("synth_tool_{}", tc.id),
                    role: AiMessageRole::Tool,
                    tool_call_id: Some(tc.id.clone()),
                    name: Some(tc.function.name.clone()),
                    content: json!({
                        "success": false,
                        "cancelled": true,
                        "message": "Tool call was cancelled or interrupted."
                    })
                    .to_string(),
                    timestamp: current.timestamp + 1,
                    ..AiMessage::default()
                });
            }
        }

        for d in deferred {
            if d.role != AiMessageRole::Tool {
                result.push(d);
            }
        }
        i = j;
    }
    result
}

fn take_chars(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

/// Prune history before sending: strip archived/error messages, inject summary
/// prefix, drop stale images/thoughts and truncate old large tool outputs.
pub fn prune_messages_for_sending(history: &[AiMessage], steer_prefix: &str) -> Vec<AiMessage> {
    let active: Vec<AiMessage> = history
        .iter()
        .filter(|m| m.status != Some(AiMessageStatus::Error) && !m.is_archived.unwrap_or(false))
        .cloned()
        .collect();

    let total = active.len();
    let last_assistant_index = active
        .iter()
        .rposition(|m| m.role == AiMessageRole::Assistant);
    let user_indices: Vec<usize> = active
        .iter()
        .enumerate()
        .filter(|(_, m)| m.role == AiMessageRole::User)
        .map(|(i, _)| i)
        .collect();
    let recent_user_indices: HashSet<usize> = user_indices
        .iter()
        .skip(user_indices.len().saturating_sub(2))
        .copied()
        .collect();

    active
        .into_iter()
        .enumerate()
        .map(|(idx, mut m)| {
            if m.is_summary.unwrap_or(false) {
                m.content = format!(
                    "[Previous Conversation Summary & Key Milestones]:\n{}",
                    m.content
                );
                return m;
            }
            if m.role == AiMessageRole::User {
                let is_recent = recent_user_indices.contains(&idx);
                if m.is_correction.unwrap_or(false) {
                    m.content = format!("{} {}", steer_prefix, m.content);
                }
                if !is_recent {
                    m.images = None;
                }
                return m;
            }
            if m.role == AiMessageRole::Assistant {
                if Some(idx) != last_assistant_index {
                    m.thought = None;
                }
                return m;
            }
            if m.role == AiMessageRole::Tool && idx + 3 < total && m.content.chars().count() > 800
            {
                let mut truncated = take_chars(&m.content, 300);
                truncated.push_str("\n... [output truncated for context limit]");
                m.content = truncated;
            }
            m
        })
        .collect()
}

/// Compaction system prompt.
pub fn build_compaction_system_prompt() -> String {
    "You are the Context Compaction Engine for MPE (Multi-Protocol Flow Executor).

Your goal is to compress the preceding conversation and tool interaction history into an ultra-dense, structured, highly accurate state summary.

OUTPUT STRUCTURE (Strict Markdown):
### Objective & Flow Architecture
- **Overall Goal**: Brief statement of what the user is trying to accomplish.
- **Workflow Milestones**: Key nodes created, updated, or deleted, and verified working (include exact Node Names, Types, and IDs if available).

### Key Variables & Specifications
- **Variables & Mappings**: Crucial variable names, values, or extractor JSONPaths identified (e.g. `{{TOKEN}}`, `$.body.data.id`).
- **Endpoints & Contracts**: Target URLs, protocols, ports, or API endpoints configured.

### Current Status & Next Actions
- **Current State**: Where the user and agent left off.
- **Pending Tasks**: Unresolved items, next steps to execute, or failures that need fixing.
- **Constraints & Learnings**: User preferences, errors encountered, or specific execution rules.

RULES:
1. Strip all raw HTTP payloads, lengthy HTML/JSON response dumps, and verbose CLI terminal logs.
2. Keep the summary concise, dense, factual, and strictly under 350 words.
3. Preserve exact names, variable references, and configuration keys so future actions remain seamless."
        .to_string()
}

/// Build the compact conversation transcript for compaction.
pub fn build_compaction_user_prompt(messages: &[AiMessage]) -> String {
    let mut lines: Vec<String> = vec![
        "Please summarize the following conversation history into the structured format:".to_string(),
    ];
    for m in messages {
        if m.is_summary.unwrap_or(false) {
            lines.push(format!("\n[Previous Summary]:\n{}", m.content));
            continue;
        }
        match m.role {
            AiMessageRole::User => {
                if m.content.is_empty() {
                    lines.push("\n[User]: (sent image attachments)".to_string());
                } else {
                    lines.push(format!("\n[User]: {}", m.content));
                }
            }
            AiMessageRole::Assistant => {
                let mut text = m.content.clone();
                if let Some(calls) = &m.tool_calls {
                    if !calls.is_empty() {
                        let joined = calls
                            .iter()
                            .map(|tc| {
                                format!("{}({})", tc.function.name, tc.function.arguments)
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        text.push_str(&format!("\n[Tool Calls]: {}", joined));
                    }
                }
                lines.push(format!("\n[Assistant]: {}", text.trim()));
            }
            AiMessageRole::Tool => {
                let out = &m.content;
                let snippet = if out.chars().count() > 300 {
                    format!("{}...", take_chars(out, 297))
                } else {
                    out.clone()
                };
                lines.push(format!(
                    "\n[Tool Output ({})]: {}",
                    m.name.as_deref().unwrap_or("tool"),
                    snippet
                ));
            }
            AiMessageRole::System => {}
        }
    }
    lines.join("\n")
}

/// Estimate token consumption of messages (mixed-character heuristic).
pub fn estimate_tokens(messages: &[AiMessage]) -> u32 {
    let mut chars: usize = 0;
    for m in messages {
        chars += m.content.chars().count();
        if let Some(t) = &m.thought {
            chars += t.chars().count();
        }
        if let Some(calls) = &m.tool_calls {
            for tc in calls {
                chars += tc.function.name.chars().count();
                chars += tc.function.arguments.chars().count();
                if let Some(out) = &tc.output {
                    chars += out.chars().count();
                }
            }
        }
    }
    (chars as f64 / 1.8).round().max(1.0) as u32
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, role: AiMessageRole, content: &str) -> AiMessage {
        AiMessage {
            id: id.to_string(),
            role,
            content: content.to_string(),
            timestamp: 1,
            ..AiMessage::default()
        }
    }

    #[test]
    fn safe_json_arguments_defaults() {
        assert_eq!(safe_json_arguments(None), "{}");
        assert_eq!(safe_json_arguments(Some("  ")), "{}");
        assert_eq!(safe_json_arguments(Some("{bad")), "{}");
        assert_eq!(safe_json_arguments(Some(" {\"a\":1} ")), "{\"a\":1}");
    }

    #[test]
    fn sanitize_synthesizes_missing_tool_result_and_drops_orphans() {
        let assistant = AiMessage {
            id: "a".into(),
            role: AiMessageRole::Assistant,
            tool_calls: Some(vec![AiToolCall {
                id: "c1".into(),
                r#type: "function".into(),
                function: crate::wire::AiFunctionCall {
                    name: "x".into(),
                    arguments: "".into(),
                },
                output: None,
            }]),
            timestamp: 1,
            ..AiMessage::default()
        };
        let out = sanitize_chat_messages(vec![
            msg("u", AiMessageRole::User, "hi"),
            msg("orphan", AiMessageRole::Tool, "{}"),
            assistant,
            msg("t-other", AiMessageRole::Tool, "{}"),
        ]);
        assert_eq!(out.len(), 3);
        assert_eq!(out[1].tool_calls.as_ref().map(|c| c.len()), Some(1));
        assert_eq!(
            out[1].tool_calls.as_ref().map(|c| c[0].function.arguments.clone()),
            Some("{}".to_string())
        );
        assert_eq!(out[2].id, "synth_tool_c1");
    }

    #[test]
    fn prune_strips_old_images_and_thoughts() {
        let mut u1 = msg("u1", AiMessageRole::User, "first");
        u1.images = Some(vec!["img1".into()]);
        let mut u2 = msg("u2", AiMessageRole::User, "second");
        u2.images = Some(vec!["img2".into()]);
        let mut a1 = msg("a1", AiMessageRole::Assistant, "one");
        a1.thought = Some("t1".into());
        let mut u3 = msg("u3", AiMessageRole::User, "third");
        u3.images = Some(vec!["img3".into()]);
        u3.is_correction = Some(true);
        let a2 = msg("a2", AiMessageRole::Assistant, "final");
        let out = prune_messages_for_sending(&[u1, a1, u2, u3, a2], "STEER:");
        assert!(out[0].images.is_none());
        assert!(out[1].thought.is_none());
        assert_eq!(out[2].images.as_ref().map(|v| v.len()), Some(1));
        assert_eq!(out[3].content, "STEER: third");
        assert_eq!(out[2].content, "second");
    }

    #[test]
    fn estimate_tokens_has_floor() {
        assert_eq!(estimate_tokens(&[]), 1);
    }
}
