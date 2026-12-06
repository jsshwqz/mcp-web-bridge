mod config;
mod http_server;
mod mcp_stdio;
mod prompt_compiler;
mod tunnel;
mod ui;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::info;

use crate::config::BridgeConfig;
use crate::http_server::{build_router, AppState};
use crate::mcp_stdio::BridgeHub;
use crate::tunnel::{spawn_tunnel_supervisor, TunnelState};

#[derive(Parser)]
#[command(
    name = "mcp-web-bridge",
    version,
    about = "Lightweight Rust companion gateway bridging local MCP servers (cua-hub, etc.) to Web AI chats over stateful Streamable HTTP."
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the stateful Streamable HTTP MCP gateway
    Serve {
        /// Path to servers.json config file
        #[arg(long, default_value = "data/servers.json")]
        config: PathBuf,
        /// Override listen host (e.g. 127.0.0.1)
        #[arg(long)]
        host: Option<String>,
        /// Override listen port (e.g. 3006)
        #[arg(long)]
        port: Option<u16>,
        /// Optional Bearer token required on /mcp
        #[arg(long, env = "MCP_BRIDGE_TOKEN")]
        token: Option<String>,
        /// Also launch process-isolated Cloudflare quick tunnel (never touches V2Ray/Clash)
        #[arg(long, default_value_t = false)]
        tunnel: bool,
    },
    /// Print compiled Web AI system prompt directly from configured MCP servers
    Prompt {
        #[arg(long, default_value = "data/servers.json")]
        config: PathBuf,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "mcp_web_bridge=info,mcp_child=info".into()),
        )
        .with_target(false)
        .init();

    let cli = Cli::parse();
    match cli.command {
        Commands::Serve {
            config: cfg_path,
            host,
            port,
            token,
            tunnel,
        } => {
            let mut cfg = BridgeConfig::load(&cfg_path)?;
            if let Some(h) = host {
                cfg.host = h;
            }
            if let Some(p) = port {
                cfg.port = p;
            }
            let bearer = token.or_else(|| cfg.bearer_token.clone());
            let bind_host = cfg.host.clone();
            let bind_port = cfg.port;
            let mcp_endpoint = format!("http://{bind_host}:{bind_port}/mcp");

            let hub = BridgeHub::new(cfg);
            hub.start_all().await?;
            let tool_count = hub.list_tools().await.len();
            info!(endpoint = %mcp_endpoint, tools = tool_count, "MCP Web Bridge initialized");

            let data_dir = cfg_path
                .parent()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("data"));

            let tunnel_state = if tunnel {
                spawn_tunnel_supervisor(
                    format!("http://{bind_host}:{bind_port}"),
                    data_dir,
                    bearer.clone(),
                )
            } else {
                Arc::new(RwLock::new(TunnelState::default()))
            };

            let state = AppState {
                hub,
                sessions: Arc::new(RwLock::new(HashMap::new())),
                tunnel: tunnel_state,
                mcp_endpoint: mcp_endpoint.clone(),
                bearer_token: bearer,
            };

            let app = build_router(state);
            let addr: SocketAddr = format!("{bind_host}:{bind_port}")
                .parse()
                .with_context(|| format!("invalid bind address {bind_host}:{bind_port}"))?;
            let listener = tokio::net::TcpListener::bind(addr)
                .await
                .with_context(|| format!("failed to bind {addr}"))?;

            info!("Listening on http://{addr}  (MCP: {mcp_endpoint} | UI: http://{addr}/ui)");
            axum::serve(listener, app)
                .with_graceful_shutdown(shutdown_signal())
                .await?;
            Ok(())
        }
        Commands::Prompt { config: cfg_path } => {
            let cfg = BridgeConfig::load(&cfg_path)?;
            let hub = BridgeHub::new(cfg);
            hub.start_all().await?;
            let tools = hub.list_tools().await;
            println!("{}", prompt_compiler::compile_web_prompt(&tools));
            Ok(())
        }
    }
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    info!("Received Ctrl+C, shutting down gracefully...");
}
