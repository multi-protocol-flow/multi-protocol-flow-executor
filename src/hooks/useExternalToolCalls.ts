/**
 * 外部工具调用执行钩子（CLI / MCP → GUI 单写者编辑）
 *
 * 监听 Rust loopback `/tool-call` 广播的 `mpe://external-tool-call`，
 * 在 GUI 前端调用现有 copilot 工具处理器（`dispatchToolCall`）操作当前流程状态并保存，
 * 再通过 `external_tool_call_result` 命令把结果回传给 Rust 请求方。
 */
import { useEffect } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { isTauriEnv } from '@/lib/platform';
import { dispatchToolCall } from '@/services/ai/toolDispatcher';
import { flowStorage } from '@/services/storage/flowStorage';
import { useFlowStore } from '@/stores/flow';
import type { ExternalToolCallEvent, ExternalToolCallOutcome } from '@/types';

/** 执行成功后需要落盘的编辑类工具 */
const EDIT_TOOLS: Record<string, true> = {
  add_node: true,
  update_node_config: true,
  connect_nodes: true,
  disconnect_nodes: true,
  delete_nodes: true,
  clear_canvas: true,
  batch_create_pipeline: true,
  auto_layout: true,
  generate_or_update_script: true,
  set_flow_variable: true,
  remove_flow_variable: true,
};

function isPathInside(filePath: string, dir: string): boolean {
  const fp = filePath.replace(/\\/g, '/').replace(/\/+$/, '');
  const d = dir.replace(/\\/g, '/').replace(/\/+$/, '');
  if (!d) return true;
  return fp === d || fp.startsWith(`${d}/`);
}

async function handleToolCall(event: ExternalToolCallEvent): Promise<void> {
  let outcome: ExternalToolCallOutcome;
  try {
    const { flowUuid, flowsDir, tool } = event;

    if (flowUuid) {
      const list = await flowStorage.listFlows();
      const meta = list.find((f) => f.uuid === flowUuid);
      if (!meta) {
        throw new Error(
          `Flow UUID "${flowUuid}" not found in the MPE GUI flows directory.`,
        );
      }
      if (flowsDir && !isPathInside(meta.filePath, flowsDir)) {
        throw new Error(
          `Flow "${flowUuid}" is outside the requested flows directory "${flowsDir}".`,
        );
      }

      const state = useFlowStore.getState();
      if (state.isDirty) {
        throw new Error(
          'The active flow has unsaved changes in MPE. Save or discard them before editing from CLI/MCP.',
        );
      }
      if (state.flow?.uuid !== flowUuid) {
        const dirtyTab = state.tabs.some((t) => t.uuid === flowUuid && t.isDirty);
        const dirtySession = Boolean(state.tabSessions[flowUuid]?.isDirty);
        if (dirtyTab || dirtySession) {
          throw new Error(
            `Flow "${flowUuid}" has unsaved changes in an open tab. Save or discard them before editing from CLI/MCP.`,
          );
        }
        await dispatchToolCall('open_flow', { uuid: flowUuid });
      }
    }

    const result = await dispatchToolCall(tool, event.arguments ?? {});

    if (EDIT_TOOLS[tool]) {
      await dispatchToolCall('save_current_flow', {});
    }

    outcome = { ok: true, result };
  } catch (err) {
    outcome = {
      ok: false,
      error: err instanceof Error ? err.message : String(err),
    };
  }

  try {
    await invoke('external_tool_call_result', {
      requestId: event.requestId,
      outcome,
    });
  } catch {
    // 请求已超时或 GUI 已关闭：忽略
  }
}

export function useExternalToolCalls() {
  useEffect(() => {
    if (!isTauriEnv()) return;

    // 串行处理外部工具调用，避免多个请求交错修改当前流程
    let chain: Promise<void> = Promise.resolve();
    const enqueue = (event: ExternalToolCallEvent) => {
      chain = chain
        .then(() => handleToolCall(event))
        .catch((err) => {
          console.warn('[useExternalToolCalls] handler failed:', err);
        });
    };

    const unlistenPromise = listen<ExternalToolCallEvent>(
      'mpe://external-tool-call',
      (event) => {
        enqueue(event.payload);
      },
    );

    return () => {
      unlistenPromise
        .then((unlisten) => unlisten())
        .catch((err) => {
          console.warn('[useExternalToolCalls] cleanup failed:', err);
        });
    };
  }, []);
}
