# MPE 文档索引

> 最后核对：2026-12-23，以当前工作树代码实现为准。`docs/` 是唯一文档根目录。

## 状态约定

- **当前规范**：与实现同步，是该主题的事实来源。
- **已实现说明**：记录已落地设计；历史细节以代码为准。
- **历史需求/设计**：保留背景与决策记录，`docs/feature/` 下的状态字段已按当前实现重新标注。
- **规划/路线图**：尚未逐项实现，不作为当前设计依据。

## 当前实现的事实来源

| 主题 | 权威位置 |
|---|---|
| 项目与分层约定 | `AGENTS.md`、`src-tauri/crates/AGENTS.md` |
| 节点类型与配置 | `src-tauri/crates/flow-engine-core/src/node_config.rs`、`src/types/node.ts` |
| 执行器与生命周期 | `src-tauri/crates/flow-engine-executor/src/`（Setup/Main/Teardown、`on_error`、循环/延时等） |
| 报告结构 | `src-tauri/crates/flow-engine-core/src/report.rs` |
| 插件 wire 协议 | [`plugin-protocol.md`](./plugin-protocol.md) |
| 脚本节点 API | [`script-node.md`](./script-node.md) |

## 1. 架构与执行引擎

| 文档 | 当前状态 | 说明 |
|---|---|---|
| [`executor_architecture.md`](./executor_architecture.md) | 历史 v2.0，待同步 | 未覆盖 Setup/Main/Teardown、`on_error`、插件/循环/延时、调试/压测/数据集等当前实现 |
| [`node_structure.md`](./node_structure.md) | 历史 v2.0，部分字段待同步 | 当前类型以 `node_config.rs` / `types/node.ts` 为准 |
| [`report_structure.md`](./report_structure.md) | 历史 v2.0，待同步 | 当前报告新增阶段、`resolved_config`、`variable_changes`、`plugin_data`、`ws_streams` 等 |
| [`executor/`](./executor/) | 历史 v2.0 详细设计 | 分模块设计稿，与当前执行器实现存在差距 |

## 2. 节点与功能规范

| 文档 | 当前状态 | 说明 |
|---|---|---|
| [`flow-loop.md`](./flow-loop.md) | 已实现 | `flow:loop` 已注册并执行；`flow:break` / `flow:continue`（P2）未实现 |
| [`flow-delay.md`](./flow-delay.md) | 已实现 | `flow:delay` 已注册并执行 |
| [`script-node.md`](./script-node.md) | 当前 API 参考 | 与 `flow-engine-script` 当前 `fn.*` API 对齐 |
| [`local-exec.md`](./local-exec.md) | 已实现 | `local:exec` / `local:sysinfo` |
| [`media-preview.md`](./media-preview.md) | 已实现 | 已知缺口见文内 §10 |
| [`req-single-node-test.md`](./req-single-node-test.md) | 已实现 | CLI `mpe run node` + 节点“测试此节点”；多节点链式与 UDP 不在范围 |
| [`feature/`](./feature/) | 历史需求/设计归档 | 多数已落地；原文件状态字段已更新，详细对照见下方 |

### `docs/feature/` 对照

| 文档 | 当前状态 |
|---|---|
| [`assertion-node.md`](./feature/assertion-node.md) | 已实现 |
| [`console-output.md`](./feature/console-output.md) | 已实现 |
| [`database-node.md`](./feature/database-node.md) | 已被 [`db-plugin.md`](./db-plugin.md) 取代（宿主内置 db 已插件化移除） |
| [`debug-mode.md`](./feature/debug-mode.md) | 已实现 |
| [`debug-mode-ui-design.md`](./feature/debug-mode-ui-design.md) | 已实现（历史 UI 设计稿） |
| [`http-body-types-enhancement.md`](./feature/http-body-types-enhancement.md) | 已实现 |
| [`http-body-types-enhancement-supplement.md`](./feature/http-body-types-enhancement-supplement.md) | 已实现 |
| [`node-report-input-data-redesign.md`](./feature/node-report-input-data-redesign.md) | 已实现（部分后续优化未做） |
| [`report-system-enhancement.md`](./feature/report-system-enhancement.md) | 已实现 |
| [`script-node-design.md`](./feature/script-node-design.md) | 已实现核心；Runtime 池化/字节码缓存等可选优化未实现 |
| [`stress-test-mode.md`](./feature/stress-test-mode.md) | 已实现 |
| [`undo-redo-design.md`](./feature/undo-redo-design.md) | 已实现（实际采用快照栈，当前上限 10 步） |
| [`variable-system-redesign.md`](./feature/variable-system-redesign.md) | 已实现 |
| [`websocket-connect-redesign.md`](./feature/websocket-connect-redesign.md) | 已实现 |
| [`websocket-protocol.md`](./feature/websocket-protocol.md) | 已实现（含二进制消息与 subprotocol；独立监控面板未见） |
| [`websocket-sendwait-redesign.md`](./feature/websocket-sendwait-redesign.md) | 已实现 |
| [`ws-debug-message-stream.md`](./feature/ws-debug-message-stream.md) | 已实现 |

## 3. 插件体系

| 文档 | 当前状态 | 说明 |
|---|---|---|
| [`plugin-protocol.md`](./plugin-protocol.md) | 当前规范 | 宿主与 sidecar 之间 wire protocol 的事实来源 |
| [`plugin-architecture.md`](./plugin-architecture.md) | 设计/决策稿 v2.1 | 部分 P1/P2 项仍未落地，见下方未实现清单 |
| [`plugin-sdk.md`](./plugin-sdk.md) | 历史宿主侧副本 | SDK/协议文档已迁至独立仓库 `multi-protocol-flow/mpe-plugin-sdk`，以该仓库为准 |
| [`plugin-frontend-theme.md`](./plugin-frontend-theme.md) | 当前契约 | 插件前端 iframe 主题同步 |
| [`plugin-marketplace.md`](./plugin-marketplace.md) | 当前契约 | 插件市场 HTTP 接口 |
| [`plugin-perf.md`](./plugin-perf.md) | 基准记录 | transport pipelining 基准 |
| [`plugin-datasource.md`](./plugin-datasource.md) | 设计稿，P0 已落地 | 官方 eolink / openapi / postman 数据源插件已提供；P1/P2 部分待实现 |
| [`db-plugin.md`](./db-plugin.md) | 已实施 | db 节点插件化 |
| [`grpc-plugin.md`](./grpc-plugin.md) | 已实施 | gRPC 节点插件化 |
| [`agent-plugin.md`](./agent-plugin.md) | 插件规范设计 | 对应 `plugins/agent/`（独立插件仓库） |

## 4. 产品、UX 与工程记录

| 文档 | 当前状态 | 说明 |
|---|---|---|
| [`ux-p0-core-experience.md`](./ux-p0-core-experience.md) | 规划路线图 | 未逐项实现，且包含已移除/未提供协议的旧描述 |
| [`ux-p1-efficiency.md`](./ux-p1-efficiency.md) | 规划路线图 | 同上 |
| [`ux-p2-polish.md`](./ux-p2-polish.md) | 规划路线图 | 同上 |
| [`ux-p3-innovation.md`](./ux-p3-innovation.md) | 规划路线图 | 同上 |
| [`sharing-document.md`](./sharing-document.md) | 项目分享稿 | 非实现规范 |
| [`marketing/mcp-demo-storyboard.md`](./marketing/mcp-demo-storyboard.md) | 视频脚本 | 非实现规范 |
| [`backend-review-fixes.md`](./backend-review-fixes.md) | 历史审查计划 | 2026-07-05 记录；是否已修复需重新核对 |

## 5. 已核对出的未实现 / 待验证项

以下均来自文档，并已对照当前代码；供决定是否保留/排期：

1. **循环控制节点**：`flow:break` / `flow:continue`（`flow-loop.md` 标为 P2）尚未实现；`flow:loop` 执行器注释明确说明当前 `BreakReason` 不含 `break`/`continue`。
2. **脚本节点可选增强**：Runtime 池化、字节码缓存、`fn.util.jwtDecode/jwtSign/jwtVerify`、设计稿里的 `fn.test.define` 未见于实现；当前断言 API 是 `fn.expect`。
3. **媒体预览缺口**：>4MB 二进制媒体不能预览/保存；音频、PDF 未支持；实时推送的 `is_detail_stripped` 未实现。
4. **数据源插件 P1/P2**：Eolink 的 4 项 `[待验证]` 仍需真实数据确认；批量拖拽、`source_ref` 重新同步、系统钥匙串凭据加密、插件自绘 inline 面板、AsyncAPI 适配器尚未在宿主侧落地（OpenAPI / Postman 适配器已有对应插件）。
5. **单节点测试范围**：CLI 单节点与 UI“测试此节点”已实现；多节点链式 `mpe run nodes`、UDP 类型按文档明确不做/不支持。
6. **插件架构规划**：宿主侧未见到 `execute_stream`、heartbeat、热加载；连接池 SDK 属独立 SDK 仓库，本仓库未核对。iframe 前端、插件市场、单节点插件能力已实现。
7. **WebSocket 规划尾项**：`websocket-protocol.md` 列出的“更详细执行日志”“独立连接状态监控面板”未见独立实现；各节点 Viewer 内已有连接状态展示。
8. **`docs/feature/` 清单与路线图**：旧文件里的 `[ ]` 复选框多为 2026-02/03 的历史记录，不代表当前待办；UX P0–P3 是完整规划稿，未逐项核对，不应直接当作当前实现差距清单。
