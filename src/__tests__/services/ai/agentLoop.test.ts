import { describe, it, expect } from 'vitest';
import {
  startAgentLoop,
  type AgentLoopDeps,
  type AgentLoopHandle,
  type PendingResolution,
} from '@/services/ai/agentLoop';
import type {
  AIAgentStatus,
  AIMessage,
  AIPendingAction,
  AIProviderConfig,
  AIToolCall,
  AIToolDefinition,
} from '@/types/ai';
import type {
  ChatCompletionResult,
  ChatStreamCallbacks,
} from '@/services/ai/openaiClient';
import basicRaw from './fixtures/agent-replay/basic-tool-loop.json';
import interruptedRaw from './fixtures/agent-replay/interrupted-tool-call.json';

interface ReplayTurn {
  content?: string;
  thought?: string;
  tool_calls?: AIToolCall[];
}

interface ReplayFixture {
  history: AIMessage[];
  turns: ReplayTurn[];
  toolResults: Record<string, unknown>;
  approvals: PendingResolution[];
  alwaysTrustHighRisk: boolean;
  highRiskTools: string[];
  maxIterations: number;
  expect: {
    modelCallCount: number;
    dispatchedTools: string[];
    resolutionCalls: number;
    finalMessages: Array<{ role: AIMessage['role']; contains: string }>;
    calledMessagesContainSynthCancelled: boolean;
  };
}

interface ModelCallRequest {
  provider: AIProviderConfig;
  messages: AIMessage[];
  tools: AIToolDefinition[];
  callbacks: ChatStreamCallbacks;
  signal: AbortSignal;
}

interface ModelCallRecord extends ModelCallRequest {
  messages: AIMessage[];
}

interface HarnessOptions {
  history?: AIMessage[];
  turns?: ReplayTurn[];
  toolResults?: Record<string, unknown>;
  approvals?: PendingResolution[];
  alwaysTrustHighRisk?: boolean;
  highRiskTools?: string[];
  maxIterations?: number;
  callModelImpl?: (
    req: ModelCallRequest,
    index: number,
  ) => Promise<ChatCompletionResult> | null;
  dispatchToolCallImpl?: (
    name: string,
    args: Record<string, unknown>,
    index: number,
  ) => Promise<unknown> | null;
}

function cloneToolCall(tc: AIToolCall): AIToolCall {
  return { ...tc, function: { ...tc.function } };
}

function cloneMessage(m: AIMessage): AIMessage {
  return {
    ...m,
    ...(m.images ? { images: [...m.images] } : {}),
    ...(m.tool_calls ? { tool_calls: m.tool_calls.map(cloneToolCall) } : {}),
  };
}

const defaultToolDefinition: AIToolDefinition = {
  type: 'function',
  function: {
    name: 'list_flows',
    description: 'List flows',
    parameters: { type: 'object', properties: {} },
  },
};

function createHarness(opts: HarnessOptions = {}) {
  let messages: AIMessage[] = (opts.history ?? []).map(cloneMessage);
  const modelCalls: ModelCallRecord[] = [];
  const dispatchedTools: string[] = [];
  const addedActions: AIPendingAction[] = [];
  const resolutions: PendingResolution[] = [];
  const statuses: AIAgentStatus[] = [];
  const turns = opts.turns ?? [];
  const toolResults = opts.toolResults ?? {};
  const approvalQueue = [...(opts.approvals ?? [])];
  let turnIndex = 0;
  let persistCount = 0;

  const deps: AgentLoopDeps = {
    provider: {
      id: 'p1',
      name: 'Test Provider',
      baseUrl: 'https://api.test/v1',
      apiKey: 'test-key',
      model: 'test-model',
    },
    tools: [defaultToolDefinition],
    maxIterations: opts.maxIterations ?? 5,
    callModel: async (req) => {
      modelCalls.push({
        provider: req.provider,
        messages: req.messages.map(cloneMessage),
        tools: req.tools,
        callbacks: req.callbacks,
        signal: req.signal,
      });
      const index = modelCalls.length - 1;
      if (opts.callModelImpl) {
        const custom = opts.callModelImpl(req, index);
        if (custom) return custom;
      }
      const turn = turns[Math.min(turnIndex, Math.max(0, turns.length - 1))];
      turnIndex++;
      if (!turn) return { content: '' };
      return {
        content: turn.content ?? '',
        ...(turn.thought !== undefined ? { thought: turn.thought } : {}),
        ...(turn.tool_calls
          ? { tool_calls: turn.tool_calls.map(cloneToolCall) }
          : {}),
      };
    },
    buildSystemPromptText: () => 'SYSTEM',
    getSteerPrefix: () => '[STEER]',
    getMessages: () => messages,
    updateMessages: (updater) => {
      messages = updater(messages);
    },
    setAgentStatus: (status) => {
      statuses.push(status);
    },
    setActiveStreamingMessageId: () => {},
    setActiveExecutingToolCallId: () => {},
    persistSession: async () => {
      persistCount++;
    },
    isAlwaysTrustHighRisk: () => opts.alwaysTrustHighRisk ?? false,
    isHighRiskTool: (name) => (opts.highRiskTools ?? []).includes(name),
    createPendingAction: (tc, args) => ({
      id: `action-${tc.id}`,
      toolCallId: tc.id,
      toolName: tc.function.name,
      args,
      description: tc.function.name,
      status: 'pending',
      createdAt: 0,
    }),
    addPendingAction: (action) => {
      addedActions.push(action);
    },
    awaitResolution: async () => {
      const resolution = approvalQueue.shift() ?? { approved: false };
      resolutions.push(resolution);
      return resolution;
    },
    dispatchToolCall: async (name, args) => {
      const index = dispatchedTools.length;
      dispatchedTools.push(name);
      if (opts.dispatchToolCallImpl) {
        const custom = opts.dispatchToolCallImpl(name, args, index);
        if (custom) return custom;
      }
      return toolResults[name];
    },
    iterationLimitText: (count) => `limit reached (${count})`,
  };

  return {
    deps,
    getMessages: () => messages,
    modelCalls,
    dispatchedTools,
    addedActions,
    resolutions,
    statuses,
    getPersistCount: () => persistCount,
  };
}

async function replayFixture(
  rawFixture: unknown,
  extra: Partial<HarnessOptions> = {},
): Promise<void> {
  const fixture = rawFixture as ReplayFixture;
  const history = fixture.history.filter(
    (m) =>
      !(
        m.status === 'streaming' &&
        !m.content?.trim() &&
        !m.thought?.trim() &&
        (!m.tool_calls || m.tool_calls.length === 0)
      ),
  );
  const h = createHarness({
    history,
    turns: fixture.turns,
    toolResults: fixture.toolResults,
    approvals: fixture.approvals,
    alwaysTrustHighRisk: fixture.alwaysTrustHighRisk,
    highRiskTools: fixture.highRiskTools,
    maxIterations: fixture.maxIterations,
    ...extra,
  });
  const handle = startAgentLoop(h.deps);
  await handle.promise;

  expect(h.modelCalls).toHaveLength(fixture.expect.modelCallCount);
  expect(h.dispatchedTools).toEqual(fixture.expect.dispatchedTools);
  expect(h.resolutions).toHaveLength(fixture.expect.resolutionCalls);

  const finalMessages = h.getMessages();
  for (const expected of fixture.expect.finalMessages) {
    expect(
      finalMessages.some(
        (m) => m.role === expected.role && m.content.includes(expected.contains),
      ),
    ).toBe(true);
  }
  expect(
    finalMessages.some(
      (m) =>
        m.status === 'streaming' &&
        !m.content?.trim() &&
        !m.thought?.trim() &&
        (!m.tool_calls || m.tool_calls.length === 0),
    ),
  ).toBe(false);

  const calledMessages = h.modelCalls.flatMap((call) => call.messages);
  const synthCancelled = calledMessages.some(
    (m) =>
      m.role === 'tool' &&
      m.content.includes('Tool call was cancelled or interrupted.'),
  );
  expect(synthCancelled).toBe(
    fixture.expect.calledMessagesContainSynthCancelled,
  );
}

describe('agentLoop replay', () => {
  it('回放基础工具调用循环：发起工具调用、回传结果并给出最终回答', async () => {
    await replayFixture(basicRaw);
  });

  it('回放被打断的工具调用历史：向模型发送前自动补全 cancelled 响应且无空占位', async () => {
    await replayFixture(interruptedRaw);
  });
});

describe('agentLoop', () => {
  it('安全工具调用：下一轮收到 system/user/assistant/tool 序列及 JSON 工具结果', async () => {
    const h = createHarness({
      history: [{ id: 'u1', role: 'user', content: 'hi', timestamp: 1 }],
      turns: [
        {
          content: '',
          tool_calls: [
            {
              id: 'call_1',
              type: 'function',
              function: { name: 'list_flows', arguments: 'not-json' },
            },
          ],
        },
        { content: 'done' },
      ],
      toolResults: { list_flows: { success: true, flows: ['f1'] } },
    });

    const handle = startAgentLoop(h.deps);
    await handle.promise;

    expect(h.modelCalls).toHaveLength(2);
    const secondCall = h.modelCalls[1];
    expect(secondCall.messages.map((m) => m.role)).toEqual([
      'system',
      'user',
      'assistant',
      'tool',
    ]);
    const assistant = secondCall.messages[2];
    expect(assistant.tool_calls).toHaveLength(1);
    expect(assistant.tool_calls![0].function.arguments).toBe('{}');
    const toolMsg = secondCall.messages[3];
    expect(toolMsg.tool_call_id).toBe('call_1');
    expect(toolMsg.content).toBe(
      JSON.stringify({ success: true, flows: ['f1'] }),
    );
  });

  it('高风险工具未确认：等待确认后被拒绝，不调用工具并返回 rejected 结果', async () => {
    const h = createHarness({
      turns: [
        {
          tool_calls: [
            {
              id: 'tc_high',
              type: 'function',
              function: {
                name: 'delete_nodes',
                arguments: '{"node_uuids":["n1"]}',
              },
            },
          ],
        },
        { content: 'done' },
      ],
      highRiskTools: ['delete_nodes'],
      approvals: [{ approved: false }],
    });

    const handle = startAgentLoop(h.deps);
    await handle.promise;

    expect(h.resolutions).toHaveLength(1);
    expect(h.dispatchedTools).toEqual([]);
    const toolMsg = h
      .getMessages()
      .find((m) => m.role === 'tool' && m.tool_call_id === 'tc_high');
    expect(toolMsg).toBeDefined();
    expect(JSON.parse(toolMsg!.content)).toEqual({
      success: false,
      cancelled: true,
      message: 'User rejected the operation.',
    });
    expect(h.statuses).toContain('waiting_confirmation');
    expect(
      h.statuses.filter((s) => s === 'executing_tools').length,
    ).toBeGreaterThanOrEqual(2);
  });

  it('完全信任模式：高风险工具跳过确认并记录 approved 操作后直接执行', async () => {
    const h = createHarness({
      turns: [
        {
          tool_calls: [
            {
              id: 'tc_high',
              type: 'function',
              function: { name: 'delete_nodes', arguments: '{}' },
            },
          ],
        },
        { content: 'done' },
      ],
      highRiskTools: ['delete_nodes'],
      alwaysTrustHighRisk: true,
    });

    const handle = startAgentLoop(h.deps);
    await handle.promise;

    expect(h.resolutions).toHaveLength(0);
    expect(h.addedActions).toHaveLength(1);
    expect(h.addedActions[0].status).toBe('approved');
    expect(h.dispatchedTools).toEqual(['delete_nodes']);
  });

  it('完全信任模式下 ask_user 仍挂起等待用户输入', async () => {
    const h = createHarness({
      turns: [
        {
          tool_calls: [
            {
              id: 'tc_ask',
              type: 'function',
              function: {
                name: 'ask_user',
                arguments: '{"question":"port?"}',
              },
            },
          ],
        },
        { content: 'done' },
      ],
      alwaysTrustHighRisk: true,
      highRiskTools: [],
      approvals: [{ approved: true, userResponse: '8080' }],
    });

    const handle = startAgentLoop(h.deps);
    await handle.promise;

    expect(h.resolutions).toHaveLength(1);
    expect(h.dispatchedTools).toEqual([]);
    expect(h.addedActions).toHaveLength(1);
    expect(h.addedActions[0].isUserInput).toBe(true);
    const toolMsg = h
      .getMessages()
      .find((m) => m.role === 'tool' && m.tool_call_id === 'tc_ask');
    expect(toolMsg).toBeDefined();
    expect(JSON.parse(toolMsg!.content)).toEqual({
      success: true,
      answer: '8080',
    });
  });

  it('插话中止当前轮：丢弃中断结果并在下一轮继续', async () => {
    let handleRef: AgentLoopHandle | null = null;
    const h = createHarness({
      history: [{ id: 'u1', role: 'user', content: 'hi', timestamp: 1 }],
      turns: [],
      callModelImpl: (_req, index) => {
        if (index === 0) {
          return new Promise<ChatCompletionResult>((_resolve, reject) => {
            queueMicrotask(() => {
              handleRef?.abortIteration();
              reject(new DOMException('Aborted', 'AbortError'));
            });
          });
        }
        return Promise.resolve({ content: 'ok' });
      },
    });

    const handle = startAgentLoop(h.deps);
    handleRef = handle;
    await handle.promise;

    expect(h.modelCalls).toHaveLength(2);
    const messages = h.getMessages();
    expect(messages.some((m) => m.status === 'error')).toBe(false);
    expect(
      messages.some((m) => m.role === 'assistant' && m.content === 'ok'),
    ).toBe(true);
    expect(messages.some((m) => m.status === 'streaming')).toBe(false);
  });

  it('会话 stop：为剩余 tool_calls 补全 cancelled 消息且不再调用模型', async () => {
    let handleRef: AgentLoopHandle | null = null;
    const h = createHarness({
      turns: [
        {
          tool_calls: [
            {
              id: 'tc_1',
              type: 'function',
              function: { name: 'list_flows', arguments: '{}' },
            },
            {
              id: 'tc_2',
              type: 'function',
              function: { name: 'list_flows', arguments: '{}' },
            },
          ],
        },
      ],
      toolResults: { list_flows: { success: true } },
      dispatchToolCallImpl: (name) => {
        if (name === 'list_flows') {
          handleRef?.stop();
          return Promise.resolve({ success: true });
        }
        return null;
      },
    });

    const handle = startAgentLoop(h.deps);
    handleRef = handle;
    await handle.promise;

    expect(h.modelCalls).toHaveLength(1);
    const messages = h.getMessages();
    const cancelled = messages.find(
      (m) => m.role === 'tool' && m.tool_call_id === 'tc_2',
    );
    expect(cancelled).toBeDefined();
    expect(JSON.parse(cancelled!.content)).toEqual({
      success: false,
      cancelled: true,
      message: 'Execution aborted by user.',
    });
    expect(
      messages.find((m) => m.role === 'tool' && m.tool_call_id === 'tc_1'),
    ).toBeDefined();
  });

  it('轮次上限：追加 iteration limit 提示并停止', async () => {
    const h = createHarness({
      maxIterations: 2,
      turns: [
        {
          tool_calls: [
            {
              id: 'call_1',
              type: 'function',
              function: { name: 'list_flows', arguments: '{}' },
            },
          ],
        },
        {
          tool_calls: [
            {
              id: 'call_2',
              type: 'function',
              function: { name: 'list_flows', arguments: '{}' },
            },
          ],
        },
      ],
      toolResults: { list_flows: { success: true } },
    });

    const handle = startAgentLoop(h.deps);
    await handle.promise;

    expect(h.modelCalls).toHaveLength(2);
    const last = h.getMessages()[h.getMessages().length - 1];
    expect(last.role).toBe('assistant');
    expect(last.content).toBe('limit reached (2)');
    expect(last.status).toBe('done');
  });

  it('模型调用异常：向上抛出且不追加错误消息', async () => {
    const h = createHarness({
      turns: [],
      callModelImpl: () => Promise.reject(new Error('boom')),
    });

    const handle = startAgentLoop(h.deps);
    await expect(handle.promise).rejects.toThrow('boom');
    expect(h.getMessages().some((m) => m.status === 'error')).toBe(false);
  });
});
