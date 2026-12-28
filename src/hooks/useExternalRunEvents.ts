/**
 * 外部运行事件监听（CLI / MCP → GUI 只读展示）
 *
 * - `mpe://mcp-telemetry`：MCP 工具调用摘要（含失败/超时/校验失败）
 * - `mpe://external-run-event`：CLI `mpe run` / MCP 流程工具执行的节点级精简事件
 */
import { useEffect } from 'react';
import { listen } from '@tauri-apps/api/event';
import { isTauriEnv } from '@/lib/platform';
import { useExternalRunStore } from '@/stores/externalRun';
import type { ExternalRunEventPayload, McpTelemetryPayload } from '@/types';

export function useExternalRunEvents() {
  useEffect(() => {
    if (!isTauriEnv()) return;

    const unlistenPromise = Promise.all([
      listen<McpTelemetryPayload>('mpe://mcp-telemetry', (event) => {
        useExternalRunStore.getState().handleTelemetry(event.payload);
      }),
      listen<ExternalRunEventPayload>('mpe://external-run-event', (event) => {
        useExternalRunStore.getState().handleExternalRunEvent(event.payload);
      }),
    ]);

    return () => {
      unlistenPromise
        .then(([unlistenTelemetry, unlistenRunEvent]) => {
          unlistenTelemetry();
          unlistenRunEvent();
        })
        .catch((err) => {
          console.warn('[useExternalRunEvents] Failed to clean up listeners:', err);
        });
    };
  }, []);
}
