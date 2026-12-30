/**
 * AI Flow Variable Tools
 *
 * 操作当前流程的兜底变量（`flow.initial_variables`），与 CLI `flow edit variable-set/remove`
 * 及 MCP `flow_variable_set/remove` 对齐。
 */
import { useFlowStore } from '@/stores/flow';

export const flowVariableToolHandlers = {
  async set_flow_variable(args: { key: string; value: unknown }) {
    const state = useFlowStore.getState();
    const currentFlow = state.flow;
    if (!currentFlow) {
      throw new Error('No active flow.');
    }
    state.updateInitialVariables({
      ...(currentFlow.initial_variables ?? {}),
      [args.key]: args.value,
    });
    return { success: true, key: args.key };
  },

  async remove_flow_variable(args: { key: string }) {
    const state = useFlowStore.getState();
    const currentFlow = state.flow;
    if (!currentFlow) {
      throw new Error('No active flow.');
    }
    const current = currentFlow.initial_variables ?? {};
    if (!(args.key in current)) {
      throw new Error(`Variable "${args.key}" not found.`);
    }
    const next: Record<string, unknown> = { ...current };
    delete next[args.key];
    state.updateInitialVariables(next);
    return { success: true, key: args.key };
  },
};
