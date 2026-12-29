use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::RwLock;
use tracing::{info, warn};

#[derive(Debug, Default, Clone)]
pub struct TunnelState {
    pub enabled: bool,
    pub public_mcp_url: Option<String>,
    pub connected: bool,
    pub last_error: Option<String>,
}

/// Process-isolated Cloudflare Quick Tunnel supervisor.
/// Clears proxy env vars ONLY for the child cloudflared process (`NO_PROXY=*`, `GODEBUG=netdns=go`)
/// so V2Ray / Clash system proxies and TUN adapters are never touched.
pub fn spawn_tunnel_supervisor(
    local_url: String,
    data_dir: PathBuf,
    bearer_token: Option<String>,
) -> Arc<RwLock<TunnelState>> {
    let state = Arc::new(RwLock::new(TunnelState {
        enabled: true,
        ..Default::default()
    }));
    let state_bg = state.clone();

    tokio::spawn(async move {
        let cf_exe = find_cloudflared();
        let Some(cf_exe) = cf_exe else {
            state_bg.write().await.last_error =
                Some("cloudflared executable not found in PATH or Program Files".to_string());
            warn!("cloudflared not found; tunnel disabled");
            return;
        };

        loop {
            let mut cmd = Command::new(&cf_exe);
            cmd.args([
                "tunnel",
                "--url",
                &local_url,
                "--no-autoupdate",
                "--protocol",
                "http2",
                "--edge-ip-version",
                "4",
            ])
            .env_remove("HTTP_PROXY")
            .env_remove("HTTPS_PROXY")
            .env_remove("ALL_PROXY")
            .env_remove("http_proxy")
            .env_remove("https_proxy")
            .env_remove("all_proxy")
            .env("NO_PROXY", "*")
            .env("no_proxy", "*")
            .env("GODEBUG", "netdns=go")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

            #[cfg(windows)]
            {
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }

            match cmd.spawn() {
                Ok(mut child) => {
                    if let Some(stderr) = child.stderr.take() {
                        let mut lines = BufReader::new(stderr).lines();
                        while let Ok(Some(line)) = lines.next_line().await {
                            if let Some(url) = extract_trycloudflare_url(&line) {
                                let mcp_url = format!("{url}/mcp");
                                info!(url = %mcp_url, "cloudflare quick tunnel URL assigned");
                                {
                                    let mut st = state_bg.write().await;
                                    st.public_mcp_url = Some(mcp_url.clone());
                                    st.last_error = None;
                                }
                                let _ = std::fs::create_dir_all(&data_dir);
                                let _ = std::fs::write(
                                    data_dir.join("current-tunnel-url.txt"),
                                    format!("{mcp_url}\n"),
                                );
                                if let Some(ref tok) = bearer_token {
                                    let cfg_json = serde_json::json!({
                                        "mcpServers": {
                                            "mcp-web-bridge-remote": {
                                                "url": mcp_url,
                                                "headers": { "Authorization": format!("Bearer {tok}") }
                                            }
                                        }
                                    });
                                    let _ = std::fs::write(
                                        data_dir.join("remote-mcp-config.json"),
                                        serde_json::to_string_pretty(&cfg_json).unwrap_or_default(),
                                    );
                                }
                            }
                            if line.contains("Registered tunnel connection") {
                                state_bg.write().await.connected = true;
                            }
                        }
                    }
                    let _ = child.wait().await;
                    state_bg.write().await.connected = false;
                }
                Err(e) => {
                    state_bg.write().await.last_error = Some(e.to_string());
                    warn!(error = %e, "failed to launch cloudflared");
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        }
    });

    state
}

fn find_cloudflared() -> Option<String> {
    let candidates = [
        r"C:\Program Files (x86)\cloudflared\cloudflared.exe",
        r"C:\Program Files\cloudflared\cloudflared.exe",
        r"D:\Tools\cua-hub\cloudflared.exe",
        "cloudflared",
    ];
    for c in candidates {
        if c == "cloudflared" || std::path::Path::new(c).is_file() {
            return Some(c.to_string());
        }
    }
    None
}

fn extract_trycloudflare_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let rest = &line[start..];
    let end = rest
        .find(|c: char| {
            !(c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == ':' || c == '/')
        })
        .unwrap_or(rest.len());
    let cand = rest[..end].trim_end_matches('/');
    if cand.ends_with(".trycloudflare.com") {
        Some(cand.to_string())
    } else {
        None
    }
}
