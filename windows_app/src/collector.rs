use std::collections::HashMap;
use std::process::Command;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;
use sysinfo::{Networks, ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System};

use crate::model::{
    band_from_channel, normalize_mac, Config, ConnectionInfo, LanDevice, NetConnection, Snapshot,
};

pub enum CollectorCmd {
    UpdateConfig(Config),
    SetWindowVisible(bool),
    Rescan,
}

pub struct CollectorHandle {
    pub tx: Sender<CollectorCmd>,
}

pub fn spawn_collector(
    initial_config: Config,
    shared: Arc<Mutex<Option<Snapshot>>>,
    on_update: Box<dyn Fn() + Send + 'static>,
) -> CollectorHandle {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("wlan-collector".to_string())
        .spawn(move || {
            let mut engine = Engine::new(initial_config);
            let mut visible = true;
            loop {
                let snap = engine.collect(false);
                if let Ok(mut guard) = shared.lock() {
                    *guard = Some(snap);
                }
                on_update();

                let secs = if visible {
                    engine.config.refresh_interval.min(3)
                } else {
                    engine.config.refresh_interval
                };
                let deadline = Instant::now() + Duration::from_secs(secs.max(2));
                loop {
                    let now = Instant::now();
                    if now >= deadline {
                        break;
                    }
                    match rx.recv_timeout(deadline - now) {
                        Ok(CollectorCmd::UpdateConfig(cfg)) => engine.config = cfg,
                        Ok(CollectorCmd::SetWindowVisible(v)) => {
                            let woke = !visible && v;
                            visible = v;
                            if woke {
                                break;
                            }
                        }
                        Ok(CollectorCmd::Rescan) => {
                            let snap = engine.collect(true);
                            if let Ok(mut guard) = shared.lock() {
                                *guard = Some(snap);
                            }
                            on_update();
                            break;
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        })
        .expect("failed to spawn wlan collector");
    CollectorHandle { tx }
}

struct Engine {
    config: Config,
    networks: Networks,
    sys: System,
    last_net_tick: Instant,
    rx_history: Vec<f64>,
    tx_history: Vec<f64>,
    last_net_poll: Option<Instant>,
    cached_conn: ConnectionInfo,
    cached_devices: Vec<LanDevice>,
    cached_conns: Vec<NetConnection>,
    last_error: Option<String>,
}

impl Engine {
    fn new(config: Config) -> Self {
        let networks = Networks::new_with_refreshed_list();
        let sys = System::new_with_specifics(
            RefreshKind::nothing().with_processes(ProcessRefreshKind::nothing()),
        );
        Self {
            config,
            networks,
            sys,
            last_net_tick: Instant::now(),
            rx_history: Vec::with_capacity(32),
            tx_history: Vec::with_capacity(32),
            last_net_poll: None,
            cached_conn: ConnectionInfo::default(),
            cached_devices: Vec::new(),
            cached_conns: Vec::new(),
            last_error: None,
        }
    }

    fn collect(&mut self, active_sweep: bool) -> Snapshot {
        let now = Instant::now();
        let dt = now.duration_since(self.last_net_tick).as_secs_f64().max(0.1);
        self.last_net_tick = now;
        self.networks.refresh(true);
        let mut rx_total = 0u64;
        let mut tx_total = 0u64;
        for (name, data) in &self.networks {
            let l = name.to_ascii_lowercase();
            if l.contains("loopback") {
                continue;
            }
            rx_total = rx_total.saturating_add(data.received());
            tx_total = tx_total.saturating_add(data.transmitted());
        }
        let rx_bps = rx_total as f64 / dt;
        let tx_bps = tx_total as f64 / dt;
        self.rx_history.push(rx_bps);
        self.tx_history.push(tx_bps);
        if self.rx_history.len() > 30 {
            self.rx_history.remove(0);
        }
        if self.tx_history.len() > 30 {
            self.tx_history.remove(0);
        }

        let due = active_sweep
            || self
                .last_net_poll
                .map(|t| now.duration_since(t) >= Duration::from_secs(self.config.refresh_interval.max(4)))
                .unwrap_or(true);
        if due {
            self.last_net_poll = Some(now);
            self.sys.refresh_processes(ProcessesToUpdate::All, true);
            let mut pid_names: HashMap<u32, String> = HashMap::new();
            for (pid, p) in self.sys.processes() {
                pid_names.insert(pid.as_u32(), p.name().to_string_lossy().to_string());
            }
            if active_sweep {
                if let Some(ref ip) = self.cached_conn.local_ip {
                    sweep_subnet(ip);
                }
            }
            match poll_windows_network(&pid_names) {
                Ok((conn, devs, conns)) => {
                    self.cached_conn = conn;
                    self.cached_devices = devs;
                    self.cached_conns = conns;
                    self.last_error = None;
                }
                Err(e) => {
                    self.last_error = Some(e);
                }
            }
        }

        Snapshot {
            connection: self.cached_conn.clone(),
            devices: self.cached_devices.clone(),
            connections: self.cached_conns.clone(),
            rx_bps,
            tx_bps,
            rx_history: self.rx_history.clone(),
            tx_history: self.tx_history.clone(),
            error: self.last_error.clone(),
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn new_hidden_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let _ = &mut cmd;
    cmd
}

pub fn open_url(url: &str) {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return;
    }
    #[cfg(windows)]
    {
        let _ = new_hidden_command("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn();
    }
}

pub fn open_network_settings() {
    #[cfg(windows)]
    {
        let _ = new_hidden_command("cmd")
            .args(["/C", "start", "", "ms-settings:network"])
            .spawn();
    }
}

fn sweep_subnet(_local_ip: &str) {
    #[cfg(windows)]
    {
        let parts: Vec<&str> = _local_ip.split('.').collect();
        if parts.len() != 4 {
            return;
        }
        let prefix = format!("{}.{}.{}", parts[0], parts[1], parts[2]);
        let script = format!(
            "$tasks = 1..254 | ForEach-Object {{ (New-Object System.Net.NetworkInformation.Ping).SendPingAsync('{prefix}.' + $_, 150) }}; [System.Threading.Tasks.Task]::WaitAll($tasks, 1500) | Out-Null"
        );
        let _ = new_hidden_command("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .status();
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
const PS_NET_SCRIPT: &str = r#"
$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

$adapters = Get-NetAdapter | Where-Object { $_.Status -eq 'Up' } | ForEach-Object {
    [PSCustomObject]@{
        name = [string]$_.Name
        desc = [string]$_.InterfaceDescription
        link = [string]$_.LinkSpeed
    }
}
$ipcfg = Get-NetIPConfiguration | Where-Object { $_.IPv4DefaultGateway } | Select-Object -First 1
$ifAlias = if ($ipcfg) { [string]$ipcfg.InterfaceAlias } else { '' }
$localIp = if ($ipcfg -and $ipcfg.IPv4Address) { [string]$ipcfg.IPv4Address[0].IPAddress } else { $null }
$gwIp = if ($ipcfg -and $ipcfg.IPv4DefaultGateway) { [string]$ipcfg.IPv4DefaultGateway[0].NextHop } else { $null }

$neighbors = Get-NetNeighbor -AddressFamily IPv4 | Where-Object {
    $_.State -ne 'Unreachable' -and $_.State -ne 'Incomplete' -and $_.IPAddress -notmatch '^(224|225|226|227|228|229|23\d|255)\.' -and $_.IPAddress -ne '0.0.0.0' -and $_.LinkLayerAddress -and $_.LinkLayerAddress -ne '00-00-00-00-00-00' -and $_.LinkLayerAddress -ne 'FF-FF-FF-FF-FF-FF'
} | ForEach-Object {
    [PSCustomObject]@{
        ip = [string]$_.IPAddress
        mac = [string]$_.LinkLayerAddress
        state = [string]$_.State
    }
}

$tcp = Get-NetTCPConnection | Select-Object -First 250 | ForEach-Object {
    [PSCustomObject]@{
        proto = 'TCP'
        local = "$($_.LocalAddress):$($_.LocalPort)"
        remote = "$($_.RemoteAddress):$($_.RemotePort)"
        state = [string]$_.State
        pid = [int]$_.OwningProcess
    }
}
$udp = Get-NetUDPEndpoint | Select-Object -First 100 | ForEach-Object {
    [PSCustomObject]@{
        proto = 'UDP'
        local = "$($_.LocalAddress):$($_.LocalPort)"
        remote = '*:*'
        state = 'Listen'
        pid = [int]$_.OwningProcess
    }
}

$wlan = (netsh wlan show interfaces 2>$null) -join "`n"

[PSCustomObject]@{
    adapters = @($adapters)
    if_alias = $ifAlias
    local_ip = $localIp
    gateway_ip = $gwIp
    neighbors = @($neighbors)
    conns = @($tcp) + @($udp)
    wlan = [string]$wlan
} | ConvertTo-Json -Depth 4 -Compress
"#;

#[derive(Deserialize)]
struct RawNet {
    #[serde(default)]
    adapters: Vec<RawAdapter>,
    #[serde(default)]
    if_alias: String,
    local_ip: Option<String>,
    gateway_ip: Option<String>,
    #[serde(default)]
    neighbors: Vec<RawNeighbor>,
    #[serde(default)]
    conns: Vec<RawConn>,
    #[serde(default)]
    wlan: String,
}

#[derive(Deserialize)]
struct RawAdapter {
    #[serde(default)]
    name: String,
    #[serde(default)]
    desc: String,
}

#[derive(Deserialize)]
struct RawNeighbor {
    #[serde(default)]
    ip: String,
    #[serde(default)]
    mac: String,
    #[serde(default)]
    state: String,
}

#[derive(Deserialize)]
struct RawConn {
    #[serde(default)]
    proto: String,
    #[serde(default)]
    local: String,
    #[serde(default)]
    remote: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    pid: u32,
}

#[cfg(not(windows))]
fn poll_windows_network(
    _pid_names: &HashMap<u32, String>,
) -> Result<(ConnectionInfo, Vec<LanDevice>, Vec<NetConnection>), String> {
    Ok((ConnectionInfo::default(), Vec::new(), Vec::new()))
}

#[cfg(windows)]
fn poll_windows_network(
    pid_names: &HashMap<u32, String>,
) -> Result<(ConnectionInfo, Vec<LanDevice>, Vec<NetConnection>), String> {
    let out = new_hidden_command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", PS_NET_SCRIPT])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("collector exited with {}", out.status)
        } else {
            err
        });
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_net_payload(stdout.trim(), pid_names)
}

pub fn parse_net_payload(
    json_str: &str,
    pid_names: &HashMap<u32, String>,
) -> Result<(ConnectionInfo, Vec<LanDevice>, Vec<NetConnection>), String> {
    let raw: RawNet = serde_json::from_str(json_str).map_err(|e| format!("parse error: {e}"))?;

    let vpn_name = raw.adapters.iter().find_map(|a| {
        let combined = format!("{} {}", a.name, a.desc).to_ascii_lowercase();
        for kw in [
            "wireguard",
            "tailscale",
            "mullvad",
            "nordlynx",
            "protonvpn",
            "openvpn",
            "tap-windows",
            "wintun",
            "zerotier",
            "anyconnect",
            "globalprotect",
            "fortinet",
        ] {
            if combined.contains(kw) {
                return Some(if !a.name.is_empty() {
                    a.name.clone()
                } else {
                    a.desc.clone()
                });
            }
        }
        None
    });

    let wifi = parse_netsh_wlan(&raw.wlan);
    let connected = raw.local_ip.is_some() || wifi.0.is_some();
    let is_wifi = wifi.0.is_some();
    let conn = ConnectionInfo {
        connected,
        is_wifi,
        interface_name: raw.if_alias,
        ssid: wifi.0,
        bssid: wifi.1,
        signal_pct: wifi.2,
        channel: wifi.3,
        band: wifi.3.map(|c| band_from_channel(c).to_string()),
        rx_mbps: wifi.4,
        tx_mbps: wifi.5,
        local_ip: raw.local_ip.clone(),
        gateway_ip: raw.gateway_ip.clone(),
        vpn_name,
    };

    let mut seen_ip: HashMap<String, LanDevice> = HashMap::new();
    for n in raw.neighbors {
        if n.ip.is_empty() {
            continue;
        }
        let is_gw = raw.gateway_ip.as_deref() == Some(n.ip.as_str());
        let is_self = raw.local_ip.as_deref() == Some(n.ip.as_str());
        seen_ip.entry(n.ip.clone()).or_insert(LanDevice {
            ip: n.ip,
            mac: normalize_mac(&n.mac),
            state: n.state,
            hostname: None,
            is_gateway: is_gw,
            is_self,
        });
    }
    let mut devices: Vec<LanDevice> = seen_ip.into_values().collect();
    devices.sort_by(|a, b| {
        b.is_gateway
            .cmp(&a.is_gateway)
            .then_with(|| ipv4_key(&a.ip).cmp(&ipv4_key(&b.ip)))
    });

    let conns: Vec<NetConnection> = raw
        .conns
        .into_iter()
        .map(|c| {
            let proc_name = pid_names
                .get(&c.pid)
                .cloned()
                .unwrap_or_else(|| if c.pid == 0 { "System".into() } else { format!("PID {}", c.pid) });
            NetConnection {
                proto: c.proto,
                local: c.local,
                remote: c.remote,
                state: c.state,
                pid: c.pid,
                process: proc_name,
            }
        })
        .collect();

    Ok((conn, devices, conns))
}

fn ipv4_key(ip: &str) -> (u8, u8, u8, u8) {
    let mut it = ip.split('.').filter_map(|s| s.parse::<u8>().ok());
    (
        it.next().unwrap_or(255),
        it.next().unwrap_or(255),
        it.next().unwrap_or(255),
        it.next().unwrap_or(255),
    )
}

/// Locale-tolerant parser for `netsh wlan show interfaces`.
/// Returns `(ssid, bssid, signal_pct, channel, rx_mbps, tx_mbps)`.
pub fn parse_netsh_wlan(
    text: &str,
) -> (Option<String>, Option<String>, Option<u8>, Option<u32>, Option<f64>, Option<f64>) {
    let mut ssid = None;
    let mut bssid = None;
    let mut signal = None;
    let mut channel = None;
    let mut rx = None;
    let mut tx = None;
    let mut rates: Vec<f64> = Vec::new();

    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        if val.is_empty() {
            continue;
        }
        if key == "ssid" && ssid.is_none() {
            ssid = Some(val.to_string());
        } else if (key == "bssid" || key == "ap bssid") && bssid.is_none() {
            bssid = Some(val.to_ascii_uppercase());
        } else if val.ends_with('%') && signal.is_none() {
            if let Ok(p) = val.trim_end_matches('%').trim().parse::<u8>() {
                if p <= 100 {
                    signal = Some(p);
                }
            }
        } else if (key == "channel"
            || key == "kanal"
            || key == "canal"
            || key == "canale"
            || key == "kanaal"
            || key == "kanał")
            && channel.is_none()
        {
            if let Ok(c) = val.parse::<u32>() {
                channel = Some(c);
            }
        } else if key.contains("mbps") || key.contains("mbit") {
            let clean = val.replace(',', ".");
            if let Ok(r) = clean.parse::<f64>() {
                rates.push(r);
            }
        }
    }
    if rates.len() >= 1 {
        rx = Some(rates[0]);
    }
    if rates.len() >= 2 {
        tx = Some(rates[1]);
    }
    (ssid, bssid, signal, channel, rx, tx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_german_and_english_netsh_wlan() {
        let de = "    Name                   : WLAN\n    SSID                   : FRITZ!Box 7590\n    AP BSSID               : aa:bb:cc:dd:ee:ff\n    Kanal                  : 36\n    Empfangsrate (MBit/s)  : 866,7\n    Übertragungsrate (MBit/s) : 780\n    Signal                 : 92%\n";
        let (ssid, bssid, sig, ch, rx, tx) = parse_netsh_wlan(de);
        assert_eq!(ssid.as_deref(), Some("FRITZ!Box 7590"));
        assert_eq!(bssid.as_deref(), Some("AA:BB:CC:DD:EE:FF"));
        assert_eq!(sig, Some(92));
        assert_eq!(ch, Some(36));
        assert_eq!(rx, Some(866.7));
        assert_eq!(tx, Some(780.0));
    }

    #[test]
    fn detects_vpn_and_sorts_gateway_first() {
        let json = r#"{
            "adapters": [{"name": "WireGuard", "desc": "WireGuard Tunnel"}],
            "if_alias": "WLAN",
            "local_ip": "192.168.178.42",
            "gateway_ip": "192.168.178.1",
            "neighbors": [
                {"ip": "192.168.178.20", "mac": "11-22-33-44-55-66", "state": "Reachable"},
                {"ip": "192.168.178.1", "mac": "aa-bb-cc-dd-ee-ff", "state": "Reachable"}
            ],
            "conns": [{"proto": "TCP", "local": "192.168.178.42:50000", "remote": "1.1.1.1:443", "state": "Established", "pid": 123}],
            "wlan": ""
        }"#;
        let mut pids = HashMap::new();
        pids.insert(123, "chrome.exe".into());
        let (conn, devs, conns) = parse_net_payload(json, &pids).unwrap();
        assert_eq!(conn.vpn_name.as_deref(), Some("WireGuard"));
        assert!(devs[0].is_gateway);
        assert_eq!(conns[0].process, "chrome.exe");
    }
}
