use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeConfig {
    #[serde(default = "default_host")]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_origins")]
    pub allowed_origins: Vec<String>,
    #[serde(default = "default_max_result_chars")]
    pub max_result_chars: usize,
    #[serde(default)]
    pub bearer_token: Option<String>,
    #[serde(default)]
    pub servers: BTreeMap<String, McpServerConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Optional prefix when running multiple servers; omitted when only one server is enabled.
    #[serde(default)]
    pub tool_prefix: Option<String>,
    #[serde(default = "default_call_timeout_secs")]
    pub timeout_secs: u64,
}

fn default_host() -> String {
    "127.0.0.1".to_string()
}

fn default_port() -> u16 {
    3006
}

fn default_max_result_chars() -> usize {
    32_000
}

fn default_true() -> bool {
    true
}

fn default_call_timeout_secs() -> u64 {
    90
}

pub fn default_origins() -> Vec<String> {
    vec![
        "chrome-extension://*".to_string(),
        "https://gemini.google.com".to_string(),
        "https://aistudio.google.com".to_string(),
        "https://chatgpt.com".to_string(),
        "https://claude.ai".to_string(),
        "http://127.0.0.1:*".to_string(),
        "http://localhost:*".to_string(),
    ]
}

impl Default for BridgeConfig {
    fn default() -> Self {
        Self {
            host: default_host(),
            port: default_port(),
            allowed_origins: default_origins(),
            max_result_chars: default_max_result_chars(),
            bearer_token: None,
            servers: BTreeMap::new(),
        }
    }
}

impl BridgeConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read config file {}", path.display()))?;
        let cfg: Self = serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse JSON config {}", path.display()))?;
        Ok(cfg)
    }

    pub fn origin_allowed(&self, origin: &str) -> bool {
        let o = origin.trim();
        if o.is_empty() {
            return false;
        }
        self.allowed_origins.iter().any(|pat| {
            let p = pat.trim();
            if p == "*" {
                return true;
            }
            if let Some(prefix) = p.strip_suffix('*') {
                o.starts_with(prefix)
            } else {
                o.eq_ignore_ascii_case(p)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_matching_allows_extensions_and_blocks_arbitrary_sites() {
        let cfg = BridgeConfig::default();
        assert!(cfg.origin_allowed("chrome-extension://abcdefghijklmnop"));
        assert!(cfg.origin_allowed("https://gemini.google.com"));
        assert!(cfg.origin_allowed("http://127.0.0.1:3006"));
        assert!(!cfg.origin_allowed("https://evil.example.com"));
        assert!(!cfg.origin_allowed("http://evil.com?chrome-extension://x"));
    }
}
