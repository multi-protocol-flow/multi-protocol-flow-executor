/**
 * AI Script Generation & Manipulation Tools
 */

import { useFlowStore } from '@/stores/flow';
import { useUIStore } from '@/stores/ui';
import type { Node, ScriptNodeConfig } from '@/types';

export const scriptToolHandlers = {
  async generate_or_update_script(args: {
    node_uuid?: string;
    script: string;
    node_name?: string;
  }) {
    const flowState = useFlowStore.getState();
    const currentFlow = flowState.flow;
    if (!currentFlow) {
      throw new Error('No active flow to edit scripts in.');
    }

    let targetNode: Node | undefined;

    if (args.node_uuid) {
      targetNode = currentFlow.nodes.find((n) => n.uuid === args.node_uuid);
    } else if (flowState.selectedNodeId) {
      const selected = currentFlow.nodes.find((n) => n.uuid === flowState.selectedNodeId);
      if (selected && selected.type === 'script') {
        targetNode = selected;
      }
    }

    if (targetNode) {
      // 更新现有 Script 节点
      flowState.updateNode(targetNode.uuid, {
        data: {
          ...targetNode.data,
          type: 'script',
          script: args.script,
        } as ScriptNodeConfig,
      });

      flowState.selectNode(targetNode.uuid);
      flowState.centerOnNode(targetNode.uuid);
      useUIStore.getState().setConfigPanelOpen(true);

      return {
        success: true,
        node_uuid: targetNode.uuid,
        action: 'updated',
        name: targetNode.name,
      };
    } else {
      // 创建新的 Script 节点
      const newUuid = crypto.randomUUID();
      const nodeName = args.node_name || `SCRIPT_${currentFlow.nodes.length + 1}`;

      const lastNode = currentFlow.nodes[currentFlow.nodes.length - 1];
      const position = lastNode
        ? { x: lastNode.position.x + 220, y: lastNode.position.y }
        : { x: 150, y: 150 };

      const newNode: Node = {
        uuid: newUuid,
        type: 'script',
        name: nodeName,
        position,
        data: {
          type: 'script',
          script: args.script,
        } as ScriptNodeConfig,
      };

      flowState.addNode(newNode);
      flowState.selectNode(newUuid);
      flowState.centerOnNode(newUuid);
      useUIStore.getState().setConfigPanelOpen(true);

      return {
        success: true,
        node_uuid: newUuid,
        action: 'created',
        name: nodeName,
      };
    }
  },
};
