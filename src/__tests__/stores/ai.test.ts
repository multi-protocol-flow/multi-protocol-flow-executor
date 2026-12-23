import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { useAIStore } from '@/stores/ai';
import { useSettingsStore } from '@/stores/settings';
import { useFlowStore } from '@/stores/flow';
import { aiSessionStorage } from '@/services/storage/aiSessionStorage';
import * as hostAgentModule from '@/services/ai/hostAgent';
import type { AgentStartParams, AiAgentEvent } from '@/types/ai';

let startCalls: Array<{ params: AgentStartParams; onEvent: (ev: AiAgentEvent) => void }> = [];

function mockStartAgent(
  impl?: (params: AgentStartParams, onEvent: (ev: AiAgentEvent) => void) => Promise<void> | void,
) {
  startCalls = [];
  return vi.spyOn(hostAgentModule, 'startAgent').mockImplementation(async (params, onEvent) => {
    startCalls.push({ params, onEvent });
    if (impl) await impl(params, onEvent);
  });
}

describe('aiStore', () => {
  beforeEach(async () => {
    await aiSessionStorage.clearAllSessions();
    useAIStore.getState().reset();
    useSettingsStore.setState({
      aiProviders: [
        {
          id: 'test-prov-1',
          name: 'Test DeepSeek',
          baseUrl: 'https://api.deepseek.com/v1',
          apiKey: 'sk-test',
          model: 'deepseek-chat',
        },
      ],
      activeAiProviderId: 'test-prov-1',
      aiEnabled: true,
    });
    useFlowStore.getState().reset();
    startCalls = [];
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('初始状态正确', () => {
    const state = useAIStore.getState();
    expect(state.messages).toEqual([]);
    expect(state.agentStatus).toBe('idle');
    expect(state.isCopilotOpen).toBe(false);
    expect(state.isSpotlightOpen).toBe(false);
  });

  it('切换侧边栏与 Spotlight 窗口状态', () => {
    const store = useAIStore.getState();
    store.toggleCopilot();
    expect(useAIStore.getState().isCopilotOpen).toBe(true);

    store.toggleSpotlight();
    expect(useAIStore.getState().isSpotlightOpen).toBe(true);
  });

  it('没有配置 Provider 时发送消息记录错误', async () => {
    useSettingsStore.setState({ aiProviders: [], activeAiProviderId: null });

    await useAIStore.getState().sendMessage('Hello AI');

    const messages = useAIStore.getState().messages;
    expect(messages).toHaveLength(2);
    expect(messages[0].role).toBe('user');
    expect(messages[1].role).toBe('assistant');
    expect(messages[1].status).toBe('error');
    expect(messages[1].content).toContain('No active AI Provider configured');
  });

  it('resolvePendingAction 正确更新待确认操作状态', async () => {
    useAIStore.setState({
      pendingActions: [
        {
          id: 'action-1',
          toolCallId: 'tc-1',
          toolName: 'clear_canvas',
          args: {},
          description: '清空画布',
          status: 'pending',
          createdAt: Date.now(),
        },
      ],
    });

    await useAIStore.getState().resolvePendingAction('action-1', true);
    expect(useAIStore.getState().pendingActions[0].status).toBe('approved');

    await useAIStore.getState().resolvePendingAction('action-1', false);
    expect(useAIStore.getState().pendingActions[0].status).toBe('rejected');
  });

  it('创建、重命名、切换与删除会话', async () => {
    const store = useAIStore.getState();
    const s1Id = await store.createNewSession('会话 1');
    expect(useAIStore.getState().currentSessionId).toBe(s1Id);

    const s2Id = await store.createNewSession('会话 2');
    expect(useAIStore.getState().currentSessionId).toBe(s2Id);
    expect(useAIStore.getState().sessions).toHaveLength(2);

    await store.renameSession(s1Id, '重命名会话 1');
    const s1Meta = useAIStore.getState().sessions.find((s) => s.id === s1Id);
    expect(s1Meta?.title).toBe('重命名会话 1');

    await store.switchSession(s1Id);
    expect(useAIStore.getState().currentSessionId).toBe(s1Id);

    await store.deleteSession(s1Id);
    expect(useAIStore.getState().sessions).toHaveLength(1);
    expect(useAIStore.getState().currentSessionId).toBe(s2Id);
  });

  it('切换会话时自动持久化当前会话并在目标会话缺失时安全兜底', async () => {
    const store = useAIStore.getState();
    const s1Id = await store.createNewSession('会话 A');
    useAIStore.setState({
      messages: [
        { id: 'm1', role: 'user', content: 'Session A message', timestamp: Date.now() },
      ],
    });

    const s2Id = await store.createNewSession('会话 B');
    expect(useAIStore.getState().currentSessionId).toBe(s2Id);
    expect(useAIStore.getState().messages).toEqual([]);

    // 切换回会话 A：自动持久化会话 B 并恢复会话 A 的消息
    await store.switchSession(s1Id);
    expect(useAIStore.getState().currentSessionId).toBe(s1Id);
    expect(useAIStore.getState().messages).toHaveLength(1);
    expect(useAIStore.getState().messages[0].content).toBe('Session A message');

    // 模拟目标会话在存储中被删除，switchSession 依然能正确切换到该 ID 并安全兜底为空消息
    await aiSessionStorage.deleteSession('non-existent-session-id');
    await store.switchSession('non-existent-session-id');
    expect(useAIStore.getState().currentSessionId).toBe('non-existent-session-id');
    expect(useAIStore.getState().messages).toEqual([]);
  });

  it('修改侧边栏宽度', () => {
    const store = useAIStore.getState();
    store.setPanelWidth(450);
    expect(useAIStore.getState().panelWidth).toBe(450);

    // 验证边界值夹取 (300 ~ 700)
    store.setPanelWidth(100);
    expect(useAIStore.getState().panelWidth).toBe(300);

    store.setPanelWidth(1000);
    expect(useAIStore.getState().panelWidth).toBe(700);
  });

  it('浮动窗口状态切换与位置更新', () => {
    const store = useAIStore.getState();
    expect(store.isFloating).toBe(false);

    store.setFloating(true);
    expect(useAIStore.getState().isFloating).toBe(true);

    store.toggleFloating();
    expect(useAIStore.getState().isFloating).toBe(false);

    store.setFloatingPosition({ x: 200, y: 150, width: 500, height: 600 });
    const pos = useAIStore.getState().floatingPosition;
    expect(pos.x).toBe(200);
    expect(pos.y).toBe(150);
    expect(pos.width).toBe(500);
    expect(pos.height).toBe(600);

    // 验证最小宽度和高度限制 (>= 340, >= 300)
    store.setFloatingPosition({ width: 100, height: 100 });
    const clampedPos = useAIStore.getState().floatingPosition;
    expect(clampedPos.width).toBe(340);
    expect(clampedPos.height).toBe(300);
  });

  it('完全信任模式 (alwaysTrustHighRisk) 状态切换与自动批准挂起操作', async () => {
    const store = useAIStore.getState();
    expect(store.alwaysTrustHighRisk).toBe(false);

    useAIStore.setState({
      pendingActions: [
        {
          id: 'action-1',
          toolCallId: 'tc-1',
          toolName: 'clear_canvas',
          args: {},
          description: '清空画布',
          status: 'pending',
          createdAt: Date.now(),
        },
        {
          id: 'action-2',
          toolCallId: 'tc-2',
          toolName: 'delete_nodes',
          args: { node_uuids: ['n1'] },
          description: '删除节点',
          status: 'pending',
          createdAt: Date.now(),
        },
      ],
    });

    store.setAlwaysTrustHighRisk(true);
    expect(useAIStore.getState().alwaysTrustHighRisk).toBe(true);
    expect(useAIStore.getState().pendingActions.every((a) => a.status === 'approved')).toBe(true);

    store.toggleAlwaysTrustHighRisk();
    expect(useAIStore.getState().alwaysTrustHighRisk).toBe(false);
  });

  it('resolvePendingAction 传入 trustAll=true 时同时批准当前操作并开启完全信任模式', async () => {
    useAIStore.setState({
      alwaysTrustHighRisk: false,
      pendingActions: [
        {
          id: 'action-1',
          toolCallId: 'tc-1',
          toolName: 'clear_canvas',
          args: {},
          description: '清空画布',
          status: 'pending',
          createdAt: Date.now(),
        },
        {
          id: 'action-2',
          toolCallId: 'tc-2',
          toolName: 'delete_nodes',
          args: { node_uuids: ['n1'] },
          description: '删除节点',
          status: 'pending',
          createdAt: Date.now(),
        },
      ],
    });

    await useAIStore.getState().resolvePendingAction('action-1', true, true);
    expect(useAIStore.getState().alwaysTrustHighRisk).toBe(true);
    expect(useAIStore.getState().pendingActions[0].status).toBe('approved');
    expect(useAIStore.getState().pendingActions[1].status).toBe('approved');
  });

  it('resolvePendingAction 正确记录用户回复内容 userResponse', async () => {
    useAIStore.setState({
      pendingActions: [
        {
          id: 'action-ask-1',
          toolCallId: 'tc-ask-1',
          toolName: 'ask_user',
          args: { question: '请输入密码' },
          description: '请输入密码',
          status: 'pending',
          createdAt: Date.now(),
          isUserInput: true,
        },
      ],
    });

    await useAIStore.getState().resolvePendingAction('action-ask-1', true, false, 'my-pass-123');
    const act = useAIStore.getState().pendingActions[0];
    expect(act.status).toBe('approved');
    expect(act.userResponse).toBe('my-pass-123');
  });

  it('开启完全信任模式时跳过普通高风险操作，但保留 ask_user 等人机交互输入', async () => {
    useAIStore.setState({
      alwaysTrustHighRisk: false,
      pendingActions: [
        {
          id: 'act-normal',
          toolCallId: 'tc-1',
          toolName: 'delete_nodes',
          args: {},
          description: '删除节点',
          status: 'pending',
          createdAt: Date.now(),
        },
        {
          id: 'act-ask',
          toolCallId: 'tc-2',
          toolName: 'ask_user',
          args: { question: '需要输入密码' },
          description: '需要输入密码',
          status: 'pending',
          createdAt: Date.now(),
          isUserInput: true,
        },
      ],
    });

    useAIStore.getState().setAlwaysTrustHighRisk(true);
    const actions = useAIStore.getState().pendingActions;
    expect(actions.find((a) => a.id === 'act-normal')?.status).toBe('approved');
    expect(actions.find((a) => a.id === 'act-ask')?.status).toBe('pending');
  });


  it('中途纠偏 steerGeneration 正常插入纠偏消息并重置待确认高风险状态', async () => {
    useAIStore.setState({
      agentStatus: 'thinking',
      pendingActions: [
        {
          id: 'act-1',
          toolCallId: 'call-1',
          toolName: 'clear_canvas',
          args: {},
          description: '清空画布',
          status: 'pending',
          createdAt: Date.now(),
        },
      ],
    });

    await useAIStore.getState().steerGeneration('请不要清空，改用重命名');

    const state = useAIStore.getState();
    const lastMsg = state.messages[state.messages.length - 1];
    expect(lastMsg.role).toBe('user');
    expect(lastMsg.content).toBe('请不要清空，改用重命名');
    expect(lastMsg.isCorrection).toBe(true);
    expect(state.pendingActions[0].status).toBe('rejected');
  });

  it('正在生成中调用 sendMessage 自动委托给 steerGeneration', async () => {
    useAIStore.setState({
      agentStatus: 'executing_tools',
      currentSessionId: 'sess-1',
      sessions: [
        {
          id: 'sess-1',
          title: '会话 1',
          createdAt: Date.now(),
          updatedAt: Date.now(),
          messageCount: 0,
        },
      ],
    });

    await useAIStore.getState().sendMessage('中途追加要求：超时设为 5000ms');

    const messages = useAIStore.getState().messages;
    const steerMsg = messages.find((m) => m.content.includes('超时设为 5000ms'));
    expect(steerMsg).toBeDefined();
    expect(steerMsg?.role).toBe('user');
    expect(steerMsg?.isCorrection).toBe(true);
  });

  it('当 ask_user 挂起等待时在主输入框调用 sendMessage 直接作为用户答案解析', async () => {
    const resolveSpy = vi.spyOn(useAIStore.getState(), 'resolvePendingAction').mockResolvedValue();

    useAIStore.setState({
      agentStatus: 'waiting_confirmation',
      pendingActions: [
        {
          id: 'action-ask-1',
          toolCallId: 'tc-ask-1',
          toolName: 'ask_user',
          args: { question: '请输入端口号' },
          description: '请输入端口号',
          status: 'pending',
          createdAt: Date.now(),
          isUserInput: true,
        },
      ],
    });

    await useAIStore.getState().sendMessage('8080');

    expect(resolveSpy).toHaveBeenCalledWith('action-ask-1', true, false, '8080');
    resolveSpy.mockRestore();
  });

  it('stopGeneration 时自动为未响应的 assistant.tool_calls 补齐 cancelled 响应', () => {
    useAIStore.setState({
      agentStatus: 'waiting_confirmation',
      messages: [
        { id: 'u1', role: 'user', content: '测试', timestamp: 1 },
        {
          id: 'a1',
          role: 'assistant',
          content: '',
          tool_calls: [
            {
              id: 'tc-dangling',
              type: 'function',
              function: { name: 'ask_user', arguments: '{"question":"?"}' },
            },
          ],
          timestamp: 2,
        },
      ],
      pendingActions: [
        {
          id: 'act-1',
          toolCallId: 'tc-dangling',
          toolName: 'ask_user',
          args: { question: '?' },
          description: '?',
          status: 'pending',
          createdAt: 2,
          isUserInput: true,
        },
      ],
    });

    useAIStore.getState().stopGeneration();

    const state = useAIStore.getState();
    expect(state.agentStatus).toBe('idle');
    expect(state.pendingActions[0].status).toBe('rejected');
    // 验证 messages 中已补齐对应的 tool 响应
    const toolMsg = state.messages.find((m) => m.role === 'tool' && m.tool_call_id === 'tc-dangling');
    expect(toolMsg).toBeDefined();
    expect(JSON.parse(toolMsg!.content)).toEqual(expect.objectContaining({ cancelled: true }));
  });
  it('retryLastMessage 移除错误消息并重新触发最后一条用户消息发送', async () => {
    const sendSpy = vi.spyOn(useAIStore.getState(), 'sendMessage').mockResolvedValue();

    useAIStore.setState({
      messages: [
        { id: '1', role: 'user', content: '创建工作流', timestamp: 1 },
        { id: '2', role: 'assistant', content: '网络错误', status: 'error', timestamp: 2 },
      ],
      error: '网络错误',
      agentStatus: 'idle',
    });

    await useAIStore.getState().retryLastMessage();

    // 验证旧错误与原用户消息已被清出，并以原内容调用 sendMessage
    expect(useAIStore.getState().error).toBeNull();
    expect(sendSpy).toHaveBeenCalledWith('创建工作流', undefined);

    sendSpy.mockRestore();
  });

  it('setSessionWorkspace 正确设置活跃工作区并持久化至当前会话', async () => {
    await useAIStore.getState().initSessions();
    const ws = {
      path: '/projects/demo-service',
      name: 'demo-service',
      techStack: 'Node.js (Express)',
      apiSpecPath: 'openapi.yaml',
    };

    useAIStore.getState().setSessionWorkspace(ws);
    expect(useAIStore.getState().activeWorkspace).toEqual(ws);

    // 验证切换会话或新建会话的行为
    const currentId = useAIStore.getState().currentSessionId;
    expect(currentId).toBeDefined();

    // 创建一个新会话，新会话默认无工作区
    const newSessionId = await useAIStore.getState().createNewSession('新会话');
    expect(useAIStore.getState().currentSessionId).toBe(newSessionId);
    expect(useAIStore.getState().activeWorkspace).toBeNull();

    // 切回原会话，工作区自动恢复
    await useAIStore.getState().switchSession(currentId!);
    expect(useAIStore.getState().activeWorkspace).toEqual(ws);
  });

  it('流式生成时高频推送大量 thinking chunk 能被平滑缓冲并最终完整落库', async () => {
    mockStartAgent((_params, onEvent) => {
      onEvent({ type: 'assistantStarted', messageId: 'a1' });
      for (let i = 0; i < 20; i++) {
        onEvent({ type: 'thoughtDelta', messageId: 'a1', delta: `thinking chunk ${i}; ` });
      }
      onEvent({ type: 'contentDelta', messageId: 'a1', delta: 'Final content answer.' });
      onEvent({
        type: 'assistantCompleted',
        message: {
          id: 'a1',
          role: 'assistant',
          content: 'Final content answer.',
          thought: Array.from({ length: 20 }, (_, i) => `thinking chunk ${i}; `).join(''),
          status: 'done',
          timestamp: Date.now(),
        },
      });
    });

    await useAIStore.getState().sendMessage('请深度推理');

    const messages = useAIStore.getState().messages;
    expect(messages.length).toBeGreaterThanOrEqual(2);
    const assistantMsg = messages.find((m) => m.role === 'assistant');
    expect(assistantMsg).toBeDefined();
    expect(assistantMsg?.content).toBe('Final content answer.');
    expect(assistantMsg?.thought).toContain('thinking chunk 0;');
    expect(assistantMsg?.thought).toContain('thinking chunk 19;');
    expect(assistantMsg?.status).toBe('done');
  });

  it('handleAgentEvent: executionRequest 分发工具并以最新 uiContext 回传结果', async () => {
    const sendSpy = vi.spyOn(hostAgentModule, 'sendToolResult').mockResolvedValue();
    mockStartAgent();
    await useAIStore.getState().sendMessage('检查节点 schema');

    expect(startCalls).toHaveLength(1);
    const { params, onEvent } = startCalls[0];

    onEvent({ type: 'assistantStarted', messageId: 'a1' });
    onEvent({ type: 'contentDelta', messageId: 'a1', delta: 'Hi ' });
    onEvent({
      type: 'assistantCompleted',
      message: { id: 'a1', role: 'assistant', content: 'Hi ', status: 'done', timestamp: Date.now() },
    });
    expect(useAIStore.getState().messages.find((m) => m.id === 'a1')?.content).toBe('Hi ');

    useFlowStore.getState().setFlow({
      uuid: 'flow-before',
      name: 'BeforeFlow',
      nodes: [],
      connections: [],
    });
    useFlowStore.getState().setFlow({
      uuid: 'flow-after',
      name: 'AfterFlow',
      nodes: [],
      connections: [],
    });
    onEvent({
      type: 'executionRequest',
      toolCallId: 'tc1',
      name: 'get_node_type_schema',
      arguments: { node_type: 'http:request' },
    });
    await vi.waitFor(() => expect(sendSpy).toHaveBeenCalledTimes(1));

    const call = sendSpy.mock.calls[0];
    expect(call[0]).toBe(params.runId);
    expect(call[1]).toBe('tc1');
    expect((call[2] as { success: boolean }).success).toBe(true);
    expect(call[3]).toContain('AfterFlow');
  });

  it('handleAgentEvent: approvalRequest 生成本地化描述并委托 resolveAction', async () => {
    const resolveSpy = vi.spyOn(hostAgentModule, 'resolveAction').mockResolvedValue();
    mockStartAgent();
    await useAIStore.getState().sendMessage('清空画布');

    const { params, onEvent } = startCalls[0];
    onEvent({
      type: 'approvalRequest',
      id: 'act1',
      toolCallId: 'tc1',
      toolName: 'clear_canvas',
      args: {},
      createdAt: Date.now(),
      isUserInput: false,
    });
    const action = useAIStore.getState().pendingActions.find((a) => a.id === 'act1');
    expect(action?.description).toContain('清空当前流程画布');
    expect(action?.status).toBe('pending');
    expect(useAIStore.getState().agentStatus).not.toBe('waiting_confirmation');

    await useAIStore.getState().resolvePendingAction('act1', true, false);
    expect(resolveSpy).toHaveBeenCalledWith(params.runId, 'act1', true, false, undefined);
    expect(useAIStore.getState().pendingActions.find((a) => a.id === 'act1')?.status).toBe('approved');
  });

  it('handleAgentEvent: steer 委托 host 并追加纠偏消息', async () => {
    const steerSpy = vi.spyOn(hostAgentModule, 'steerAgent').mockResolvedValue();
    mockStartAgent();
    await useAIStore.getState().sendMessage('start');

    const { params, onEvent } = startCalls[0];
    const beforeMessages = useAIStore.getState().messages;
    await useAIStore.getState().steerGeneration('change plan');
    expect(steerSpy).toHaveBeenCalledWith(params.runId, 'change plan', undefined, expect.any(String));
    expect(useAIStore.getState().messages).toEqual(beforeMessages);

    onEvent({
      type: 'messageAppended',
      message: {
        id: 'steer1',
        role: 'user',
        content: 'change plan',
        isCorrection: true,
        timestamp: Date.now(),
      },
    });
    const msgs = useAIStore.getState().messages;
    expect(msgs[msgs.length - 1].content).toBe('change plan');
    expect(msgs[msgs.length - 1].isCorrection).toBe(true);
    expect(msgs.filter((m) => m.content === 'change plan')).toHaveLength(1);
  });

  it('steerGeneration: host 拒绝时本地兜底追加纠偏消息并收敛状态', async () => {
    vi.spyOn(hostAgentModule, 'steerAgent').mockRejectedValue(new Error('unknown AI run'));
    mockStartAgent();
    await useAIStore.getState().sendMessage('start');

    await useAIStore.getState().steerGeneration('change plan');

    const state = useAIStore.getState();
    expect(state.agentStatus).toBe('idle');
    const last = state.messages[state.messages.length - 1];
    expect(last.content).toBe('change plan');
    expect(last.isCorrection).toBe(true);
  });

  it('startAgent 拒绝时清理活动 run 并追加错误消息', async () => {
    mockStartAgent(() => Promise.reject(new Error('network down')));
    await useAIStore.getState().sendMessage('boom start');
    const state = useAIStore.getState();
    expect(state.error).toBe('network down');
    expect(state.agentStatus).toBe('error');
    const last = state.messages[state.messages.length - 1];
    expect(last.status).toBe('error');
    expect(last.content).toBe('network down');
  });

  it('会话切换/清空时停止活动 run 并忽略迟到事件', async () => {
    const stopSpy = vi.spyOn(hostAgentModule, 'stopAgent').mockResolvedValue();
    mockStartAgent();
    await useAIStore.getState().sendMessage('run');
    const { params, onEvent } = startCalls[0];

    useAIStore.getState().clearMessages();
    expect(stopSpy).toHaveBeenCalledWith(params.runId);
    onEvent({ type: 'assistantStarted', messageId: 'stale-assistant' });
    expect(useAIStore.getState().messages).toHaveLength(0);
  });

  it('stopGeneration 在存在活动 run 时调用 stopAgent', async () => {
    const stopSpy = vi.spyOn(hostAgentModule, 'stopAgent').mockResolvedValue();
    mockStartAgent();
    await useAIStore.getState().sendMessage('run');
    const { params } = startCalls[0];

    useAIStore.getState().stopGeneration();
    expect(stopSpy).toHaveBeenCalledWith(params.runId);
  });

  it('handleAgentEvent: runFinished error 追加错误消息并设置错误状态', async () => {
    mockStartAgent();
    await useAIStore.getState().sendMessage('boom');
    const { onEvent } = startCalls[0];

    onEvent({ type: 'runFinished', reason: 'error', error: 'network down' });

    const state = useAIStore.getState();
    expect(state.error).toBe('network down');
    expect(state.agentStatus).toBe('error');
    const last = state.messages[state.messages.length - 1];
    expect(last.status).toBe('error');
    expect(last.content).toBe('network down');
  });

  describe('compactHistory & slash command interception', () => {
    it('compactHistory 会话消息少于等于2条时不执行并返回 false', async () => {
      useAIStore.setState({
        messages: [
          { id: '1', role: 'user', content: 'hello', timestamp: 1 },
          { id: '2', role: 'assistant', content: 'hi', timestamp: 2 },
        ],
      });

      const res = await useAIStore.getState().compactHistory();
      expect(res).toBe(false);
      expect(useAIStore.getState().messages).toHaveLength(2);
    });

    it('compactHistory 正常总结多轮会话、标记已归档并追加 isSummary 摘要卡片', async () => {
      const sessionId = await useAIStore.getState().createNewSession('测试压缩会话');
      useAIStore.setState({
        currentSessionId: sessionId,
        messages: [
          { id: '1', role: 'user', content: '步骤1：创建HTTP请求节点', timestamp: 1 },
          { id: '2', role: 'assistant', content: '已为您创建HTTP节点', timestamp: 2 },
          { id: '3', role: 'user', content: '步骤2：添加状态断言', timestamp: 3 },
          { id: '4', role: 'assistant', content: '已为您添加断言', timestamp: 4 },
        ],
      });

      vi.spyOn(hostAgentModule, 'compactHistory').mockResolvedValue({
        content: '### Objective\n- User created HTTP request and assertions.',
        estimatedTokens: 42,
      });

      const res = await useAIStore.getState().compactHistory();
      expect(res).toBe(true);

      const msgs = useAIStore.getState().messages;
      expect(msgs).toHaveLength(5);
      // 前4条历史消息应全部被标记为 isArchived: true
      expect(msgs.slice(0, 4).every((m) => m.isArchived === true)).toBe(true);

      // 第5条为新注入的 isSummary 消息
      const summaryMsg = msgs[4];
      expect(summaryMsg.isSummary).toBe(true);
      expect(summaryMsg.compactMeta?.compressedMessageCount).toBe(4);
      expect(summaryMsg.compactMeta?.originalTokenEstimate).toBeGreaterThan(0);
      expect(summaryMsg.content).toContain('User created HTTP request and assertions');

      // 验证已持久化至 aiSessionStorage
      const loaded = await aiSessionStorage.loadSession(sessionId);
      expect(loaded?.messages).toHaveLength(5);
      expect(loaded?.messages[4].isSummary).toBe(true);

    });

    it('sendMessage 遇到 /clear 指令自动拦截执行，不触发生成 run', async () => {
      const startSpy = vi.spyOn(hostAgentModule, 'startAgent');
      useAIStore.setState({
        messages: [{ id: '1', role: 'user', content: 'hello', timestamp: 1 }],
      });

      await useAIStore.getState().sendMessage('/clear');

      expect(useAIStore.getState().messages).toHaveLength(0);
      expect(startSpy).not.toHaveBeenCalled();
    });

    it('sendMessage 遇到 /help 指令自动拦截并追加指令说明', async () => {
      const startSpy = vi.spyOn(hostAgentModule, 'startAgent');

      await useAIStore.getState().sendMessage('/help');

      const msgs = useAIStore.getState().messages;
      expect(msgs).toHaveLength(1);
      expect(msgs[0].role).toBe('assistant');
      expect(msgs[0].content).toContain('/compact');
      expect(startSpy).not.toHaveBeenCalled();
    });

    it('compactHistory 处于生成状态中阻断执行并返回 false', async () => {
      useAIStore.setState({
        agentStatus: 'thinking',
        messages: [
          { id: '1', role: 'user', content: 'msg1', timestamp: 1 },
          { id: '2', role: 'assistant', content: 'msg2', timestamp: 2 },
          { id: '3', role: 'user', content: 'msg3', timestamp: 3 },
        ],
      });

      const res = await useAIStore.getState().compactHistory();
      expect(res).toBe(false);
      // messages 保持不变
      expect(useAIStore.getState().messages).toHaveLength(3);
    });

    it('compactHistory 执行期间用户切换会话，不污染新会话状态，安全落盘原会话', async () => {
      const sess1 = await useAIStore.getState().createNewSession('会话1');
      const sess2 = await useAIStore.getState().createNewSession('会话2');

      // 切换到会话1
      await useAIStore.getState().switchSession(sess1);
      const sess1Messages = [
        { id: 'm1', role: 'user' as const, content: '会话1步骤1', timestamp: 1 },
        { id: 'm2', role: 'assistant' as const, content: '会话1步骤2', timestamp: 2 },
        { id: 'm3', role: 'user' as const, content: '会话1步骤3', timestamp: 3 },
      ];
      useAIStore.setState({ messages: sess1Messages });

      // 模拟 streamChatCompletion 执行中途用户切换到了会话2
      vi.spyOn(hostAgentModule, 'compactHistory').mockImplementation(async () => {
        // 模拟异步返回前，用户点击了切换到会话2
        useAIStore.setState({
          currentSessionId: sess2,
          messages: [{ id: 's2_m1', role: 'user' as const, content: '会话2内容', timestamp: 10 }],
        });
        return { content: '会话1结构化摘要', estimatedTokens: 12 };
      });

      const res = await useAIStore.getState().compactHistory();
      expect(res).toBe(true);

      // 当前活跃会话依然是会话2，messages 不被会话1污染
      expect(useAIStore.getState().currentSessionId).toBe(sess2);
      expect(useAIStore.getState().messages).toEqual([
        { id: 's2_m1', role: 'user', content: '会话2内容', timestamp: 10 },
      ]);

      // 验证后台持久化中的会话1已被安全更新并写入摘要
      const savedSess1 = await aiSessionStorage.loadSession(sess1);
      expect(savedSess1?.messages).toBeDefined();
      expect(savedSess1?.messages.some((m) => m.isSummary)).toBe(true);

    });

    it('sendMessage 在正在执行压缩时阻断新消息提交', async () => {
      const startSpy = vi.spyOn(hostAgentModule, 'startAgent');
      useAIStore.setState({ isCompacting: true });

      await useAIStore.getState().sendMessage('新提问');

      expect(startSpy).not.toHaveBeenCalled();
      expect(useAIStore.getState().messages).toHaveLength(0);
    });
  });
  it('当达到最大迭代轮次且未自然完成时，自动追加友好提示消息并停止', async () => {
    useSettingsStore.setState({ aiMaxIterations: 5 });
    mockStartAgent();

    await useAIStore.getState().sendMessage('请一直帮我排查');
    expect(startCalls).toHaveLength(1);
    const { params, onEvent } = startCalls[0];
    expect(params.maxIterations).toBe(5);

    onEvent({ type: 'runFinished', reason: 'iteration_limit', maxIterations: 5 });

    const messages = useAIStore.getState().messages;
    const lastMsg = messages[messages.length - 1];
    expect(lastMsg.role).toBe('assistant');
    expect(lastMsg.id).toContain('iteration_limit');
    expect(lastMsg.content).toContain('5');
    expect(lastMsg.content).toContain('已达单次最大操作限制');
    expect(useAIStore.getState().agentStatus).toBe('idle');
  });
});
