# AI Runtime Architecture

> **Status:** Implemented
> **Scope:** Copilot (GUI), headless `mpe ai`, runtime agent/LLM nodes (`agent:react`, `llm:*`) and MCP server/client
> **Single host runtime crate:** `src-tauri/crates/flow-engine-ai`

MPE has exactly **one** AI runtime loop and **one** tool catalog. All editing-time
AI surfaces are thin bridges over that Rust runtime; model HTTP/SSE transport no
longer lives in TypeScript.

## 1. Four entry points and their responsibilities

| Entry point | Phase | Where it runs | Responsibility |
|---|---|---|---|
| **Copilot (GUI)** | Editing time | Desktop app (Tauri) | Natural-language flow authoring, validation/execution loop, approval cards, `ask_user`, workspace inspection. Events stream over a Tauri `Channel<AiAgentEvent>`; GUI executes tools through the existing frontend handlers. |
| **`mpe ai` (CLI)** | Editing time | Host binary (headless) | Same ReAct runtime without a GUI. Default is headless execution; `--gui` forwards the prompt to a running desktop app. Tools execute through the Rust `HostToolContext`. |
| **`agent:react` / `llm:*` nodes** | Run time | Independent plugin repositories (`plugins/agent`, `plugins/llm`) | In-flow LLM/agent steps inside a workflow. They keep their own node-local client and loop; they are not the Copilot. The `agent:react` sidecar calls back into the host through the authenticated `ToolBridge` HTTP endpoint. |
| **MCP server / client** | Interop | Host (`flow-engine/src/mcp_server`) + MCP plugins/tools | Publishes flows as MCP tools to external agents (server) and lets flows call external MCP servers (client/plugin). MCP tool execution runs the shared validation gate before spawning a flow. |

## 2. Single loop, single catalog

- ReAct loop: `flow-engine-ai/src/loop_.rs` (`spawn_agent_run`) — used by both
  `src-tauri/src/ai_commands.rs` (GUI) and `mpe-cli/src/cli/ai.rs` (CLI).
- Provider client + SSE parser: `flow-engine-ai/src/provider.rs`. No TypeScript
  model loop or provider transport remains in the frontend.
- Tool catalog: `flow-engine-ai/src/tools/catalog.json` +
  `tools/definitions.rs`. GUI mode exposes all 36 tools; CLI mode drops the
  GUI-only `update_theme_or_locale` (35 tools).
- Execution backends are mode-specific while tool results keep the same JSON
  contract:
  - **GUI**: `src/services/ai/toolDispatcher.ts` dispatches to handlers in
    `src/services/ai/tools/*.ts` against the live stores. The host loop emits
    `executionRequest`; the store calls the handler and returns the result via
    `ai_agent_tool_result` with the latest active-state summary (`uiContext`).
  - **CLI**: `flow-engine-ai/src/tools/host_backend.rs` (`HostToolContext`)
    implements the same tools directly in Rust (flow storage, validator,
    executor, environment files, plugin manager, workspace analysis, shell gate).
- Frontend/TS and Rust message shapes are aligned in
  `src/types/ai.ts` and `flow-engine-ai/src/wire.rs` (camelCase protocol,
  `tool_calls`/`tool_call_id` snake_case where the existing UI message shape uses
  them).

## 3. Verification contract

- `validate_flow` is the structural validation entry point.
- A flow is only considered verified when the tool result reports
  `verification.status === 'passed'` (or `run_flow` reports `status === 'success'`).
  `invalid` and `failed` results are **not** completion.
- `batch_create_pipeline` defaults to `auto_run: true`; on validation failure it
  returns `verification.status === 'invalid'` and does not execute.
- Host exits apply the same gate before executing:
  - `mpe run` validates with `FlowValidator::validate_with_registry` before
    resolving variables.
  - MCP `execute_flow_tool` validates before spawning execution.
  - `mpe ai` `run_flow` / `batch_create_pipeline` share the same validation and
    verification tracking; `--require-verified` turns a non-passing verification
    into a non-zero CLI error.
- The ReAct loop tracks `verification` from `run_flow` and
  `batch_create_pipeline` results and reports the latest snapshot on
  `RunFinished`.

## 4. Approvals and trust

- High-risk tools: `delete_nodes`, `clear_canvas`,
  `install_marketplace_plugin`, and any `run_terminal_command` whose command is
  not in the read-only allowlist (`approval.rs`, ported from the former TS
  allowlist).
- `ask_user` always waits for explicit user input, even in Full Trust mode.
- GUI: high-risk calls emit `ApprovalRequest`; the store renders a localized
  confirmation card (`buildActionDescription`) and returns the decision via
  `ai_agent_resolve`. The permission (`!`) selector in the composer input
  footer switches between Request approval and Full access
  (`alwaysTrustHighRisk`, also configurable in AI settings), persisted in
  localStorage and synced to the host (`SetTrust`).
- CLI: `ask_user` prompts stdin when it is a TTY (otherwise rejected); high-risk
  tools are rejected unless `--yes` is passed; `run_terminal_command` is further
  gated by `--allow-exec`, `--allow-shell`, and `--allow-exec-cmd`.
- `Steer` rejects pending approvals and aborts the current model turn; `Stop`
  rejects pending actions, unblocks tool waiters, fills missing tool results
  with `cancelled: true`, and finalizes the streaming assistant.

## 5. Provider configuration

- **GUI**: provider entries in the desktop settings store (`settings.bin`),
  selected by `activeAiProviderId`. `ai_test_connection` / `ai_fetch_models` /
  `ai_compact` are thin host wrappers.
- **CLI**: precedence (highest first):
  1. command-line flags (`--base-url`, `--api-key`, `--model`, `--max-iterations`)
  2. environment variables (`MPE_AI_BASE_URL`, `MPE_AI_API_KEY`,
     `MPE_AI_MODEL`, `MPE_AI_TEMPERATURE`, `MPE_AI_MAX_TOKENS`,
     `MPE_AI_MAX_ITERATIONS`)
  3. `config.toml` `[ai]` section (`base_url`, `api_key`, `model`,
     `temperature`, `max_tokens`, `max_iterations`)
- Missing base URL or model returns `InvalidArgs` with guidance. API keys are
  never logged (only `has_key`).

## 6. Extension rules

1. New AI-editing capability: add the tool schema to the single host catalog
   (`tools/catalog.json` + `tools/definitions.rs`) and implement it in **both**
   backends (GUI frontend handler and `HostToolContext`). Do not add a second
   model loop or another provider client.
2. New runtime node capability (`agent:react`, `llm:*`) belongs in the plugin
   repository, not in the host Copilot runtime; document its position here.
3. Provider wire changes go through `flow-engine-ai/src/provider.rs` and
   `wire.rs`; keep `src/types/ai.ts` and `src/services/ai/hostAgent.ts` in sync.
4. Any host exit that executes a flow must call the shared validation gate
   first.
