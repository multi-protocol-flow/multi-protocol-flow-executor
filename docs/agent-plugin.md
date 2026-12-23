# Agent 智能体插件设计与技术规范文档

> **Status:** Implemented (M1)
> **范围:** 基于 `mpe-plugin-sdk` 的通用 Agent 智能体插件（`plugins/agent/`），以 Sidecar 插件形式提供 ReAct 范式自主决策节点 `agent:react`
> **关联文档:** `docs/plugin-architecture.md`（插件架构）、`docs/plugin-protocol.md`（Wire 规范）、`docs/plugin-sdk.md`（SDK 指南）、`docs/grpc-plugin.md`（插件参考实现）
> **仓库位置:** `plugins/agent/`（独立 workspace、独立 `Cargo.lock`；插件自带 React 前端 `plugins/agent/frontend/`）
> **SDK 依赖:** `mpe-plugin-sdk`（宿主通过 `flow-engine-executor` 的 ToolBridge HTTP 回调执行节点工具）

---

## 0. 概要与架构定位 (Overview & Positioning)

### 0.1 核心定义
在 Multi-Protocol Flow Executor (MPE) 架构中，传统节点（如 HTTP Request、Redis Command、Database Query、gRPC Call 等）均属于**确定性单步执行器**，其执行逻辑由用户在画布中静态编排决定。

**Agent 插件（`agent:react`）** 定位为 MPE 流程中的 **LLM 驱动自主决策大脑与动态调度中心**：
- 采用 **ReAct (Reasoning + Acting)** 循环模式，根据动态输入数据、前序节点输出及给定的目标，自主规划多步行动。
- 通过大模型推理生成思考过程（Chain-of-Thought / Thinking），决定是否调用工具、调用何种工具、构造何种参数。
- 观察工具底层执行反馈，在遇到错误时触发**自我修复（Self-Correction）**机制，直至达成目标并产出最终结论。

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                          MPE 画布流程 (Canvas Flow)                          │
│                                                                             │
│   ┌───────────────┐        ┌──────────────────┐        ┌────────────────┐   │
│   │  HTTP Ingress │───────►│   agent:react    │───────►│  Notification  │   │
│   │ (获取告警数据) │        │ (自主排障与修复)  │        │   (发送飞书群)   │   │
│   └───────────────┘        └─────────┬────────┘        └────────────────┘   │
└──────────────────────────────────────┼──────────────────────────────────────┘
                                       │ 动态调度全协议工具 (Dynamic Tools)
        ┌──────────────────────────────┼──────────────────────────────┐
        ▼                              ▼                              ▼
┌───────────────┐              ┌───────────────┐              ┌───────────────┐
│  Redis (查询) │              │  SQL (查日志) │              │  gRPC (重启)  │
└───────────────┘              └───────────────┘              └───────────────┘
```

### 0.2 协议无关 (Protocol-Agnostic) 与全协议 Tools 动态转换
Agent 插件本身不绑定任何特定协议。得益于 MPE 宿主统一的节点执行能力与插件生态，**MPE 中的任何协议节点、独立动作或子流程均可动态映射为 Agent 的 Tool**：
- **内置协议：** HTTP (`http:request`), WebSocket (`ws:send`), Script (`script`), Assertion (`assertion`), TCP (`tcp:send`), SSE (`sse:subscribe`), GraphQL (`graphql:query`)。
- **插件协议：** Database (`db:query`), Redis (`redis:cmd`), gRPC (`grpc:call`), Kafka (`kafka:produce`), Mongo (`mongo:find`), S3 (`s3:get_object`), MCP (`mcp:call_tool`) 等。
- **复合子流程：** 嵌套子流程（`.mpf` 流程），可作为一个复合高阶 Tool 暴露给 Agent。

---

## 1. 工具回传协议：宿主 ToolBridge HTTP (Actual Wire Protocol)

> 实现位置：宿主 `src-tauri/crates/flow-engine-executor/src/tool_bridge.rs`；插件侧 `plugins/agent/src/nodes/react.rs`。
> 实际协议**不是** JSON-RPC `host.call_tool`：宿主在流程执行时为每个 execution 起一个带鉴权的本地回环 HTTP 服务，并把句柄通过执行上下文 provider `tool_bridge { url, token }` 注入（`context.set_provider("tool_bridge", ...)`；插件优先从 `ctx.providers()["tool_bridge"]` 读取，仅以 config/env 作为兜底）。

### 1.1 架构拓扑
```
MPE 宿主进程 (flow-engine-executor)                    Agent 插件进程 (agent:react)
┌─────────────────────────────────────────────┐       ┌─────────────────────────────────────────────┐
│ FlowExecutor 启动 ToolBridgeServer          │       │ AgentReActExecutor                          │
│ (127.0.0.1:0, 每 execution 注册 context)    │       │ 1. 组装 Prompt / Tools                      │
│                                             │       │ 2. 调用 OpenAI 兼容 LLM                     │
│   execute(state) 注入:                      │       │ 3. 模型产出 tool_call                       │
│   tool_bridge: { url, token }               │──────►│                                             │
│                                             │       │ 4. POST {url}/tool/execute                  │
│                                             │       │    Header: x-mpe-bridge-token: <token>      │
│  POST /tool/execute                         │◄──────┤    Body: ToolExecuteRequest                 │
│  ├─ 校验 token                              │       │                                             │
│  ├─ 按 execution_id 查找 ExecutionContext   │       │ 5. 解析 ToolExecuteResponse                 │
│  ├─ 用 execute_single_node 执行目标节点     │──────►│ 6. 结果写回对话，进入下一轮 ReAct           │
│  └─ 返回 ToolExecuteResponse                │       │                                             │
└─────────────────────────────────────────────┘       └─────────────────────────────────────────────┘
```

### 1.2 Request / Response 契约 (Rust: `tool_bridge.rs`)
- 鉴权头：`BRIDGE_TOKEN_HEADER = "x-mpe-bridge-token"`。
- 路由：`POST /tool/execute`；最大请求体 16 MiB。
- 请求 `ToolExecuteRequest`：
  ```json
  {
    "execution_id": "exec-uuid",
    "node_type": "http:request",
    "config": { "method": "get", "url": "https://api.example.com" }
  }
  ```
- 响应 `ToolExecuteResponse`：
  ```json
  {
    "success": true,
    "duration_ms": 42,
    "output": { "status": 200, "body": "..." },
    "raw_response": "{\"status\":200}"
  }
  ```
  失败时 `success: false`，`error_message` 携带底层错误，`raw_response` 供 Agent 自我修复推理。
- 执行上下文由宿主按 `execution_id` 注册/注销（`register_context` /
  `unregister_context`），插件只负责把 node config 打包发出。

### 1.3 入口职责边界
Copilot（GUI 编辑期）、`mpe ai`（无头编辑期）、`agent:react`/`llm:*`（运行期节点）与
MCP server/client（对外/对内互操作）的职责与验证契约见
[`docs/ai-architecture.md`](./ai-architecture.md)。宿主 AI 循环在
`flow-engine-ai` 单点实现；`agent:react` 插件保留独立节点内循环，通过上面的
ToolBridge 回调宿主执行真实节点工具。

## 2. 工具抽象与参数切分模型 (Tool Abstraction & Parameter Schema)

### 2.1 工具来源三态定义
在 Agent 配置中，Tool 支持三种来源形态：

```
                           ┌──────────────────────────────────────────────┐
                           │               Agent Tool 来源形态            │
                           └──────────────────────┬───────────────────────┘
                                                  │
              ┌───────────────────────────────────┼──────────────────────────────────┐
              ▼                                   ▼                                  ▼
   【LinkedNode 画布节点】              【StandaloneAction 独立动作】            【Subflow 复合子流程】
   - 引用画布上已存在的节点             - 无需在画布显式建节点                   - 引用独立 .mpf 流程文件
   - 复用其完整预设配置与连线           - 专为 Agent 声明协议动作                - 复合多协议多步骤任务
   - 例如：复用现有 "MySQL 连接池"       - 例如：临时执行 HTTP API 或 Redis       - 例如："用户退款并发送通知"
```

1. **画布连线节点 (`LinkedNode`)：**
   - 用户在画布上拖拽并配置好的节点（如配置了完备连接参数、安全凭证的 `db:query` 或 `http:request` 节点）。
   - Agent 节点通过 `target_node_id` 引用该节点。
2. **独立协议动作 (`StandaloneAction`)：**
   - 不需要在画布呈现独立节点图形，直接在 Agent 内部声明式定义协议动作（如快捷定义一个只读 Redis 查询或 DNS 解析）。
3. **子流程 (`Subflow`)：**
   - 引用工作空间内已有的 `.mpf` 流程文件，Agent 传入流程变量，由宿主执行整条子流程并汇总最终输出变量作为 Tool 结果返回。

### 2.2 参数切分与合并原理 (Static Preset vs LLM Dynamic Params)
为了兼顾**系统安全性**（防止大模型篡改核心鉴权参数或越权访问危险数据库）与**调用灵活性**，Agent 采用严格的“人类预设参数 + LLM 动态入参”切分模型：

| 参数类别 | 拥有者 | 典型字段 | 安全控制 |
|---|---|---|---|
| **固定预设参数 (`fixed_config`)** | 人类工程师 (配置面板) | `connection_uuid`, `base_url`, `auth_token`, `headers`, `timeout_ms` | 严格锁定，大模型不可见且不可覆写 |
| **动态入参 (`dynamic_args`)** | 大模型 (LLM Tool Calling) | `sql`, `command`, `path`, `query_params`, `body` | 经 Schema 约束，由模型根据推理生成 |

#### 参数合并算法 (`merge_tool_config`)
```rust
pub fn merge_tool_config(
    fixed_config: &serde_json::Value,
    dynamic_args: &serde_json::Value,
    override_allowed_keys: &[String],
) -> Result<serde_json::Value, ToolConfigError> {
    let mut final_config = fixed_config.clone();
    
    if let (Some(base_obj), Some(dyn_obj)) = (final_config.as_object_mut(), dynamic_args.as_object()) {
        for (key, val) in dyn_obj {
            // 仅允许模型填充被显式暴露给 Tool Schema 的白名单字段
            if override_allowed_keys.contains(key) {
                base_obj.insert(key.clone(), val.clone());
            } else {
                return Err(ToolConfigError::SecurityViolation(format!(
                    "LLM attempted to overwrite protected configuration field: {}", key
                )));
            }
        }
    }
    Ok(final_config)
}
```

### 2.3 自动生成 OpenAI 兼容 Function Calling Schema
Agent 插件根据每个 Tool 的定义与动态暴露字段，自动编译生成 OpenAI / Anthropic 兼容的 JSON Schema：

```json
{
  "type": "function",
  "function": {
    "name": "query_order_db",
    "description": "查询订单中心数据库。支持标准只读 SQL 查询，如查询订单状态、支付金额、创建时间等。",
    "parameters": {
      "type": "object",
      "properties": {
        "sql": {
          "type": "string",
          "description": "标准只读 SQL 语句。注意表名为 t_orders, t_order_items，禁止使用 DELETE/UPDATE/DROP 等写操作。"
        }
      },
      "required": ["sql"],
      "additionalProperties": false
    }
  }
}
```

---

## 3. ReAct 运行时执行引擎与自我修复机制 (ReAct Engine & Self-Correction)

### 3.1 运行时状态机 (ReAct Execution Loop)

```
                       ┌─────────────────────────────────────┐
                       │           1. 初始化状态             │
                       │ 组装 System Prompt / Input / Tools  │
                       └──────────────────┬──────────────────┘
                                          │
                                          ▼
                       ┌─────────────────────────────────────┐
                       │           2. 组装会话历史           │◄────────────────────────┐
                       │  [System, User, (Assistant, Tool)*] │                         │
                       └──────────────────┬──────────────────┘                         │
                                          │                                            │
                                          ▼                                            │
                       ┌─────────────────────────────────────┐                         │
                       │        3. 调用大模型 LLM API         │                         │
                       │    (流式接收 Thinking & ToolCalls)  │                         │
                       └──────────────────┬──────────────────┘                         │
                                          │                                            │
                                          ▼                                            │
                       ┌─────────────────────────────────────┐                         │
                       │         4. 判定模型输出类型         │                         │
                       └──────┬───────────────────────┬──────┘                         │
                              │                       │                                │
                 [产出最终答案] │                       │ [决定调用 Tool]                 │
                              ▼                       ▼                                │
              ┌────────────────────────┐  ┌────────────────────────┐                   │
              │     5. 校验收敛条件    │  │   6. 安全护栏与权限检查 │                   │
              │  构造 Agent 最终报告   │  │   (只读检查 / 注入拦截)│                   │
              └───────────────┬────────┘  └───────────┬────────────┘                   │
                              │                       │                                │
                              ▼                       ▼ [检查通过]                     │
              ┌────────────────────────┐  ┌────────────────────────┐                   │
              │     8. 执行成功结束    │  │       7. POST /tool/execute         │                   │
              │   路由到 'true' 输出端口│  │   派发执行宿主协议节点 │                   │
              └────────────────────────┘  └───────────┬────────────┘                   │
                                                      │                                │
                                                      ▼                                │
                                  ┌────────────────────────────────────────┐           │
                                  │      8. 评估工具结果与自我修复判定     │───────────┘
                                  │ 成功 ➔ 注入 Tool Message 正常迭代      │
                                  │ 失败 ➔ 注入详细 Error 驱动 LLM 修正重试│
                                  └────────────────────────────────────────┘
```

### 3.2 自我修复机制 (Self-Correction Engine)
在复杂的分布式环境与动态接口调用中，LLM 构造的入参可能出现偏差（如表名笔误、字段名不符、JSON 结构缺少必填项、HTTP 接口返回 404 等）。

传统工作流在节点报错后直接中断流程，而 **Agent 插件通过闭环错误反馈实现智能化自我修复**：

```
                                  自我修复循环 (Self-Correction Cycle)
                                  
  ┌─────────────────┐             ┌─────────────────┐             ┌─────────────────┐
  │ LLM 第一次尝试  │  调用报错    │ 宿主捕获底层错误 │  结构化反馈  │ LLM 收到错误上下文│
  │ SELECT * FROM   ├────────────►│ Table 't_order' ├────────────►│ "抱歉，表名错误，  │
  │ t_order LIMIT 1;│             │ doesn't exist   │             │ 应为 t_orders"  │
  └─────────────────┘             └─────────────────┘             └────────┬────────┘
                                                                           │
                                  ┌─────────────────┐                      │
                                  │ 宿主执行成功返回 │      再次发起调用    │
                                  │ 200 OK / 数据集 ◄──────────────────────┘
                                  └─────────────────┘  SELECT * FROM t_orders LIMIT 1;
```

#### 自我修复设计关键准则：
1. **真实底层错误上下文注入：** 宿主捕获到的原生错误（包含协议状态码、错误堆栈、数据库 Error Code、提示信息）原汁原味注入到对话历史中，作为 Tool Message 提供给模型。
2. **状态纯隔离（No Side-Effect on Canvas）：** 动态修复仅修改当前 Agent 执行上下文内的推理历史，**严禁修改画布上已保存的节点静态配置**。
3. **修复尝试次数控制：** 每次工具调用失败均计入 `iteration_count`，受最大迭代轮数 (`max_iterations`) 统一约束，防止模型在无法恢复的致命错误上无限死循环。

### 3.3 安全护栏与收敛控制 (Guardrails)
为保障生产系统稳定性，Agent 运行时内置三重硬核安全护栏：
- **最大迭代轮次 (`max_iterations`)：** 默认 10 轮。当超出阈值仍未收敛，状态机强制终止，将已有思维链与未完成原因输出，并路由至 `false` 端口。
- **全局只读模式 (`read_only_mode`)：** 开启后，插件在调用 ToolBridge 派发工具前进行静态语法与意图审计。
  - SQL 工具：拦截 `INSERT`, `UPDATE`, `DELETE`, `DROP`, `ALTER`, `TRUNCATE` 等关键字。
  - Redis 工具：仅允许 `GET`, `HGET`, `MGET`, `SCAN`, `KEYS` 等只读命令。
  - HTTP 工具：拦截 `POST`, `PUT`, `DELETE`, `PATCH` 请求。
- **单步与全局硬超时 (`timeout_secs`)：** 监控单次 LLM API 请求与单次 Tool 执行耗时，防止进程挂起。

---

## 4. 节点规格与多语言定义 (Node Specifications)

### 4.1 节点元数据
- **Type ID:** `agent:react`
- **Display Name (zh-CN):** ReAct 智能体
- **Display Name (en-US):** ReAct Agent
- **Category:** `agent`
- **Icon:** `Bot` / `Brain`
- **Input Ports:** `["in"]`
- **Output Ports:** `["true", "false"]`（成功达成目标收敛路由至 `true`；超限或不可逆致命错误路由至 `false`）

### 4.2 节点配置结构 (Rust / TypeScript)

#### 4.2.1 节点配置字段（与 `plugins/agent/src/lib.rs`、`src/types.rs` 一致）
`AgentReactConfig` 实际字段：
- `provider_uuid: Option<String>`
- `override_model: Option<String>` / `override_timeout_ms: Option<u64>`
- `provider: { base_url, api_key, model, timeout_ms, custom_headers? }`
- `system_prompt: String` / `user_prompt: String`
- `tools: Vec<AgentToolDefinition>`（`tool_type`: `"linked_node" | "standalone_action" | "subflow"`，含 `target_node_type`、`target_node_id?`、`fixed_config`、`dynamic_schema`、`require_confirmation`）
- `max_iterations: u32`（默认 10）
- `max_tool_calls_per_round: u32`（默认 5）
- `temperature: f32`（默认 0.2）
- `timeout_secs: u64`（默认 120）
- `read_only_mode: bool`
- `stream: bool`（默认 true）
- `enable_ask_human: bool`（默认 true）
- `step_by_step: bool`
- `interaction_timeout_secs: u64`（默认 60）
- 可选扩展：`mock_human_response`、`structured_output_enabled`、`structured_output_schema`、`export_variables`

宿主注入的 `tool_bridge` 句柄（`{ "url": "...", "token": "..." }`）不是用户配置字段，
执行时由 `flow-engine-executor` 作为执行上下文 provider（`tool_bridge`）注入，插件优先从
`ctx.providers()["tool_bridge"]` 读取。

#### 4.2.2 输出结果结构体 (Output & Report Payload)
```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentReactOutput {
    /// 是否成功收敛达成目标
    pub success: bool,
    /// 最终结论文本 (Markdown 格式)
    pub final_answer: String,
    /// 实际迭代轮数
    pub iterations: u32,
    /// 工具调用总次数
    pub tool_call_count: u32,
    /// 自我修复发生次数
    pub self_corrections_count: u32,
    /// Token 消耗统计
    pub token_usage: TokenUsage,
    /// 完整全量时间线记录
    pub timeline: Vec<TimelineStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenUsage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub total_tokens: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineStep {
    pub step_index: u32,
    /// 步骤类别: "thought" | "tool_call" | "self_correction" | "final_answer"
    pub step_type: String,
    /// 该轮的思维链推理内容
    pub thought: Option<String>,
    /// 工具调用信息
    pub tool_call: Option<TimelineToolCall>,
    /// 单步消耗的耗时 (毫秒)
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineToolCall {
    pub tool_id: String,
    pub tool_name: String,
    pub node_type: String,
    pub input_args: serde_json::Value,
    pub success: bool,
    pub output_data: Option<serde_json::Value>,
    pub error_message: Option<String>,
    pub raw_response: String,
}
```

---

## 5. 嵌入式前端交互与全细节查看器 (Frontend Panels & Viewer)

Agent 插件自带独立的前端产物（基于 `plugins/agent/frontend/` 打包成单文件 HTML，宿主通过 `iframe + postMessage` 双向桥接通信），包含**设计态配置面板**与**运行态 Thinking Timeline 查看器**。

### 5.1 设计态配置面板 (Config Panel)

```
┌─────────────────────────────────────────────────────────────────────────────┐
│ ⚙️ 配置 ReAct 智能体 (agent:react)                                           │
├─────────────────────────────────────────────────────────────────────────────┤
│ 1. 大模型配置 (LLM Provider)                                                │
│    提供商: [ DeepSeek (OpenAI-Compatible)  ▼ ]                               │
│    模型名: [ deepseek-chat                 ▼ ]  采样温度: [ 0.2  ]          │
│    Base URL: [ https://api.deepseek.com/v1                                ] │
│    API Key:  [ {{env.DEEPSEEK_API_KEY}}                                   ] │
├─────────────────────────────────────────────────────────────────────────────┤
│ 2. 提示词设定 (Prompts)                                                     │
│    System Prompt:                                                           │
│    ┌──────────────────────────────────────────────────────────────────────┐ │
│    │ 你是资深运维与性能调优专家，负责针对告警日志分析异常并执行修复。    │ │
│    └──────────────────────────────────────────────────────────────────────┘ │
│    User Goal Prompt:                                                        │
│    ┌──────────────────────────────────────────────────────────────────────┐ │
│    │ 请排查订单延迟：{{steps.http_ingress.output.body.alert_desc}}       │ │
│    └──────────────────────────────────────────────────────────────────────┘ │
├─────────────────────────────────────────────────────────────────────────────┤
│ 3. 工具管理 (Registered Tools)                       [ + 添加协议工具 ]     │
│    ┌──────────────────────────────────────────────────────────────────────┐ │
│    │ 🔧 query_db (db:query) ➔ 引用节点: [ MySQL 订单主库 (node_2)  ▼ ]    │ │
│    │    描述: 查询订单明细与状态                                         │ │
│    │    动态入参: [ ✓ sql ]  (锁定 connection_uuid 与 timeout)            │ │
│    ├──────────────────────────────────────────────────────────────────────┤ │
│    │ 🔧 get_redis_cache (redis:cmd) ➔ 独立动作                             │ │
│    │    描述: 获取用户会话与锁状态                                       │ │
│    │    固定配置: connection_uuid: "redis_cluster_01"                     │ │
│    │    动态入参: [ ✓ command, ✓ key ]                                    │ │
│    └──────────────────────────────────────────────────────────────────────┘ │
├─────────────────────────────────────────────────────────────────────────────┤
│ 4. 安全护栏与收敛控制                                                       │
│    最大迭代轮数: [ 10 ]     超时控制: [ 120s ]     只读安全模式: [ 🔘 开启 ] │
└─────────────────────────────────────────────────────────────────────────────┘
```

### 5.2 运行态全细节查看器 (Thinking Timeline Viewer)

Thinking Timeline 必须记录 **100% 完整的思维与通信细节**，杜绝任何黑盒操作，使工程排错与模型决策完全透明：

```
┌─────────────────────────────────────────────────────────────────────────────┐
│ 🧠 Agent 决策与执行报告 (Thinking Timeline)                                  │
├─────────────────────────────────────────────────────────────────────────────┤
│ 📊 运行指标看板                                                             │
│    [ ⏱️ 总耗时: 3.42s ] [ 🪙 Total Tokens: 1,842 (Prompt: 1420 / Comp: 422) ]│
│    [ 🔄 迭代轮次: 3 轮 ] [ 🛠️ 工具调用: 2 次 ] [ ⚠️ 自我修复: 1 次 ]         │
├─────────────────────────────────────────────────────────────────────────────┤
│ 🎯 最终结论 (Final Answer)                                                  │
│ ┌─────────────────────────────────────────────────────────────────────────┐ │
│ │ 经过排查，订单延迟原因为 `t_orders` 表中存在 2 笔处于 `PENDING` 状态的  │ │
│ │ 阻塞事务。已成功通过缓存比对确认用户状态正常，建议执行重试策略。        │ │
│ └─────────────────────────────────────────────────────────────────────────┘ │
├─────────────────────────────────────────────────────────────────────────────┤
│ 📜 决策时间线 (Timeline Detail)                                              │
│                                                                             │
│ ┌─ [Step 1] ──────────────────────────────────────────────────────────────┐ │
│ │ 💭 思维过程 (Thought):                                                  │ │
│ │   "首先需要检查订单主库中是否存在未处理的积压订单，我将执行 SQL 查询。" │ │
│ │ 🛠️ 工具调用: query_db (`db:query`)                                      │ │
│ │   ▶ 底层请求 Payload:                                                   │ │
│ │     { "sql": "SELECT * FROM t_order WHERE status = 'PENDING' LIMIT 5;" }│ │
│ │   ❌ 底层响应 (Error / 耗时 32ms):                                      │ │
│ │     Error 1146: Table 'order_center.t_order' doesn't exist              │ │
│ └─────────────────────────────────────────────────────────────────────────┘ │
│                                                                             │
│ ┌─ [Step 2 - ⚠️ Self-Correction 智能自我修复] ────────────────────────────┐ │
│ │ 💭 思维过程 (Thought):                                                  │ │
│ │   "上一步提示表 `t_order` 不存在。根据数据库命名规范，表名应为复数      │ │
│ │    `t_orders`。我将修正 SQL 语句后重新发起查询。"                       │ │
│ │ 🛠️ 工具调用: query_db (`db:query`)                                      │ │
│ │   ▶ 底层请求 Payload:                                                   │ │
│ │     { "sql": "SELECT * FROM t_orders WHERE status = 'PENDING' LIMIT 5;"}│ │
│ │   ✅ 底层响应 (Success / 耗时 48ms):                                    │ │
│ │     { "rows": [{ "order_id": "ORD-1001", "status": "PENDING" }], ... }  │ │
│ └─────────────────────────────────────────────────────────────────────────┘ │
│                                                                             │
│ ┌─ [Step 3] ──────────────────────────────────────────────────────────────┐ │
│ │ 💭 思维过程 (Thought):                                                  │ │
│ │   "查询成功获取到 2 条积压订单数据，目标达成，开始组织最终排障结论。"   │ │
│ │ 🏁 产出最终答案 (Final Answer Generated / 耗时 820ms)                    │ │
│ └─────────────────────────────────────────────────────────────────────────┘ │
├─────────────────────────────────────────────────────────────────────────────┤
│ [ 📋 复制完整 Raw JSON 链路数据 ]                       [ 💾 导出 Markdown ]│
└─────────────────────────────────────────────────────────────────────────────┘
```

---

## 6. CLI 输出规范与集成测试用例 (CLI Output & Verification)

### 6.1 CLI 紧凑 ASCII 树状日志输出
在 `mpe run flow.mpf` 纯命令行模式下，Agent 节点通过标准错误流输出层级清晰、富有表现力的 ASCII 树状进度：

```
[INFO] Executing node: agent_diagnose (agent:react)
[AGENT:START] Goal: "排查订单延迟并确认阻塞原因"
├── 🔄 [Round 1/10] Thinking...
│   ├── 💭 Thought: 需要查询订单主库未结订单数据
│   ├── 🛠️  Call Tool: query_db (node_type: db:query)
│   │   ├── Payload: {"sql": "SELECT * FROM t_order LIMIT 5"}
│   │   └── ❌ Error: Table 'order_center.t_order' doesn't exist (32ms)
├── 🔄 [Round 2/10] ⚠️ Self-Correcting...
│   ├── 💭 Thought: 修正表名为 t_orders 并重试查询
│   ├── 🛠️  Call Tool: query_db (node_type: db:query)
│   │   ├── Payload: {"sql": "SELECT * FROM t_orders LIMIT 5"}
│   │   └── ✅ Success: 2 rows returned (48ms)
└── 🏁 [Round 3/10] Final Answer Converged (Success: true, Tokens: 1842, Duration: 3.42s)
[INFO] Node agent_diagnose completed -> routing to 'true' port
```

### 6.2 单元与端到端集成测试策略

#### 6.2.1 Mock LLM Server (基于 Axum / SSE)
在测试中启动本地轻量 Mock HTTP 服务，模拟 LLM 接口输出标准 OpenAI / DeepSeek SSE 流：
1. **测试用例 1：一次性直接收敛**（无 Tool Call，直接产出结论）。
2. **测试用例 2：标准 Tool 调用与多轮迭代**（LLM 产出 ToolCall ➔ Host 返回结果 ➔ LLM 收敛）。
3. **测试用例 3：自我修复测试**（首次 ToolCall 故意返回数据库错误，验证 Agent 第二轮自主修正 SQL 语句）。
4. **测试用例 4：安全护栏拦截测试**（只读模式下拦截大模型尝试发起的 `DELETE FROM t_orders` 语句）。
5. **测试用例 5：超限终止测试**（模型陷入死循环，验证在达到 `max_iterations = 3` 时平稳收敛至 `false` 分支）。

#### 6.2.2 集成测试示例代码 (`tests/agent_react_test.rs`)
```rust
#[tokio::test]
async fn test_agent_self_correction_flow() {
    // 1. 启动 Mock LLM 驱动自我修复序列
    let mock_server = MockLlmServer::builder()
        .round_1_response_tool_call("query_db", json!({"sql": "SELECT * FROM wrong_table"}))
        .round_2_response_tool_call("query_db", json!({"sql": "SELECT * FROM right_table"}))
        .round_3_response_final_answer("Query succeeded with correct table.")
        .start().await;

    // 2. 构造包含 agent:react 与 mock db:query 的测试流程
    let flow = TestFlowBuilder::new()
        .add_node("agent_node", "agent:react", json!({
            "llm": {
                "provider": "openai",
                "model": "mock-model",
                "api_key": "mock-key",
                "base_url": mock_server.url()
            },
            "system_prompt": "You are a test agent.",
            "user_prompt": "Query the table.",
            "tools": [{
                "id": "query_db",
                "name": "Query Database",
                "description": "Execute SQL query",
                "tool_type": "standalone_action",
                "target_node_type": "db:query",
                "fixed_config": { "connection_uuid": "test-db" },
                "dynamic_schema": {
                    "type": "object",
                    "properties": { "sql": { "type": "string" } },
                    "required": ["sql"]
                }
            }]
        }))
        .build();

    // 3. 执行流程
    let result = FlowExecutor::execute_flow(&flow).await.expect("Flow execution failed");
    
    // 4. 验证自我修复断言
    let agent_output: AgentReactOutput = result.get_node_output("agent_node");
    assert!(agent_output.success);
    assert_eq!(agent_output.iterations, 3);
    assert_eq!(agent_output.self_corrections_count, 1);
    assert_eq!(agent_output.tool_call_count, 2);
    assert!(agent_output.final_answer.contains("Query succeeded"));
}
```

---

## 7. 与宿主 AI 运行时的关系

`agent:react` 与 `llm:*` 是**运行期节点**（插件独立仓库），不是桌面 Copilot。
宿主侧的 Copilot 与 `mpe ai` 共用 `flow-engine-ai` 的单一 ReAct 循环和工具目录；
四个 AI 入口的职责、验证契约与扩展规则见
[`docs/ai-architecture.md`](./ai-architecture.md)。
