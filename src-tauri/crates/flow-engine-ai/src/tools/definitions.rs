//! Tool catalog (single source of truth for both GUI and CLI hosts).

use crate::wire::AiToolDefinition;
use std::sync::OnceLock;

/// Tool catalog mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentToolMode {
    /// GUI mode (all 38 tools).
    Gui,
    /// Headless CLI mode (drops UI-only tools).
    Cli,
}

const CATALOG_JSON: &str = include_str!("catalog.json");

fn all_definitions() -> &'static Vec<AiToolDefinition> {
    static CATALOG: OnceLock<Vec<AiToolDefinition>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        serde_json::from_str::<Vec<AiToolDefinition>>(CATALOG_JSON).unwrap_or_default()
    })
}

/// Return the tool definitions for the given mode.
pub fn tool_definitions(mode: AgentToolMode) -> Vec<AiToolDefinition> {
    match mode {
        AgentToolMode::Gui => all_definitions().clone(),
        AgentToolMode::Cli => all_definitions()
            .iter()
            .filter(|d| d.function.name != "update_theme_or_locale")
            .cloned()
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gui_catalog_has_38_tools() {
        let defs = tool_definitions(AgentToolMode::Gui);
        assert_eq!(defs.len(), 38);
        for d in &defs {
            assert_eq!(d.r#type, "function");
            assert_eq!(d.function.parameters["type"], "object");
        }
    }

    #[test]
    fn catalog_contains_expected_tool_names() {
        let names: Vec<String> = tool_definitions(AgentToolMode::Gui)
            .into_iter()
            .map(|d| d.function.name)
            .collect();
        for expected in [
            "add_node",
            "update_node_config",
            "batch_create_pipeline",
            "diagnose_flow_errors",
            "run_flow",
            "run_terminal_command",
            "ask_user",
            "list_plugins",
            "install_marketplace_plugin",
            "inspect_api_spec",
            "set_flow_variable",
            "remove_flow_variable",
        ] {
            assert!(names.iter().any(|n| n == expected), "missing {expected}");
        }
    }

    #[test]
    fn cli_catalog_drops_theme_tool() {
        let defs = tool_definitions(AgentToolMode::Cli);
        assert_eq!(defs.len(), 37);
        assert!(defs.iter().all(|d| d.function.name != "update_theme_or_locale"));
    }
}
