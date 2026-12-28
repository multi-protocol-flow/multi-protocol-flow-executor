/**
 * 类型定义统一导出
 */

// 端口类型
export type { Port, PortType } from './port';

// 节点类型
export type {
  NodeType,
  NodePosition,
  HttpMethod,
  HttpBodyType,
  ContentType,
  FormFieldType,
  FormField,
  ConditionType,
  ConditionOperator,
  ExpectedValueType,
  EntryConfig,
  EndConfig,
  ProxyConfig,
  HttpConfig,
  HttpIngressConfig,
  HttpRespondConfig,
  ConditionalConfig,
  WsCollectMode,
  WsMatchType,
  WsMessageType,
  WsCollectCondition,
  WsConnectConfig,
  WsSendCollectConfig,
  WsCloseConfig,
  TcpFramingMode,
  FramingConfig,
  TcpConnectConfig,
  TcpSendConfig,
  TcpReceiveConfig,
  TcpCloseConfig,
  UdpBindConfig,
  UdpSendToConfig,
  UdpRecvFromConfig,
  UdpCloseConfig,
  RecordingDirection,
  RecordingEntry,
  TcpUdpRecording,
  VariableExtractorConfig,
  SseConnectConfig,
  SseListenConfig,
  SseDisconnectConfig,
  GraphqlConnectConfig,
  GraphqlQueryConfig,
  GraphqlSubscribeConfig,
  GraphqlIntrospectConfig,
  GraphqlDisconnectConfig,
  AssertionOperator,
  AssertionMode,
  OnFailureMode,
  Assertion,
  AssertionNodeConfig,
  AssertionResult,
  AssertionOutput,
  ScriptNodeConfig,
  NodeData,
  SubFlowConfig,
  LoopSource,
  LoopReportConfig,
  LoopConfig,
  DelayConfig,
  VariableMapping,
  Node,
  AnyNodeType,
  AnyNodeData,
  AnyNode,
  PluginNodeData,
  ExecutionErrorStrategy,
} from './node';
export {
  isEntryConfig,
  isEntryNodeType,
  isEndConfig,
  isHttpConfig,
  isHttpIngressConfig,
  isHttpRespondConfig,
  isConditionalConfig,
  isWsConnectConfig,
  isWsSendCollectConfig,
  isWsCloseConfig,
  isTcpConnectConfig,
  isTcpSendConfig,
  isTcpReceiveConfig,
  isTcpCloseConfig,
  isUdpBindConfig,
  isUdpSendToConfig,
  isUdpRecvFromConfig,
  isUdpCloseConfig,
  isAssertionConfig,
  isScriptConfig,
  isSubFlowConfig,
  isLoopConfig,
  isDelayConfig,
  isVariableExtractorConfig,
  isSseConnectConfig,
  isSseListenConfig,
  isSseDisconnectConfig,
  isGraphqlConnectConfig,
  isGraphqlQueryConfig,
  isGraphqlSubscribeConfig,
  isGraphqlIntrospectConfig,
  isGraphqlDisconnectConfig,
  isProxyConfig,
} from './node';



// 连接类型
export type { Connection } from './connection';

// 流程与环境类型
export type { Flow, FlowSubGraph, FlowMetadata, FlowTab, FlowTabSession } from './flow';
export type { EnvironmentSet, EnvironmentMetadata, EnvironmentComparisonItem } from './environment';
export { getActiveVariables } from './flow';
// 错误类型
export type { ErrorKind, ErrorCode, ErrorDetail } from './error';
export { isFatalError } from './error';

// 报告类型
export type {
  ExecutionStatus,
  VariableChange,
  NodeExecutionReport,
  IterationSummary,
  StageExecutionReport,
  FlowStagesReport,
  FlowStatistics,
  FlowExecutionReport,
  PluginStreamEvent,
  PluginStreamStats,
  PluginStreamRecord,
} from './report';

// 执行事件类型
export type { ExecutionEvent, PluginEventData, NodeStreamChunk, NodeStreamData } from './execution_event';

// IPC 类型
export type {
  LoadFlowCommandInput,
  LoadFlowCommandOutput,
  SaveFlowCommandInput,
  SaveFlowCommandOutput,
  CreateFlowCommandInput,
  CreateFlowCommandOutput,
  ExecuteFlowCommandInput,
  ExecuteFlowCommandOutput,
  UpdateNodeCommandInput,
  UpdateNodeCommandOutput,
  DeleteNodeCommandInput,
  DeleteNodeCommandOutput,
} from './ipc';

// 设置类型
export type {
  Settings,
  SettingsState,
  SettingsActions,
  SettingsStore,
} from './settings';

// 插件设置 / 插件市场类型
export type {
  PluginDirInfo,
  PluginDirSource,
  InstalledPlugin,
  MarketplacePlugin,
  MarketplacePlatformAsset,
} from './plugins';

// MCP Server 流程导出与服务治理类型
export type {
  McpPluginStatus,
  McpStartConfig,
  McpServerInstance,
  McpToolInspection,
  McpClientSnippets,
} from './mcp';

// 变量类型
export type { Variable, VariablePool, OutputMapping } from './variable';

// 调试类型
export type {
  DebugStatus,
  PauseReason,
  EndReason,
  DebugCommand,
  ExecutionStackEntry,
  DebugEvent,
  DebugSessionState,
  GrpcConnectionInfo,
  GrpcMethodCallRecord,
} from './debug';
export { DEBUG_HEALTH_CONFIG } from './debug';

// WebSocket 流类型
export type {
  MessageDirection,
  MessageContent,
  WsMessage,
  WsStreamSegment,
  WsSegmentSummary,
  WsConnectionStream,
  WsStreamSummary,
} from './ws_stream';

// 压力测试类型
export type {
  StressTestStatus,
  StressTestConfig,
  StressTestProgress,
  ErrorSample,
  ResponseTimeDistribution,
  ErrorStatistics,
  StressTestStatistics,
  StressTestReport,
} from './stressTest';

// 数据集执行类型
export type {
  FailureStrategy,
  DatasetExecutionConfig,
  CsvInfo,
  RowStatus,
  RowSummary,
  DatasetExecutionReport,
  DatasetEvent,
  DatasetReportSummary,
} from './dataset';


// 插件 iframe 协议类型
export type {
  PluginIframeHostMessageType,
  PluginIframePluginMessageType,
  PluginIframeMessageType,
  PluginIframeHostApi,
  PluginIframeNodeSnapshot,
  PluginIframeInitPayload,
  PluginIframeConfigUpdatedPayload,
  PluginIframeActionResultPayload,
  PluginIframeReadyPayload,
  PluginIframeConfigChangedPayload,
  PluginIframeRequestActionPayload,
  PluginIframeResizePayload,
  PluginIframeErrorPayload,
  PluginIframeInitMessage,
  PluginIframeConfigUpdatedMessage,
  PluginIframeActionResultMessage,
  PluginIframeReadyMessage,
  PluginIframeConfigChangedMessage,
  PluginIframeRequestActionMessage,
  PluginIframeResizeMessage,
  PluginIframeErrorMessage,
  PluginIframeHostMessage,
  PluginIframePluginMessage,
  PluginIframeMessage,
} from './plugin-iframe';

// AI 助手类型
export type {
  AIProviderConfig,
  AIFunctionCall,
  AIToolCall,
  AIMessageRole,
  AIMessageStatus,
  AIMessage,
  AIPendingActionStatus,
  AIPendingAction,
  AIAgentStatus,
  AIState,
  AISessionMetadata,
  AISession,
  AiRunFinishReason,
  AiVerification,
  AiApprovalRequest,
  AiAgentEvent,
  AgentStartParams,
  CompactResult,
} from './ai';
export {
  isPluginIframeMessage,
  createInitMessage,
  createConfigUpdatedMessage,
  createActionResultMessage,
  createThemeChangedMessage,
} from './plugin-iframe';

// 工作区类型
export type {
  Workspace,
  WorkspaceState,
  CreateWorkspaceInput,
  UpdateWorkspacePathsInput,
} from './workspace';

// 动态变量类型
export type {
  DynamicVariableCategory,
  DynamicVariableItem,
} from './dynamicVariable';
export {
  DYNAMIC_VARIABLES,
  isDynamicVariable,
  getDynamicVariablesByCategory,
} from './dynamicVariable';

// 外部运行（CLI / MCP）联动类型
export type {
  ExternalRunSource,
  ExternalRunStatus,
  ExternalNodeStatus,
  McpTelemetryPayload,
  ExternalRunState,
  ExternalRunEventPayload,
  ExternalToolCallEvent,
  ExternalToolCallOutcome,
} from './externalRun';
