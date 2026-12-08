use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    pub listen: String,
    pub trust_proxy: bool,
    pub allowed_origins: Vec<String>,
    pub max_connections_per_ip: usize,
    pub gateway_name: String,
    pub media: MediaConfig,
    pub network: Vec<NetworkConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            listen: "127.0.0.1:8080".into(),
            trust_proxy: false,
            allowed_origins: Vec::new(),
            max_connections_per_ip: 5,
            gateway_name: "yap".into(),
            media: MediaConfig::default(),
            network: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct MediaConfig {
    pub enabled: bool,
    pub max_bytes: usize,
}

impl Default for MediaConfig {
    fn default() -> Self {
        MediaConfig { enabled: true, max_bytes: 20 * 1024 * 1024 }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct NetworkConfig {
    pub host: String,
    pub ports: Vec<u16>,
    pub tls: bool,
    pub webirc_password: String,
}

impl Config {
    pub fn from_toml(text: &str) -> Result<Config, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }

    pub fn load(path: &str) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        Self::from_toml(&text).map_err(|e| format!("{path}: {e}"))
    }

    /// The allow-listed network for this host (case-insensitive), port and TLS flag.
    pub fn find_network(&self, host: &str, port: u16, tls: bool) -> Option<&NetworkConfig> {
        self.network
            .iter()
            .find(|n| n.host.eq_ignore_ascii_case(host) && n.tls == tls && n.ports.contains(&port))
    }
}
