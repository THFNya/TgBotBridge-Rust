use crate::i18n::{is_en, Lang};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::net::IpAddr;
use std::path::PathBuf;

pub const CONFIG_VERSION: u32 = 2;

#[derive(Clone, Debug)]
pub struct Paths {
    pub root: PathBuf,
}

impl Paths {
    pub fn discover() -> Self {
        if let Ok(p) = std::env::var("TGBOTBRIDGE_HOME") {
            if !p.trim().is_empty() {
                return Self {
                    root: PathBuf::from(p),
                };
            }
        }
        let root = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));
        Self { root }
    }

    pub fn data(&self) -> PathBuf {
        self.root.join("data")
    }
    pub fn logs(&self) -> PathBuf {
        self.data().join("logs")
    }
    pub fn config_file(&self) -> PathBuf {
        self.data().join("config.json")
    }
    pub fn app_log(&self) -> PathBuf {
        self.logs().join("app.log")
    }
    pub fn tgws_log(&self) -> PathBuf {
        self.logs().join("tgws.log")
    }
    pub fn botbridge_log(&self) -> PathBuf {
        self.logs().join("botbridge.log")
    }
    pub fn components_dir(&self) -> PathBuf {
        self.data().join("components")
    }
    pub fn tgws_exe(&self) -> PathBuf {
        self.components_dir().join("tg-ws-proxy.exe")
    }
    pub fn bundled_tgws_exe(&self) -> PathBuf {
        self.root.join("tg-ws-proxy.exe")
    }
    pub fn sessions_dir(&self) -> PathBuf {
        self.data().join("sessions")
    }
    pub fn files_dir(&self) -> PathBuf {
        self.data().join("files")
    }
    pub fn runtime_root(&self) -> PathBuf {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            if !local.trim().is_empty() {
                return PathBuf::from(local).join("TgBotBridgeRust").join("runtime");
            }
        }
        self.data().join("runtime")
    }

    pub fn ensure(&self) -> std::io::Result<()> {
        fs::create_dir_all(self.data())?;
        fs::create_dir_all(self.logs())?;
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub language: String,
    pub autostart: bool,
    pub auto_update: bool,
    pub update_check_hours: u64,
    pub auto_restart: bool,
    pub start_in_tray: bool,
    pub close_to_tray: bool,
    pub confirm_exit: bool,
    pub verbose_log: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            language: "ru".into(),
            autostart: false,
            auto_update: true,
            update_check_hours: 6,
            auto_restart: true,
            start_in_tray: false,
            close_to_tray: true,
            confirm_exit: true,
            verbose_log: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct TgwsConfig {
    pub host: String,
    pub port: u16,
    pub socks_host: String,
    pub socks_port: u16,
    pub secret: String,
    pub dc_ips: String,
    pub buf_kb: u32,
    pub pool_size: u32,
    pub cfproxy: bool,
    pub h2: bool,
    pub cfproxy_domains: String,
    pub cfproxy_worker_domains: String,
    pub no_secure: bool,
    pub fake_tls_domain: String,
    pub force_test_dc: bool,
    pub verbose: bool,
    pub log_max_mb: f32,
}

impl Default for TgwsConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 1443,
            socks_host: "127.0.0.1".into(),
            socks_port: 10801,
            secret: random_secret_hex(),
            dc_ips: "2:149.154.167.220\n4:149.154.167.220".into(),
            buf_kb: 256,
            pool_size: 4,
            cfproxy: true,
            h2: true,
            cfproxy_domains: String::new(),
            cfproxy_worker_domains: String::new(),
            no_secure: false,
            fake_tls_domain: String::new(),
            force_test_dc: false,
            verbose: false,
            log_max_mb: 5.0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct BotBridgeConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub api_id: String,
    pub api_hash: String,
    pub tokens: String,
}

impl Default for BotBridgeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: "0.0.0.0".into(),
            port: 8096,
            api_id: String::new(),
            api_hash: String::new(),
            tokens: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ComponentsConfig {
    pub tgws_version: String,
    pub last_update_check: u64,
}

impl Default for ComponentsConfig {
    fn default() -> Self {
        Self {
            tgws_version: "2.9.1".into(),
            last_update_check: 0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub config_version: u32,
    pub general: GeneralConfig,
    pub tgws: TgwsConfig,
    pub botbridge: BotBridgeConfig,
    pub components: ComponentsConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            config_version: CONFIG_VERSION,
            general: GeneralConfig::default(),
            tgws: TgwsConfig::default(),
            botbridge: BotBridgeConfig::default(),
            components: ComponentsConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn load(paths: &Paths) -> Self {
        let path = paths.config_file();
        match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<AppConfig>(&text) {
                Ok(mut cfg) => {
                    cfg.normalize();
                    cfg
                }
                Err(err) => {
                    let _ = fs::write(paths.data().join("config.json.broken"), &text);
                    crate::log_line(&format!(
                        "Config parse error: {err}. A default config was created."
                    ));
                    Self::default()
                }
            },
            Err(_) => Self::default(),
        }
    }

    pub fn normalize(&mut self) {
        if self.config_version == 0 {
            self.config_version = CONFIG_VERSION;
        }
        if self.tgws.secret.len() != 32
            || !self.tgws.secret.chars().all(|c| c.is_ascii_hexdigit())
        {
            self.tgws.secret = random_secret_hex();
        }
        self.general.language = Lang::from_code(&self.general.language).code().into();
        if self.general.update_check_hours == 0 {
            self.general.update_check_hours = 6;
        }
        if self.tgws.port == 0 {
            self.tgws.port = 1443;
        }
        if self.tgws.socks_port == 0 {
            self.tgws.socks_port = 10801;
        }
        if self.tgws.socks_host.trim().is_empty() {
            self.tgws.socks_host = "127.0.0.1".into();
        }
        if self.tgws.buf_kb < 4 {
            self.tgws.buf_kb = 4;
        }
        if self.botbridge.port == 0 {
            self.botbridge.port = 8096;
        }
        if self.botbridge.host.trim().is_empty() {
            self.botbridge.host = "0.0.0.0".into();
        }
    }

    pub fn save(&self, paths: &Paths) -> std::io::Result<()> {
        fs::create_dir_all(paths.data())?;
        let text = serde_json::to_string_pretty(self)?;
        let tmp = paths.config_file().with_extension("json.tmp");
        {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(text.as_bytes())?;
            f.sync_all()?;
        }
        fs::rename(&tmp, paths.config_file())?;
        Ok(())
    }
}

pub fn random_secret_hex() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn is_hex_secret(s: &str) -> bool {
    s.len() == 32 && s.chars().all(|c| c.is_ascii_hexdigit())
}

pub fn parse_dc_ips(text: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (dc, ip) = line.split_once(':').ok_or_else(|| {
            if is_en() {
                format!("Expected DC:IP format, got: {line}")
            } else {
                format!("Ожидается формат DC:IP, получено: {line}")
            }
        })?;
        let dc_num: i32 = dc.trim().parse().map_err(|_| {
            if is_en() {
                format!("Invalid DC number: {dc}")
            } else {
                format!("Некорректный номер DC: {dc}")
            }
        })?;
        if !(1..=10005).contains(&dc_num) {
            return Err(if is_en() {
                format!("DC number out of range: {dc_num}")
            } else {
                format!("Номер DC вне диапазона: {dc_num}")
            });
        }
        let addr: IpAddr = ip.trim().parse().map_err(|_| {
            if is_en() {
                format!("Invalid IP: {ip}")
            } else {
                format!("Некорректный IP: {ip}")
            }
        })?;
        out.push(format!("{dc_num}:{}", addr));
    }
    if out.is_empty() {
        return Err(if is_en() {
            "Add at least one DC:IP entry".into()
        } else {
            "Добавьте хотя бы один DC:IP".into()
        });
    }
    Ok(out)
}

pub fn parse_domain_list(text: &str) -> Vec<String> {
    text.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

pub fn parse_tokens(text: &str) -> Vec<String> {
    text.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .map(|s| s.trim())
        .filter(|t| t.contains(':') && t.len() > 10)
        .map(|s| s.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dc_ip_parse() {
        let list = parse_dc_ips("2:149.154.167.220\n4:149.154.167.220").unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0], "2:149.154.167.220");
        assert!(parse_dc_ips("bad").is_err());
    }

    #[test]
    fn tokens_parse() {
        let tokens = parse_tokens("123456789:ABC\n987654321:DEF, 111111111:GHI");
        assert_eq!(tokens.len(), 3);
        assert!(parse_tokens("not-a-token").is_empty());
    }

    #[test]
    fn secret_validation() {
        assert!(is_hex_secret("00112233445566778899aabbccddeeff"));
        assert!(!is_hex_secret("xyz"));
    }

    #[test]
    fn language_defaults_and_normalizes() {
        let cfg: AppConfig = serde_json::from_str(r#"{"general":{"auto_update":false}}"#).unwrap();
        assert_eq!(cfg.general.language, "ru");
        let mut cfg = AppConfig::default();
        cfg.general.language = "en".into();
        cfg.normalize();
        assert_eq!(cfg.general.language, "en");
        cfg.general.language = "something".into();
        cfg.normalize();
        assert_eq!(cfg.general.language, "ru");
    }
}
