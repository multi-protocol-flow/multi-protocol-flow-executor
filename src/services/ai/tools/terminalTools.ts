/**
 * AI 终端命令执行工具 (PowerShell on Windows / sh on macOS & Linux)
 */

import { invoke } from '@tauri-apps/api/core';
import { useAIStore } from '@/stores/ai';

export interface AiCommandExecutionResult {
  exit_code: number | null;
  stdout: string;
  stderr: string;
  timed_out: boolean;
  duration_ms: number;
}

export const terminalToolHandlers = {
  run_terminal_command: async (args: {
    command: string;
    cwd?: string;
    timeout_secs?: number;
    stdin?: string;
  }) => {
    const activeWs = useAIStore.getState().activeWorkspace;
    const targetDir = args.cwd || activeWs?.path;

    const result = await invoke<AiCommandExecutionResult>('ai_execute_command', {
      command: args.command,
      cwd: targetDir || null,
      timeoutSecs: args.timeout_secs ?? null,
      stdin: args.stdin ?? null,
    });

    return {
      command: args.command,
      cwd: targetDir || null,
      exit_code: result.exit_code,
      stdout: result.stdout,
      stderr: result.stderr,
      timed_out: result.timed_out,
      duration_ms: result.duration_ms,
    };
  },
};
