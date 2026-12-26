use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub connection: ConnectionInfo,
    pub devices: Vec<LanDevice>,
    pub connections: Vec<NetConnection>,
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub rx_history: Vec<f64>,
    pub tx_history: Vec<f64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ConnectionInfo {
    pub connected: bool,
    pub is_wifi: bool,
    pub interface_name: String,
    pub ssid: Option<String>,
    pub bssid: Option<String>,
    pub signal_pct: Option<u8>,
    pub channel: Option<u32>,
    pub band: Option<String>,
    pub rx_mbps: Option<f64>,
    pub tx_mbps: Option<f64>,
    pub local_ip: Option<String>,
    pub gateway_ip: Option<String>,
    pub vpn_name: Option<String>,
}

impl ConnectionInfo {
    pub fn signal_label(&self) -> &'static str {
        match self.signal_pct {
            Some(80..=100) => "Excellent",
            Some(60..=79) => "Good",
            Some(40..=59) => "Fair",
            Some(_) => "Weak",
            None if self.connected && !self.is_wifi => "Ethernet",
            None => "Disconnected",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LanDevice {
    pub ip: String,
    pub mac: String,
    pub state: String,
    pub hostname: Option<String>,
    pub is_gateway: bool,
    pub is_self: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct NetConnection {
    pub proto: String,
    pub local: String,
    pub remote: String,
    pub state: String,
    pub pid: u32,
    pub process: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DeviceMeta {
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub hidden: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub language: String,
    pub refresh_interval: u64,
    pub skin: String,
    pub device_meta: HashMap<String, DeviceMeta>,
    #[serde(default = "default_true")]
    pub permanent_tray: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            language: "system".to_string(),
            refresh_interval: 10,
            skin: "native".to_string(),
            device_meta: HashMap::new(),
            permanent_tray: true,
        }
    }
}

impl PartialEq for DeviceMeta {
    fn eq(&self, other: &Self) -> bool {
        self.alias == other.alias && self.pinned == other.pinned && self.hidden == other.hidden
    }
}

impl Eq for DeviceMeta {}

impl Config {
    pub fn path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("maprisma-wlan-monitor").join("config.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::path() else {
            return Self::default();
        };
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str::<Self>(&raw).unwrap_or_default().sanitized()
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(path) = Self::path() else {
            return Err("config directory unavailable".to_string());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let data = serde_json::to_string_pretty(&self.clone().sanitized())
            .map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, data).map_err(|e| e.to_string())?;
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }

    pub fn sanitized(mut self) -> Self {
        self.refresh_interval = self.refresh_interval.clamp(2, 300);
        self
    }
}

pub fn format_rate(bps: f64) -> String {
    if !bps.is_finite() || bps <= 0.0 {
        return "0 B/s".to_string();
    }
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    if bps >= GB {
        format!("{:.1} GB/s", bps / GB)
    } else if bps >= MB {
        format!("{:.1} MB/s", bps / MB)
    } else if bps >= KB {
        format!("{:.0} KB/s", bps / KB)
    } else {
        format!("{bps:.0} B/s")
    }
}

pub fn band_from_channel(ch: u32) -> &'static str {
    match ch {
        1..=14 => "2.4 GHz",
        32..=177 => "5 GHz",
        _ => "6 GHz",
    }
}

pub fn normalize_mac(raw: &str) -> String {
    let hex: String = raw.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 12 {
        return raw.trim().to_ascii_uppercase();
    }
    let u = hex.to_ascii_uppercase();
    format!(
        "{}:{}:{}:{}:{}:{}",
        &u[0..2],
        &u[2..4],
        &u[4..6],
        &u[6..8],
        &u[8..10],
        &u[10..12]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_rates_and_bands() {
        assert_eq!(format_rate(0.0), "0 B/s");
        assert_eq!(format_rate(512.0), "512 B/s");
        assert_eq!(format_rate(2048.0), "2 KB/s");
        assert_eq!(format_rate(5.5 * 1024.0 * 1024.0), "5.5 MB/s");
        assert_eq!(band_from_channel(6), "2.4 GHz");
        assert_eq!(band_from_channel(36), "5 GHz");
        assert_eq!(normalize_mac("aa-bb-cc-dd-ee-ff"), "AA:BB:CC:DD:EE:FF");
    }
}
