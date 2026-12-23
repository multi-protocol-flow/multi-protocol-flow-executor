/**
 * AI 全局动态上下文构建引擎
 */

import { useFlowStore } from '@/stores/flow';
import { usePluginsStore } from '@/stores/plugins';
import { useDatasourceStore } from '@/stores/datasource';
import { useExecutionStore } from '@/stores/execution';
import { useSettingsStore } from '@/stores/settings';
import { useConsoleStore } from '@/stores/console';
import { useAIStore } from '@/stores/ai';
import { useEnvironmentStore } from '@/stores/environment';
/**
 * 提取单个节点配置的关键字段摘要，方便大模型在 Active State 中一眼感知节点配置
 */
export function formatNodeConfigSummary(
  type: string,
  data?: Record<string, unknown>,
): string {
  if (!data) return 'empty config';
  switch (type) {
    case 'http:request': {
      const parts: string[] = [];
      if (data.method) parts.push(String(data.method).toUpperCase());
      if (data.url) parts.push(String(data.url));
      if (data.body_type && data.body_type !== 'none') parts.push(`body_type: ${data.body_type}`);
      if (data.timeout_ms) parts.push(`timeout: ${data.timeout_ms}ms`);
      return parts.join(' | ') || 'default http';
    }
    case 'assertion': {
      const assertions =
        (data.assertions as Array<{ target?: string; operator?: string; expected?: unknown }>) || [];
      const mode = data.mode || 'all';
      const summary = assertions
        .slice(0, 3)
        .map((a) => `${a.target || '?'} ${a.operator || '=='} ${JSON.stringify(a.expected)}`)
        .join(', ');
      return `mode: ${mode}, rules(${assertions.length}): [${summary}${assertions.length > 3 ? '...' : ''}]`;
    }
    case 'conditional': {
      if (data.condition_type === 'advanced') {
        return `advanced: ${String(data.advanced_expression || '')}`;
      }
      return `simple: ${String(data.field_path || '')} ${String(data.operator || 'equal')} ${JSON.stringify(data.expected_value)}`;
    }
    case 'variable:extractor': {
      const mappings =
        (data.output_mappings as Array<{ source?: string; target?: string }>) || [];
      const summary = mappings.map((m) => `${m.source || '?'} -> ${m.target || '?'}`).join(', ');
      const sourceStr = data.source_node_id ? `source_node: ${data.source_node_id}, ` : '';
      return `${sourceStr}mappings(${mappings.length}): [${summary}]`;
    }
    case 'script': {
      const script = String(data.script || '').trim();
      const snippet = script.length > 80 ? script.substring(0, 77) + '...' : script;
      return `script: "${snippet.replace(/\n/g, '\\n')}"`;
    }
    case 'flow:sub': {
      const target = data.target_flow_path || data.target_flow_id || 'unassigned';
      const inherit = data.inherit_all_variables ?? true;
      const exportVars = data.export_all_variables ?? true;
      return `target: ${target}, inherit_vars: ${inherit}, export_vars: ${exportVars}`;
    }
    case 'ws:connect':
    case 'sse:connect':
      return `url: ${data.url || ''}`;
    case 'ws:send_collect':
      return `msg: "${String(data.message || '').substring(0, 40)}", collect: ${data.collect_response ?? true}`;
    case 'tcp:connect':
      return `target: ${data.host || '127.0.0.1'}:${data.port || ''}`;
    case 'udp:bind':
      return `local_port: ${data.local_port || ''}`;
    case 'udp:send_to':
      return `target: ${data.target_addr || '127.0.0.1'}:${data.target_port || ''}, data: "${String(data.data || '').substring(0, 30)}"`;
    case 'graphql:query':
      return `query: "${String(data.query || '').substring(0, 50).replace(/\n/g, ' ')}"`;
    default: {
      const keys = Object.keys(data).filter(
        (k) => k !== 'type' && data[k] !== undefined && data[k] !== '',
      );
      if (keys.length === 0) return '{}';
      const sample = keys
        .slice(0, 4)
        .map((k) => `${k}: ${JSON.stringify(data[k])}`)
        .join(', ');
      return `{ ${sample}${keys.length > 4 ? ', ...' : ''} }`;
    }
  }
}

/**
 * 构建当前应用运行时活跃状态快照 (Active State Summary)
 */
export function buildActiveStateSummary(): string {
  const flowState = useFlowStore.getState();
  const pluginsState = usePluginsStore.getState();
  const datasourceState = useDatasourceStore.getState();
  const executionState = useExecutionStore.getState();
  const settingsState = useSettingsStore.getState();
  const consoleState = useConsoleStore.getState();

  const lines: string[] = ['### Current Project & Workspace Context:'];

  // 1. 流程基本信息
  // 0. 关联的本地项目工作区
  const activeWorkspace = useAIStore.getState().activeWorkspace;
  if (activeWorkspace) {
    lines.push(
      `- **Linked Project Workspace**: "${activeWorkspace.name}" (path: ${activeWorkspace.path}${activeWorkspace.techStack ? `, tech: ${activeWorkspace.techStack}` : ''})`
    );
  }

  const currentFlow = flowState.flow;
  if (currentFlow) {
    lines.push(`- **Current Flow**:`);
    lines.push(`  * UUID: "${currentFlow.uuid}"`);
    lines.push(`  * Name: "${currentFlow.name}"`);
    if (currentFlow.description) {
      lines.push(`  * Description: "${currentFlow.description}"`);
    }
    const envState = useEnvironmentStore.getState();
    lines.push(`  * Active Environment: ${envState.activeEnvironmentName ? `"${envState.activeEnvironmentName}"` : 'None'}`);
    if (envState.environments.length > 0) {
      lines.push(`  * Available Environments: ${envState.environments.map(e => e.name).join(', ')}`);
    }
    lines.push(`  * Node Count: ${currentFlow.nodes.length}`);
    lines.push(`  * Connection Count: ${currentFlow.connections.length}`);

    // 列出节点及配置摘要
    if (currentFlow.nodes.length > 0) {
      lines.push(`  * Nodes & Current Configurations:`);
      for (const node of currentFlow.nodes) {
        const summary = formatNodeConfigSummary(
          node.type,
          node.data as unknown as Record<string, unknown>,
        );
        lines.push(
          `    - [${node.type}] "${node.name}" (uuid: ${node.uuid}, on_error: ${node.on_error ?? 'route_to_false'}, pos: {x: ${Math.round(node.position.x)}, y: ${Math.round(node.position.y)}})`,
        );
        lines.push(`      * Config Summary: ${summary}`);
      }
    }

    // 列出连线摘要
    if (currentFlow.connections.length > 0) {
      lines.push(`  * Connections:`);
      for (const conn of currentFlow.connections) {
        const sourceNode = currentFlow.nodes.find((n) => n.uuid === conn.source_node_uuid);
        const targetNode = currentFlow.nodes.find((n) => n.uuid === conn.target_node_uuid);
        const sourceName = sourceNode ? ` ("${sourceNode.name}")` : '';
        const targetName = targetNode ? ` ("${targetNode.name}")` : '';
        lines.push(
          `    - ${conn.source_node_uuid}${sourceName}:${conn.source_port_id} -> ${conn.target_node_uuid}${targetName}:${conn.target_port_id}`
        );
      }
    }
  } else {
    lines.push(`- **Current Flow**: No flow currently opened.`);
  }

  // 2. 当前选中节点
  if (flowState.selectedNodeId) {
    const selectedNode = currentFlow?.nodes.find(n => n.uuid === flowState.selectedNodeId);
    if (selectedNode) {
      lines.push(`- **Selected Node**: "${selectedNode.name}" (${selectedNode.type}, uuid: ${selectedNode.uuid})`);
      lines.push(`  * Node Configuration Data: ${JSON.stringify(selectedNode.data, null, 2)}`);
    }
  }

  // 3. 已安装插件
  if (pluginsState.installed && pluginsState.installed.length > 0) {
    lines.push(`- **Installed Plugins**:`);
    for (const plugin of pluginsState.installed) {
      lines.push(`  * ${plugin.name} (v${plugin.version ?? 'unknown'}, status: ${plugin.status})`);
    }
  }

  // 4. 数据源插件与连接
  if (datasourceState.descriptions && datasourceState.descriptions.length > 0) {
    lines.push(`- **Datasource Plugins**:`);
    for (const ds of datasourceState.descriptions) {
      const conns = datasourceState.connections.filter((c) => c.datasource_id === ds.id);
      if (conns.length > 0) {
        const connNames = conns.map((c) => `"${c.name || c.display_name}" (id: ${c.id})`).join(', ');
        lines.push(`  * ${ds.display_name} (id: ${ds.id}, connected: true, connections: [${connNames}])`);
      } else {
        lines.push(`  * ${ds.display_name} (id: ${ds.id}, connected: false)`);
      }
    }
  }

  // 5. 执行与控制台状态
  if (executionState.isExecuting) {
    lines.push(`- **Execution Status**: Flow is currently running...`);
  } else if (executionState.report) {
    const report = executionState.report;
    lines.push(`- **Last Execution Report**:`);
    lines.push(`  * Status: ${report.status}`);
    lines.push(`  * Total Duration: ${report.duration_ms}ms`);
    lines.push(`  * Executed Nodes: ${report.executed_count} / ${report.total_nodes}`);

    if (report.flow_error) {
      lines.push(
        `  * Flow-Level Error: [${report.flow_error.error_kind}] (code: ${report.flow_error.error_code || 'none'}) ${report.flow_error.message}`,
      );
    }

    const failedReports = (report.node_reports || []).filter((nr) => nr.status === 'failed');
    if (failedReports.length > 0) {
      lines.push(`  * **Failed Nodes Details (CRITICAL - USE TO DIAGNOSE & PROPOSE REPAIRS)**:`);
      for (const nr of failedReports) {
        lines.push(`    - Failed Node: [${nr.node_type}] "${nr.node_name}" (uuid: ${nr.node_uuid}, duration: ${nr.duration_ms}ms):`);
        if (nr.error) {
          lines.push(`      * Error Kind: ${nr.error.error_kind}`);
          if (nr.error.error_code) {
            lines.push(`      * Error Code: ${nr.error.error_code}`);
          }
          lines.push(`      * Error Message: "${nr.error.message}"`);
          if (nr.error.stack_trace) {
            const shortStack = nr.error.stack_trace.split('\n').slice(0, 3).join(' -> ');
            lines.push(`      * Stack Trace: ${shortStack}`);
          }
        } else {
          lines.push(`      * Error: Node failed without specific error message.`);
        }
        if (nr.resolved_config) {
          lines.push(`      * Resolved Config: ${JSON.stringify(nr.resolved_config)}`);
        }
        if (nr.output_data) {
          const outStr = JSON.stringify(nr.output_data);
          lines.push(`      * Output / Response: ${outStr.length > 250 ? outStr.substring(0, 247) + '...' : outStr}`);
        }
      }
    }
  }

  if (executionState.error) {
    lines.push(`- **Execution Engine Error**: ${executionState.error}`);
  }

  // 控制台最近错误
  const errorLogs = consoleState.logs.filter(l => l.level === 'ERROR').slice(-3);
  if (errorLogs.length > 0) {
    lines.push(`- **Recent Console Errors**:`);
    for (const log of errorLogs) {
      lines.push(`  * [${new Date(log.timestamp).toLocaleTimeString()}] ${log.message}`);
    }
  }

  // 6. 系统外观与语言
  lines.push(`- **System Settings**: Theme = ${settingsState.theme}, Locale = ${settingsState.locale ?? 'en-US'}`);

  return lines.join('\n');
}
