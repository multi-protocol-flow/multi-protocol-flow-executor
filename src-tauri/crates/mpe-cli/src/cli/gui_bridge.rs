//! CLI 与 GUI 本地实例通信桥梁
//!
//! 实例探测与 loopback HTTP 客户端已下沉到 `flow_engine::gui_bridge`（CLI/MCP/宿主共用）；
//! 本模块只保留 CLI 特有逻辑：启动 GUI 进程、投递命令（未运行 GUI 时等待就绪后投递）。

use crate::cli::CliError;
use std::path::Path;
use std::time::{Duration, Instant};

pub use flow_engine::gui_bridge::{
    find_running_gui, get_gui_instance_path, GuiInstanceInfo,
};

/// 向正在运行的 GUI 实例发送控制指令
pub async fn send_gui_command(
    info: &GuiInstanceInfo,
    endpoint: &str,
    body: &serde_json::Value,
) -> Result<(), CliError> {
    flow_engine::gui_bridge::send_post_json(info, endpoint, body, Duration::from_secs(5))
        .await
        .map(|_| ())
        .map_err(CliError::execution)
}

/// 判断可执行文件是否纯 CLI 二进制（无 GUI 入口，不能以无参方式拉起桌面应用）
pub(crate) fn is_standalone_cli_exe(path: &Path) -> bool {
    path.file_stem().and_then(|s| s.to_str()) == Some("mpe-cli")
}

/// 在未检测到 GUI 实例时，拉起桌面应用主程序
pub fn launch_gui() -> Result<(), CliError> {
    let current_exe = std::env::current_exe()
        .map_err(|e| CliError::execution(format!("Failed to determine executable path: {e}")))?;

    if is_standalone_cli_exe(&current_exe) {
        return Err(CliError::Config(
            "Cannot launch MPE GUI from mpe-cli. Start the MPE desktop app, then rerun this command."
                .into(),
        ));
    }

    std::process::Command::new(current_exe)
        .spawn()
        .map_err(|e| CliError::execution(format!("Failed to launch MPE GUI application: {e}")))?;

    Ok(())
}

/// 检测运行中的 GUI；未运行时拉起桌面程序并轮询等待（最多 15s），就绪后投递命令
pub async fn send_or_launch(endpoint: &str, body: &serde_json::Value) -> Result<(), CliError> {
    if let Some(info) = find_running_gui().await {
        return send_gui_command(&info, endpoint, body).await;
    }

    launch_gui()?;

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(info) = find_running_gui().await {
            return send_gui_command(&info, endpoint, body).await;
        }
        if Instant::now() >= deadline {
            return Err(CliError::InfraTimeout(
                "Timed out after 15s waiting for the MPE GUI to start; command was not delivered"
                    .into(),
            ));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn test_gui_instance_info_serde() {
        let info = GuiInstanceInfo {
            pid: 12345,
            port: 54321,
            auth_token: "test-token-uuid".to_string(),
            version: "0.1.0".to_string(),
        };

        let json_str = serde_json::to_string(&info).expect("serialize");
        let deserialized: GuiInstanceInfo =
            serde_json::from_str(&json_str).expect("deserialize");
        assert_eq!(info, deserialized);
    }

    #[test]
    fn test_get_gui_instance_path() {
        let path = get_gui_instance_path();
        assert!(path.to_string_lossy().ends_with("gui-instance.json"));
    }

    #[test]
    fn test_is_standalone_cli_exe() {
        assert!(is_standalone_cli_exe(Path::new("/usr/bin/mpe-cli")));
        assert!(is_standalone_cli_exe(Path::new("mpe-cli.exe")));
        assert!(!is_standalone_cli_exe(Path::new("/usr/bin/mpe")));
        assert!(!is_standalone_cli_exe(Path::new("mpe.exe")));
    }

    #[tokio::test]
    async fn test_send_gui_command_mock_server() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind failed");
        let port = listener.local_addr().expect("addr").port();
        let token = "secret-token-123".to_string();
        let expected_token = token.clone();

        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                if let Ok(n) = socket.read(&mut buf).await {
                    let req = String::from_utf8_lossy(&buf[..n]);
                    if req.contains(&format!("Bearer {}", expected_token)) {
                        let resp =
                            b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\n\r\n{\"status\":\"ok\"}";
                        let _ = socket.write_all(resp).await;
                    }
                }
            }
        });

        let info = GuiInstanceInfo {
            pid: std::process::id(),
            port,
            auth_token: token,
            version: "0.1.0".to_string(),
        };

        let res =
            send_gui_command(&info, "/open", &serde_json::json!({ "path": "/test/path" })).await;
        assert!(res.is_ok());
    }
}
