import { describe, it, expect, beforeEach } from 'vitest';
import { buildActionDescription, dispatchToolCall } from '@/services/ai/toolDispatcher';
import { useFlowStore } from '@/stores/flow';
import type { Flow } from '@/types/flow';

describe('toolDispatcher', () => {
  beforeEach(() => {
    const initialFlow: Flow = {
      uuid: 'test-flow',
      name: 'Test Flow',
      initial_variables: {},
      nodes: [],
      connections: [],
    };
    useFlowStore.getState().setFlow(initialFlow);
  });

  it('构造高风险操作的展示描述', () => {
    const descClear = buildActionDescription('clear_canvas', {});
    expect(descClear.description).toContain('清空当前流程画布');

    const descDelete = buildActionDescription('delete_nodes', { node_uuids: ['n1', 'n2'] });
    expect(descDelete.description).toContain('删除 2 个节点');

    const descTerm = buildActionDescription('run_terminal_command', {
      command: 'npm install express',
      cwd: '/workspace/project',
    });
    expect(descTerm.description).toContain('npm install express');
    expect(descTerm.diffSummary).toContain('/workspace/project');
  });

  it('成功分发并执行 add_node 和 connect_nodes 工具', async () => {
    const node1Res = (await dispatchToolCall('add_node', {
      type: 'http:request',
      name: 'HTTP_1',
    })) as { success: boolean; node_uuid: string };

    expect(node1Res.success).toBe(true);
    expect(node1Res.node_uuid).toBeDefined();

    const node2Res = (await dispatchToolCall('add_node', {
      type: 'script',
      name: 'SCRIPT_1',
    })) as { success: boolean; node_uuid: string };

    expect(node2Res.success).toBe(true);

    const connRes = (await dispatchToolCall('connect_nodes', {
      source_node_uuid: node1Res.node_uuid,
      target_node_uuid: node2Res.node_uuid,
    })) as { success: boolean; connection_id: string };

    expect(connRes.success).toBe(true);

    const currentFlow = useFlowStore.getState().flow;
    expect(currentFlow?.nodes).toHaveLength(2);
    expect(currentFlow?.connections).toHaveLength(1);
  });

  it('分发并执行 get_node_type_schema 与 diagnose_flow_errors', async () => {
    const schemaRes = (await dispatchToolCall('get_node_type_schema', {
      node_type: 'http:request',
    })) as { success: boolean; node_type: string; builtin_schema: unknown };
    expect(schemaRes.success).toBe(true);
    expect(schemaRes.node_type).toBe('http:request');
    expect(schemaRes.builtin_schema).toBeDefined();

    const diagRes = (await dispatchToolCall('diagnose_flow_errors', {})) as {
      success: boolean;
      has_execution_report: boolean;
      instruction_for_assistant: string;
    };
    expect(diagRes.success).toBe(true);
    expect(diagRes.instruction_for_assistant).toContain('propose the suggested repair directions');
  });

  it('未知工具抛出错误', async () => {
    await expect(dispatchToolCall('no_such_tool', {})).rejects.toThrow(
      'Unknown AI tool: "no_such_tool"',
    );
  });
});
