/**
 * Host-side AI runtime bridge (Tauri commands in `ai_commands.rs`).
 */

import { invoke, Channel } from '@tauri-apps/api/core';
import type {
  AIProviderConfig,
  AIMessage,
  AgentStartParams,
  AiAgentEvent,
  CompactResult,
} from '@/types/ai';

/** Start a host-side ReAct run streaming events over a Tauri channel. */
export async function startAgent(
  params: AgentStartParams,
  onEvent: (ev: AiAgentEvent) => void,
): Promise<void> {
  const channel = new Channel<AiAgentEvent>();
  channel.onmessage = onEvent;
  await invoke<void>('ai_agent_start', { params, onEvent: channel });
}

/** Resolve a pending approval / ask_user request. */
export async function resolveAction(
  runId: string,
  actionId: string,
  approved: boolean,
  trustAll: boolean,
  userResponse?: string,
): Promise<void> {
  await invoke<void>('ai_agent_resolve', {
    runId,
    actionId,
    approved,
    trustAll,
    userResponse: userResponse ?? null,
  });
}

/** Deliver a GUI tool result back to the running loop. */
export async function sendToolResult(
  runId: string,
  toolCallId: string,
  result: unknown,
  uiContext?: string,
): Promise<void> {
  await invoke<void>('ai_agent_tool_result', {
    runId,
    toolCallId,
    result,
    uiContext: uiContext ?? null,
  });
}

/** Steer an active run with a mid-run correction. */
export async function steerAgent(
  runId: string,
  prompt: string,
  images?: string[],
  uiContext?: string,
): Promise<void> {
  await invoke<void>('ai_agent_steer', {
    runId,
    prompt,
    images: images ?? null,
    uiContext: uiContext ?? null,
  });
}

/** Stop an active run. */
export async function stopAgent(runId: string): Promise<void> {
  await invoke<void>('ai_agent_stop', { runId });
}

/** Update the trust mode of an active run. */
export async function setAgentTrust(runId: string, trust: boolean): Promise<void> {
  await invoke<void>('ai_agent_set_trust', { runId, trust });
}

/** Host-side history compaction. */
export async function compactHistory(
  provider: AIProviderConfig,
  messages: AIMessage[],
): Promise<CompactResult> {
  return await invoke<CompactResult>('ai_compact', { provider, messages });
}

/** Connectivity test result (camelCase for UI). */
export interface AiTestConnectionResult {
  success: boolean;
  latencyMs: number;
  error?: string;
}

/** Test provider connectivity. */
export async function testConnection(
  provider: AIProviderConfig,
): Promise<AiTestConnectionResult> {
  try {
    const res = await invoke<{
      success: boolean;
      latency_ms: number;
      error?: string;
    }>('ai_test_connection', { provider });
    return {
      success: res.success,
      latencyMs: res.latency_ms,
      error: res.error,
    };
  } catch (err: unknown) {
    return {
      success: false,
      latencyMs: 0,
      error: err instanceof Error ? err.message : String(err),
    };
  }
}

/** Fetch available model ids. */
export async function fetchModels(provider: AIProviderConfig): Promise<string[]> {
  try {
    return await invoke<string[]>('ai_fetch_models', { provider });
  } catch {
    return [];
  }
}
