/**
 * AI ReAct Agent Loop (pure orchestration, dependencies injected)
 */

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
import { sanitizeChatMessages } from '@/services/ai/openaiClient';
import { pruneMessagesForSending } from '@/services/ai/contextBuilder';

export interface PendingResolution {
  approved: boolean;
  userResponse?: string;
}

export interface AgentLoopDeps {
  provider: AIProviderConfig;
  tools: AIToolDefinition[];
  maxIterations: number;
  callModel: (req: {
    provider: AIProviderConfig;
    messages: AIMessage[];
    tools: AIToolDefinition[];
    callbacks: ChatStreamCallbacks;
    signal: AbortSignal;
  }) => Promise<ChatCompletionResult>;
  buildSystemPromptText: () => string;
  getSteerPrefix: () => string;
  getMessages: () => AIMessage[];
  updateMessages: (updater: (messages: AIMessage[]) => AIMessage[]) => void;
  setAgentStatus: (status: AIAgentStatus) => void;
  setActiveStreamingMessageId: (id: string | null) => void;
  setActiveExecutingToolCallId: (id: string | null) => void;
  persistSession: () => Promise<void>;
  isAlwaysTrustHighRisk: () => boolean;
  isHighRiskTool: (name: string, args: Record<string, unknown>) => boolean;
  createPendingAction: (
    tc: AIToolCall,
    args: Record<string, unknown>,
  ) => AIPendingAction;
  addPendingAction: (action: AIPendingAction) => void;
  awaitResolution: (action: AIPendingAction) => Promise<PendingResolution>;
  dispatchToolCall: (
    name: string,
    args: Record<string, unknown>,
  ) => Promise<unknown>;
  iterationLimitText: (count: number) => string;
}

export interface AgentLoopHandle {
  promise: Promise<void>;
  signal: AbortSignal;
  abortIteration: () => void;
  stop: () => void;
}

export function startAgentLoop(deps: AgentLoopDeps): AgentLoopHandle {
  const sessionAbortController = new AbortController();
  const sessionSignal = sessionAbortController.signal;
  let currentIterationAbortController: AbortController | null = null;

  const abortIteration = () => {
    if (currentIterationAbortController) {
      currentIterationAbortController.abort();
      currentIterationAbortController = null;
    }
  };

  const stop = () => {
    sessionAbortController.abort();
    if (currentIterationAbortController) {
      currentIterationAbortController.abort();
      currentIterationAbortController = null;
    }
  };

  const promise = (async () => {
    let iteration = 0;
    let naturallyFinished = false;

    while (iteration < deps.maxIterations) {
      if (sessionSignal.aborted) break;
      iteration++;

      const iterationController = new AbortController();
      currentIterationAbortController = iterationController;
      const iterationSignal = iterationController.signal;

      // 构建最新的全局 System Prompt + 运行时动态快照
      const systemMessage: AIMessage = {
        id: `sys_${Date.now()}`,
        role: 'system',
        content: deps.buildSystemPromptText(),
        timestamp: Date.now(),
      };

      const currentHistory = deps.getMessages();
      const steerPrefix = deps.getSteerPrefix();
      const formattedHistory: AIMessage[] = pruneMessagesForSending(
        currentHistory,
        steerPrefix,
      );
      const messagesToSend: AIMessage[] = sanitizeChatMessages([
        systemMessage,
        ...formattedHistory,
      ]);

      // 占位 Assistant 消息
      const assistantMsgId = `msg_${Date.now()}_assistant_${iteration}`;
      const placeholderAssistantMsg: AIMessage = {
        id: assistantMsgId,
        role: 'assistant',
        content: '',
        status: 'streaming',
        timestamp: Date.now(),
      };

      deps.updateMessages((messages) => [...messages, placeholderAssistantMsg]);
      deps.setActiveStreamingMessageId(assistantMsgId);
      deps.setAgentStatus('thinking');

      let result: ChatCompletionResult | null = null;
      let iterationInterrupted = false;

      // 流式批处理缓冲器：聚合高频 chunk（尤其是上万字深度推理过程），避免主线程任务风暴与频繁同步重排
      let pendingContent = '';
      let pendingThought = '';
      let pendingToolCalls: AIToolCall[] | null = null;
      let streamFlushTimer: number | NodeJS.Timeout | null = null;

      const flushStreamBuffer = () => {
        if (streamFlushTimer) {
          clearTimeout(streamFlushTimer);
          streamFlushTimer = null;
        }
        if (!pendingContent && !pendingThought && !pendingToolCalls) {
          return;
        }
        const addContent = pendingContent;
        const addThought = pendingThought;
        const newToolCalls = pendingToolCalls;
        pendingContent = '';
        pendingThought = '';
        pendingToolCalls = null;

        deps.updateMessages((messages) =>
          messages.map((m) => {
            if (m.id !== assistantMsgId) return m;
            return {
              ...m,
              content: addContent ? m.content + addContent : m.content,
              thought: addThought ? (m.thought || '') + addThought : m.thought,
              tool_calls: newToolCalls ?? m.tool_calls,
            };
          }),
        );
      };

      const scheduleStreamFlush = () => {
        if (!streamFlushTimer) {
          streamFlushTimer = setTimeout(() => {
            flushStreamBuffer();
          }, 50); // ~20fps 批处理频率，兼顾平滑视觉流出与主线程响应性
        }
      };

      try {
        result = await deps.callModel({
          provider: deps.provider,
          messages: messagesToSend,
          tools: deps.tools,
          callbacks: {
            onContentChunk: (chunk) => {
              pendingContent += chunk;
              scheduleStreamFlush();
            },
            onThoughtChunk: (chunk) => {
              pendingThought += chunk;
              scheduleStreamFlush();
            },
            onToolCallsUpdate: (toolCalls) => {
              pendingToolCalls = toolCalls;
              scheduleStreamFlush();
            },
          },
          signal: iterationSignal,
        });
      } catch (err: unknown) {
        if (sessionSignal.aborted) {
          break;
        }
        if (iterationSignal.aborted) {
          iterationInterrupted = true;
        } else {
          throw err;
        }
      } finally {
        flushStreamBuffer();
        currentIterationAbortController = null;
      }

      if (sessionSignal.aborted) break;

      // 如果单轮被用户中途插话打断，保留已有内容或清理空消息，并立即进入下一轮思考新指令
      if (iterationInterrupted || !result) {
        deps.updateMessages((messages) => {
          const existing = messages.find((m) => m.id === assistantMsgId);
          if (
            !existing ||
            (!existing.content?.trim() &&
              !existing.thought?.trim() &&
              (!existing.tool_calls || existing.tool_calls.length === 0))
          ) {
            return messages.filter((m) => m.id !== assistantMsgId);
          }
          return messages.map((m) =>
            m.id === assistantMsgId
              ? { ...m, tool_calls: undefined, status: 'done' as const }
              : m,
          );
        });
        deps.setActiveStreamingMessageId(null);
        await deps.persistSession();
        continue;
      }

      // 固化 Assistant 消息 (如果完全无内容无工具，则清除占位消息，避免多出空白头像)
      const hasContent = Boolean(result.content && result.content.trim().length > 0);
      const hasThought = Boolean(result.thought && result.thought.trim().length > 0);
      const hasToolCalls = Boolean(result.tool_calls && result.tool_calls.length > 0);

      if (!hasContent && !hasThought && !hasToolCalls) {
        deps.updateMessages((messages) =>
          messages.filter((m) => m.id !== assistantMsgId),
        );
        deps.setActiveStreamingMessageId(null);
      } else {
        const finalizedContent = result.content;
        const finalizedThought = result.thought;
        const finalizedToolCalls = result.tool_calls;
        deps.updateMessages((messages) =>
          messages.map((m) =>
            m.id === assistantMsgId
              ? {
                  ...m,
                  content: finalizedContent,
                  thought: finalizedThought,
                  tool_calls: finalizedToolCalls,
                  status: 'done',
                }
              : m,
          ),
        );
        deps.setActiveStreamingMessageId(null);
      }
      await deps.persistSession();

      // 如果没有触发 Tool Calls，任务已自然完成或模型向用户做出说明/提问
      if (!result.tool_calls || result.tool_calls.length === 0) {
        deps.setAgentStatus('idle');
        naturallyFinished = true;
        break;
      }

      // 存在 Tool Calls，开始执行工具
      deps.setAgentStatus('executing_tools');

      const toolCalls = result.tool_calls;
      for (let tcIdx = 0; tcIdx < toolCalls.length; tcIdx++) {
        const tc = toolCalls[tcIdx];
        if (sessionSignal.aborted) {
          for (let remIdx = tcIdx; remIdx < toolCalls.length; remIdx++) {
            const remTc = toolCalls[remIdx];
            const cancelledToolMessage: AIMessage = {
              id: `msg_${Date.now()}_tool_${remTc.id}`,
              role: 'tool',
              tool_call_id: remTc.id,
              name: remTc.function.name,
              content: JSON.stringify({
                success: false,
                cancelled: true,
                message: 'Execution aborted by user.',
              }),
              timestamp: Date.now(),
            };
            deps.updateMessages((messages) => [...messages, cancelledToolMessage]);
          }
          break;
        }
        deps.setActiveExecutingToolCallId(tc.id);
        tc.type = 'function';
        if (!tc.function.arguments || !tc.function.arguments.trim()) {
          tc.function.arguments = '{}';
        }
        let parsedArgs: Record<string, unknown> = {};
        try {
          parsedArgs = JSON.parse(tc.function.arguments);
        } catch {
          tc.function.arguments = '{}';
          parsedArgs = {};
        }
        let toolOutputStr = '';

        if (tc.function.name === 'ask_user') {
          // ask_user 显式要求用户交互输入，无论是否开启 full trust，均挂起等待用户响应
          const pendingAction: AIPendingAction = {
            id: `action-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
            toolCallId: tc.id,
            toolName: tc.function.name,
            args: parsedArgs,
            description: String(parsedArgs.question || ''),
            status: 'pending',
            createdAt: Date.now(),
            isUserInput: true,
          };

          deps.addPendingAction(pendingAction);
          deps.setAgentStatus('waiting_confirmation');

          const resolution = await deps.awaitResolution(pendingAction);
          if (!sessionSignal.aborted) {
            deps.setAgentStatus('executing_tools');
          }

          if (resolution.approved) {
            toolOutputStr = JSON.stringify({
              success: true,
              answer: resolution.userResponse ?? '',
            });
          } else {
            toolOutputStr = JSON.stringify({
              success: false,
              cancelled: true,
              message: 'User declined to provide input.',
            });
          }
        } else {
          // 检查是否为高风险操作
          const isHighRisk = deps.isHighRiskTool(tc.function.name, parsedArgs);
          const needsConfirmation = isHighRisk && !deps.isAlwaysTrustHighRisk();

          if (needsConfirmation) {
            const pendingAction = deps.createPendingAction(tc, parsedArgs);

            deps.addPendingAction(pendingAction);
            deps.setAgentStatus('waiting_confirmation');

            // 挂起等待用户点击确认
            const resolution = await deps.awaitResolution(pendingAction);
            if (!sessionSignal.aborted) {
              deps.setAgentStatus('executing_tools');
            }

            if (resolution.approved) {
              try {
                const toolResult = await deps.dispatchToolCall(
                  tc.function.name,
                  parsedArgs,
                );
                toolOutputStr = JSON.stringify(toolResult);
              } catch (err: unknown) {
                toolOutputStr = JSON.stringify({
                  success: false,
                  error: err instanceof Error ? err.message : String(err),
                });
              }
            } else {
              toolOutputStr = JSON.stringify({
                success: false,
                cancelled: true,
                message: 'User rejected the operation.',
              });
            }
          } else {
            // 普通安全工具，或开启完全信任模式下的高风险操作直接执行
            if (isHighRisk) {
              const pendingAction: AIPendingAction = {
                ...deps.createPendingAction(tc, parsedArgs),
                status: 'approved',
              };
              deps.addPendingAction(pendingAction);
            }
            try {
              const toolResult = await deps.dispatchToolCall(
                tc.function.name,
                parsedArgs,
              );
              toolOutputStr = JSON.stringify(toolResult);
            } catch (err: unknown) {
              toolOutputStr = JSON.stringify({
                success: false,
                error: err instanceof Error ? err.message : String(err),
              });
            }
          }
        }

        // 添加 Tool 结果消息
        const toolResultMessage: AIMessage = {
          id: `msg_${Date.now()}_tool_${tc.id}`,
          role: 'tool',
          tool_call_id: tc.id,
          name: tc.function.name,
          content: toolOutputStr,
          timestamp: Date.now(),
        };

        deps.updateMessages((messages) => {
          const msgs = [...messages];
          const trailingUserIndices: number[] = [];
          for (let idx = msgs.length - 1; idx >= 0; idx--) {
            if (msgs[idx].role === 'user' && msgs[idx].isCorrection) {
              trailingUserIndices.push(idx);
            } else {
              break;
            }
          }
          if (trailingUserIndices.length > 0) {
            const insertIdx = trailingUserIndices[trailingUserIndices.length - 1];
            msgs.splice(insertIdx, 0, toolResultMessage);
          } else {
            msgs.push(toolResultMessage);
          }
          return msgs.map((m) =>
            m.id === assistantMsgId && m.tool_calls
              ? {
                  ...m,
                  tool_calls: m.tool_calls.map((c) =>
                    c.id === tc.id ? { ...c, output: toolOutputStr } : c,
                  ),
                }
              : m,
          );
        });
        deps.setActiveExecutingToolCallId(null);

        await deps.persistSession();
      }

      // 继续下一轮 ReAct 循环，让 LLM 观察工具执行结果
    }

    // 如果因达到最大执行轮次而退出循环，向用户发出友好明确的提示
    if (
      !naturallyFinished &&
      !sessionSignal.aborted &&
      iteration >= deps.maxIterations
    ) {
      const hitLimitNotice: AIMessage = {
        id: `msg_${Date.now()}_iteration_limit`,
        role: 'assistant',
        content: deps.iterationLimitText(deps.maxIterations),
        timestamp: Date.now(),
        status: 'done',
      };
      deps.updateMessages((messages) => [...messages, hitLimitNotice]);
      await deps.persistSession();
    }
  })();

  return {
    promise,
    signal: sessionAbortController.signal,
    abortIteration,
    stop,
  };
}
