import { describe, it, expect, beforeEach } from 'vitest';
import {
  buildActiveStateSummary,
  formatNodeConfigSummary,
} from '@/services/ai/contextBuilder';
import { useFlowStore } from '@/stores/flow';
import { useEnvironmentStore } from '@/stores/environment';
import { useExecutionStore } from '@/stores/execution';
import type { Flow, FlowExecutionReport, HttpConfig, ScriptNodeConfig } from '@/types';

describe('contextBuilder', () => {
  beforeEach(() => {
    useFlowStore.getState().reset();
    useEnvironmentStore.getState().reset();
  });

  describe('buildActiveStateSummary', () => {
    it('当没有打开流程时输出对应状态', () => {
      const summary = buildActiveStateSummary();
      expect(summary).toContain('No flow currently opened');
    });

    it('当打开流程时输出节点和连线摘要', () => {
      const mockFlow: Flow = {
        uuid: 'flow-test-uuid',
        name: 'My Test Flow',
        description: 'Test flow description',
        initial_variables: {},
        nodes: [
          {
            uuid: 'node-1',
            type: 'http:request',
            name: 'Login Step',
            position: { x: 100, y: 100 },
            data: { type: 'http:request', url: 'https://api.com/login', method: 'post' } as HttpConfig,
          },
          {
            uuid: 'node-2',
            type: 'script',
            name: 'Parse Token',
            position: { x: 300, y: 100 },
            data: { type: 'script', script: 'console.log(1);' } as ScriptNodeConfig,
          },
        ],
        connections: [
          {
            id: 'c1',
            source_node_uuid: 'node-1',
            source_port_id: 'default',
            target_node_uuid: 'node-2',
            target_port_id: 'default',
          },
        ],
      };

      useFlowStore.getState().setFlow(mockFlow);
      useEnvironmentStore.setState({ activeEnvironmentName: 'dev' });
      const summary = buildActiveStateSummary();
      expect(summary).toContain('flow-test-uuid');
      expect(summary).toContain('My Test Flow');
      expect(summary).toContain('Login Step');
      expect(summary).toContain('Parse Token');
      expect(summary).toContain('Active Environment: "dev"');
      // 验证包含节点配置摘要，且不再包含冗余的全量 Config JSON
      expect(summary).toContain('Config Summary:');
      expect(summary).not.toContain('Config JSON:');
      expect(summary).toContain('https://api.com/login');
    });
    it('在多节点场景下验证上下文瘦身：无全量 Config JSON 泄露且摘要紧凑', () => {
      const mockNodes = Array.from({ length: 5 }, (_, i) => ({
        uuid: `node-${i}`,
        type: 'http:request' as const,
        name: `HTTP_Request_${i}`,
        position: { x: i * 200, y: 100 },
        data: {
          type: 'http:request',
          method: 'POST',
          url: `https://api.example.com/v1/resource/${i}`,
          headers: { 'Content-Type': 'application/json', Authorization: 'Bearer token_xyz_1234567890' },
          body_type: 'body',
          body: JSON.stringify({ index: i, query: 'find_all_records', payload: { a: 1, b: 2, c: 3 } }),
          output_mappings: [{ source: '$.body.id', target: `RES_${i}` }],
        } as unknown as HttpConfig,
      }));

      useFlowStore.getState().setFlow({
        uuid: 'test-flow-5',
        name: 'Test 5-Node Flow',
        nodes: mockNodes,
        connections: [],
        initial_variables: {},
      });

      const summary = buildActiveStateSummary();
      expect(summary).not.toContain('Config JSON:');
      expect(summary).toContain('HTTP_Request_0');
      expect(summary).toContain('HTTP_Request_4');
      expect(summary).not.toContain('token_xyz_1234567890');
    });

    it('当流程执行失败时，在上下文中输出详细的失败节点错误与根因线索', () => {
      const mockFlow: Flow = {
        uuid: 'flow-err-uuid',
        name: 'Failing Flow',
        initial_variables: {},
        nodes: [
          {
            uuid: 'node-err-1',
            type: 'http:request',
            name: 'Broken HTTP Request',
            position: { x: 100, y: 100 },
            data: { type: 'http:request', url: 'http://127.0.0.1:8080/api', method: 'get' } as HttpConfig,
          },
        ],
        connections: [],
      };
      useFlowStore.getState().setFlow(mockFlow);

      const mockReport: FlowExecutionReport = {
        uuid: 'report-uuid-1',
        flow_uuid: 'flow-err-uuid',
        flow_name: 'Failing Flow',
        start_time: 1000,
        end_time: 1150,
        duration_ms: 150,
        total_nodes: 1,
        executed_count: 1,
        status: 'failed',
        flow_error: {
          error_kind: 'execution',
          error_code: 'E_CONN_REFUSED',
          message: 'Flow execution stopped due to node failure',
        },
        statistics: { success_count: 0, failed_count: 1 },
        node_reports: [
          {
            node_uuid: 'node-err-1',
            node_name: 'Broken HTTP Request',
            node_type: 'http:request',
            start_time: 1000,
            end_time: 1150,
            duration_ms: 150,
            status: 'failed',
            error: {
              error_kind: 'connection',
              error_code: 'E_CONN_REFUSED',
              message: 'Connection refused (os error 111)',
              stack_trace: 'at connect (/src/net.rs:42)\nat execute (/src/http.rs:88)',
            },
            resolved_config: { url: 'http://127.0.0.1:8080/api', method: 'GET' },
            output_data: { error: 'connect refused' },
          },
        ],
      };
      useExecutionStore.getState().setReport(mockReport);

      const summary = buildActiveStateSummary();
      expect(summary).toContain('Last Execution Report');
      expect(summary).toContain('Failed Nodes Details (CRITICAL - USE TO DIAGNOSE & PROPOSE REPAIRS)');
      expect(summary).toContain('Broken HTTP Request');
      expect(summary).toContain('Error Kind: connection');
      expect(summary).toContain('Error Code: E_CONN_REFUSED');
      expect(summary).toContain('Connection refused (os error 111)');
      expect(summary).toContain('Resolved Config:');
      expect(summary).toContain('Flow-Level Error: [execution]');
    });
  });

  describe('formatNodeConfigSummary', () => {
    it('格式化 http 节点摘要', () => {
      const res = formatNodeConfigSummary('http:request', {
        method: 'post',
        url: 'https://example.com/api',
        body_type: 'body',
        timeout_ms: 5000,
      });
      expect(res).toBe('POST | https://example.com/api | body_type: body | timeout: 5000ms');
    });

    it('格式化 assertion 节点摘要', () => {
      const res = formatNodeConfigSummary('assertion', {
        mode: 'all',
        assertions: [
          { target: 'status_code', operator: 'equal', expected: 200 },
        ],
      });
      expect(res).toContain('mode: all');
      expect(res).toContain('status_code equal 200');
    });

    it('格式化 conditional 节点摘要', () => {
      const res = formatNodeConfigSummary('conditional', {
        condition_type: 'advanced',
        advanced_expression: '{{status}} == 200',
      });
      expect(res).toBe('advanced: {{status}} == 200');
    });

    it('空配置兜底', () => {
      expect(formatNodeConfigSummary('http:request', undefined)).toBe('empty config');
    });
    it('格式化 flow:sub 节点摘要', () => {
      const res = formatNodeConfigSummary('flow:sub', {
        target_flow_path: './subflows/login.json',
        inherit_all_variables: true,
        export_all_variables: true,
      });
      expect(res).toContain('target: ./subflows/login.json');
      expect(res).toContain('inherit_vars: true');
      expect(res).toContain('export_vars: true');
    });
    it('格式化 variable:extractor 节点摘要，包含 source_node 与 mappings', () => {
      const res = formatNodeConfigSummary('variable:extractor', {
        source_node_id: 'login-step',
        output_mappings: [
          { source: '$.body.token', target: 'TOKEN' },
        ],
      });
      expect(res).toContain('source_node: login-step');
      expect(res).toContain('$.body.token -> TOKEN');
    });
  });

});
