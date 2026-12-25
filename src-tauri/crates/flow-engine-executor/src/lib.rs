//! Flow Engine Executor 子 crate
//!
//! 主执行器、流程编排、调试模式、压力测试、业务命令定义。

/// 命令定义，提供 CLI 和 IPC 层的输入输出类型
pub mod command;
pub mod commands;
/// 条件分支节点执行器，根据表达式求值选择执行路径
pub mod conditional_executor;
/// CSV 解析模块，支持多编码流式解析
pub mod csv_parser;
/// 数据驱动执行模块，逐行读取 CSV 注入 runtime_variables 执行流程
pub mod dataset_executor;
pub mod debug;
pub mod debug_event_adapter;
/// 默认节点注册表，注册全部 14 个内置插件
pub mod default_registry;
/// 延时节点执行器（可中断等待）
pub mod delay_executor;
/// 入口节点执行器，处理流程起始节点
pub mod entry_executor;
/// 主执行器，驱动流程节点的遍历与执行
pub mod executor;
/// evalexpr 表达式求值（conditional 分支与 loop until 共用）
pub mod expression;
/// Ingress 流程级 Mock 监听服务模块
pub mod ingress;
/// 循环节点执行器（内联 body 迭代、预算/退避/报告裁剪）
pub mod loop_executor;
/// 循环运行时作用域（迭代预算与嵌套层数）
pub mod loop_scope;
/// 条件分支节点插件
pub mod plugin_conditional;
/// 延时节点插件
pub mod plugin_delay;
/// 结束节点插件
pub mod plugin_end;
/// 入口节点插件
pub mod plugin_entry;
/// 循环节点插件
pub mod plugin_loop;
/// 代理设置节点插件
pub mod plugin_proxy;
/// 子流程节点插件
pub mod plugin_sub_flow;
/// 变量提取节点插件
pub mod plugin_variable_extractor;
/// 协议 provider 构造（DRY: 共享给 executor 和 debug executor）
pub mod provider_builder;
/// 报告导出模块，提供 Markdown 与自包含 HTML 报告生成
pub mod report_export;
/// 文件存储模块，管理流程文件的读写与持久化
pub mod storage;
/// 工作区注册表：按项目隔离的目录配置
pub mod workspace_registry;
/// 压力测试模块，支持并发执行与性能指标采集
pub mod stress_test;
/// 子流程节点执行器
pub mod sub_flow_executor;
/// 流程子图执行器（Setup/Teardown 阶段）
pub mod subgraph_runner;
/// Tool Bridge 本地回环调度服务模块
pub mod tool_bridge;
/// 流程验证器，检查流程结构与配置的完整性
pub mod validator;
/// 变量提取节点执行器
pub mod variable_extractor_executor;
pub use tool_bridge::{ToolBridgeHandle, ToolBridgeServer};

// ============================================================================
// 协议 crate 公共 re-export（供 facade 层条件转发）
// ============================================================================
#[cfg(feature = "protocol-assertion")]
pub use flow_engine_assertion;
#[cfg(feature = "local-exec")]
pub use flow_engine_exec;
#[cfg(feature = "protocol-graphql")]
pub use flow_engine_graphql;
#[cfg(feature = "protocol-http")]
pub use flow_engine_http;
#[cfg(feature = "protocol-script")]
pub use flow_engine_script;
#[cfg(feature = "protocol-sse")]
pub use flow_engine_sse;
#[cfg(feature = "protocol-tcp")]
pub use flow_engine_tcp;
#[cfg(feature = "protocol-ws")]
pub use flow_engine_ws;
