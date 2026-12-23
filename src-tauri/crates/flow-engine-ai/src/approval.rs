//! Risk classification for AI tools (ported from `terminalTools.ts` and
//! `toolDispatcher.ts`).

/// Whether the command is in the read-only auto-approval allowlist.
pub fn is_safe_terminal_command(command: &str) -> bool {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return false;
    }

    if has_shell_metachars(trimmed) {
        let without_pipe: String = trimmed.chars().filter(|c| *c != '|').collect();
        if has_shell_metachars(&without_pipe) {
            return false;
        }
    }

    if trimmed.contains('|') {
        let stages: Vec<&str> = trimmed.split('|').map(|s| s.trim()).collect();
        if stages.iter().any(|s| s.is_empty()) {
            return false;
        }
        if !is_safe_single_terminal_command(stages[0]) {
            return false;
        }
        for stage in stages.iter().skip(1) {
            let first = stage.split_whitespace().next().unwrap_or("").to_lowercase();
            if !is_safe_pipe_filter(&first) {
                return false;
            }
        }
        return true;
    }

    is_safe_single_terminal_command(trimmed)
}

fn has_shell_metachars(s: &str) -> bool {
    s.chars()
        .any(|c| c.is_control() || matches!(c, '>' | '<' | '&' | ';' | '`' | '$' | '(' | ')'))
}

fn is_safe_pipe_filter(cmd: &str) -> bool {
    matches!(
        cmd,
        "grep"
            | "egrep"
            | "fgrep"
            | "head"
            | "tail"
            | "findstr"
            | "select-string"
            | "jq"
            | "sort"
            | "uniq"
            | "wc"
            | "less"
            | "more"
            | "awk"
            | "cut"
            | "tr"
    )
}

fn is_dangerous_base_cmd(cmd: &str) -> bool {
    matches!(
        cmd,
        "rm"
            | "del"
            | "erase"
            | "rmdir"
            | "remove-item"
            | "ri"
            | "mv"
            | "move"
            | "move-item"
            | "chmod"
            | "chown"
            | "kill"
            | "pkill"
            | "killall"
            | "stop-process"
            | "shutdown"
            | "reboot"
            | "set-content"
            | "add-content"
            | "out-file"
    )
}

fn is_version_query_cmd(cmd: &str) -> bool {
    matches!(
        cmd,
        "node"
            | "npm"
            | "pnpm"
            | "yarn"
            | "bun"
            | "deno"
            | "python"
            | "python3"
            | "pip"
            | "pip3"
            | "cargo"
            | "rustc"
            | "rustup"
            | "go"
            | "java"
            | "javac"
            | "docker"
            | "docker-compose"
            | "git"
            | "curl"
            | "wget"
            | "ping"
    )
}

fn is_read_only_cmd(cmd: &str) -> bool {
    matches!(
        cmd,
        "ls" | "dir"
            | "pwd"
            | "get-location"
            | "get-childitem"
            | "cat"
            | "head"
            | "tail"
            | "type"
            | "get-content"
            | "echo"
            | "whoami"
            | "hostname"
            | "date"
            | "which"
            | "where"
            | "ps"
            | "top"
            | "htop"
            | "tasklist"
            | "get-process"
            | "get-service"
            | "netstat"
            | "lsof"
            | "ss"
            | "uptime"
            | "free"
            | "df"
            | "du"
            | "env"
            | "printenv"
            | "find"
            | "fd"
            | "rg"
            | "grep"
            | "wc"
            | "diff"
            | "test-netconnection"
            | "ping"
            | "traceroute"
            | "tracert"
            | "nslookup"
    )
}

fn is_safe_read_only_args(base_cmd: &str, tokens: &[&str]) -> bool {
    match base_cmd {
        "env" | "printenv" => tokens.len() == 1,
        "find" | "fd" => !tokens.iter().skip(1).any(|t| {
            let lower = t.to_lowercase();
            matches!(
                lower.as_str(),
                "-delete"
                    | "-exec"
                    | "-execdir"
                    | "-ok"
                    | "-okdir"
                    | "-fprint"
                    | "-fprint0"
                    | "-fprintf"
                    | "-fls"
                    | "-x"
                    | "--exec"
                    | "--exec-batch"
            ) || lower.starts_with("-exec")
        }),
        _ => true,
    }
}

fn is_safe_single_terminal_command(cmd_str: &str) -> bool {
    let tokens: Vec<&str> = cmd_str.split_whitespace().collect();
    let Some(first) = tokens.first() else {
        return false;
    };
    let base_cmd = first.to_lowercase();
    if is_dangerous_base_cmd(&base_cmd) {
        return false;
    }

    if is_version_query_cmd(&base_cmd)
        && tokens.len() == 2
        && matches!(
            tokens[1].to_lowercase().as_str(),
            "-v" | "--version" | "-V" | "version"
        )
    {
        // Note: `-V` lowercases to `-v`, handled by `-v` above.
        return true;
    }

    if base_cmd == "git" {
        let Some(sub) = tokens.get(1).map(|s| s.to_lowercase()) else {
            return false;
        };
        match sub.as_str() {
            "status" | "diff" | "log" | "show" | "rev-parse" => return true,
            "branch" => {
                let mutating = tokens.iter().any(|t| {
                    matches!(
                        t.to_lowercase().as_str(),
                        "-d" | "-D" | "-m" | "-M" | "-c" | "-C" | "--delete" | "--move" | "--copy"
                    )
                });
                let positional = tokens.iter().skip(2).any(|t| !t.starts_with('-'));
                return !mutating && !positional;
            }
            "remote" => {
                let action = tokens.get(2).map(|s| s.to_lowercase());
                return matches!(action.as_deref(), None | Some("show") | Some("-v") | Some("--verbose"));
            }
            "tag" => {
                let mutating = tokens.iter().skip(2).any(|t| {
                    let l = t.to_lowercase();
                    !l.starts_with('-') || matches!(l.as_str(), "-d" | "-a" | "-s" | "-f" | "-u" | "--delete")
                });
                return !mutating;
            }
            _ => return false,
        }
    }

    if is_read_only_cmd(&base_cmd) {
        return is_safe_read_only_args(&base_cmd, &tokens);
    }

    if base_cmd == "curl" {
        let has_write_flag = tokens.iter().any(|t| {
            let lower = t.to_lowercase();
            matches!(lower.as_str(), "-x" | "--request")
                || matches!(lower.as_str(), "post" | "put" | "delete" | "patch")
                || matches!(
                    lower.as_str(),
                    "-d" | "--data"
                        | "--data-raw"
                        | "--data-binary"
                        | "--data-urlencode"
                        | "-f"
                        | "--form"
                        | "-o"
                        | "--output"
                        | "-O"
                        | "--remote-name"
                        | "-T"
                        | "--upload-file"
                )
        });
        return !has_write_flag;
    }

    if matches!(base_cmd.as_str(), "npm" | "pnpm" | "yarn" | "bun") {
        let sub = tokens.get(1).map(|s| s.to_lowercase());
        if let Some(sub) = sub {
            if matches!(sub.as_str(), "list" | "ls" | "why" | "outdated" | "test") {
                return true;
            }
            if sub == "run" {
                let target = tokens.get(2).map(|s| s.to_lowercase());
                if let Some(target) = target {
                    if matches!(
                        target.as_str(),
                        "test" | "lint" | "typecheck" | "check"
                    ) {
                        return true;
                    }
                }
            }
        }
        return false;
    }

    if base_cmd == "cargo" {
        let sub = tokens.get(1).map(|s| s.to_lowercase());
        if let Some(sub) = sub {
            if matches!(
                sub.as_str(),
                "tree" | "metadata" | "verify-project" | "check" | "clippy" | "test"
            ) {
                return true;
            }
        }
        return false;
    }

    if base_cmd == "tsc" && tokens.contains(&"--noEmit") {
        return true;
    }
    if matches!(base_cmd.as_str(), "pytest" | "vitest") {
        return true;
    }

    false
}

/// Whether the tool requires user confirmation before execution
/// (`ask_user` is handled by the loop as an interactive wait).
pub fn is_high_risk_tool(tool_name: &str, args: &serde_json::Value) -> bool {
    if tool_name == "run_terminal_command" {
        let command = args.get("command").and_then(|v| v.as_str()).unwrap_or("");
        return !is_safe_terminal_command(command);
    }
    matches!(
        tool_name,
        "delete_nodes" | "clear_canvas" | "install_marketplace_plugin"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn safe_commands_allowlist() {
        assert!(is_safe_terminal_command("git status"));
        assert!(is_safe_terminal_command("git log --oneline | head -5"));
        assert!(is_safe_terminal_command("node -v"));
        assert!(is_safe_terminal_command("npm run test"));
        assert!(is_safe_terminal_command("cargo check"));
        assert!(is_safe_terminal_command("curl -I http://localhost:8080"));
    }

    #[test]
    fn risky_commands_are_not_safe() {
        assert!(!is_safe_terminal_command("rm -rf /"));
        assert!(!is_safe_terminal_command("git branch -D main"));
        assert!(!is_safe_terminal_command("git status; rm -rf ."));
        assert!(!is_safe_terminal_command("git status\nrm -rf ."));
        assert!(!is_safe_terminal_command("git tag v1"));
        assert!(!is_safe_terminal_command("git remote add origin https://x"));
        assert!(!is_safe_terminal_command("env sh -c id"));
        assert!(!is_safe_terminal_command("find . -delete"));
        assert!(!is_safe_terminal_command("find . -exec id +"));
        assert!(!is_safe_terminal_command("curl -o /tmp/x http://x"));
        assert!(!is_safe_terminal_command("curl -X POST http://x"));
        assert!(!is_safe_terminal_command(""));
    }

    #[test]
    fn safe_pipe_and_allowlisted_args() {
        assert!(is_safe_terminal_command("git log --oneline | head -5"));
        assert!(is_safe_terminal_command("find . -name '*.rs'"));
        assert!(is_safe_terminal_command("git remote -v"));
        assert!(is_safe_terminal_command("git tag -l"));
    }

    #[test]
    fn high_risk_classification() {
        assert!(is_high_risk_tool("clear_canvas", &json!({})));
        assert!(is_high_risk_tool("delete_nodes", &json!({})));
        assert!(is_high_risk_tool(
            "install_marketplace_plugin",
            &json!({})
        ));
        assert!(is_high_risk_tool(
            "run_terminal_command",
            &json!({"command": "rm -rf /"})
        ));
        assert!(!is_high_risk_tool(
            "run_terminal_command",
            &json!({"command": "git status"})
        ));
        assert!(!is_high_risk_tool("list_flows", &json!({})));
    }
}
