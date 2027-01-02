use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{Align, Color32, Frame, Layout, Margin, RichText, Rounding, Sense, Stroke, Ui, Vec2, ViewportCommand};

use crate::collector::{open_network_settings, open_url, CollectorCmd, CollectorHandle};
use crate::i18n::{set_language, system_language_name, tr, trf, LANGUAGES};
use crate::model::{format_rate, Config, DeviceMeta, LanDevice, Snapshot, APP_VERSION};
use crate::tray::{AppTray, TrayAction, TrayVisualState};
use crate::tray_autostart::{has_run_entry, is_autostart_enabled, poll_show_requested, set_autostart_enabled, start_instance_wakeup_thread};

const RUN_VALUE: &str = "Maprisma WLAN Monitor";

const BG: Color32 = Color32::from_rgb(17, 17, 19);
const SURFACE: Color32 = Color32::from_rgb(24, 24, 28);
const TRACK: Color32 = Color32::from_rgb(44, 44, 50);
const TEXT_PRI: Color32 = Color32::from_rgb(232, 232, 236);
const TEXT_DIM: Color32 = Color32::from_rgb(142, 144, 152);
const TEXT_MUTED: Color32 = Color32::from_rgb(106, 108, 116);
const COL_GOOD: Color32 = Color32::from_rgb(102, 204, 134);
const COL_FAIR: Color32 = Color32::from_rgb(235, 188, 72);
const COL_WEAK: Color32 = Color32::from_rgb(235, 92, 76);
const COL_CYAN: Color32 = Color32::from_rgb(92, 196, 224);
const COL_VPN: Color32 = Color32::from_rgb(172, 136, 244);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Monitor,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnFilter {
    All,
    Established,
    Listen,
}

pub struct WlanMonitorApp {
    config: Config,
    shared: Arc<Mutex<Option<Snapshot>>>,
    collector: CollectorHandle,
    tray: Option<AppTray>,
    tab: Tab,
    search: String,
    conn_search: String,
    conn_filter: ConnFilter,
    show_hidden: bool,
    editing_mac: Option<String>,
    alias_buf: String,
    window_visible: bool,
    hide_pending_frames: u8,
    allow_close: bool,
    updater: maprisma_windows_update::Updater,
    quit_flag: Arc<AtomicBool>,
    autostart_in_tray: bool,
    tray_error: Option<String>,
}

impl WlanMonitorApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        mut config: Config,
        shared: Arc<Mutex<Option<Snapshot>>>,
        collector: CollectorHandle,
        start_in_tray: bool,
    ) -> Self {
        apply_visuals(&cc.egui_ctx);
        enable_dark_titlebar(cc);

        let quit_flag = Arc::new(AtomicBool::new(false));
        #[cfg(windows)]
        let hwnd: isize = {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            cc.window_handle()
                .ok()
                .and_then(|h| match h.as_raw() {
                    RawWindowHandle::Win32(w) => Some(w.hwnd.get() as isize),
                    _ => None,
                })
                .unwrap_or(0)
        };
        #[cfg(not(windows))]
        let hwnd: isize = 0;

        let tx_bg = collector.tx.clone();
        let shared_bg = Arc::clone(&shared);
        let bg_dispatch: Arc<dyn Fn(TrayAction) + Send + Sync> = Arc::new(move |act| match act {
            TrayAction::Rescan => {
                let _ = tx_bg.send(CollectorCmd::Rescan);
            }
            TrayAction::OpenRouter => {
                if let Some(gw) = shared_bg
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().and_then(|s| s.connection.gateway_ip.clone()))
                {
                    open_url(&format!("http://{gw}"));
                }
            }
            _ => {}
        });
        AppTray::register_window(hwnd, cc.egui_ctx.clone(), Arc::clone(&quit_flag), bg_dispatch);
        start_instance_wakeup_thread(hwnd, cc.egui_ctx.clone());

        let autostart_in_tray = is_autostart_enabled(RUN_VALUE);
        if autostart_in_tray && !config.permanent_tray {
            config.permanent_tray = true;
            let _ = config.save();
        }
        let tray = if config.permanent_tray || start_in_tray {
            AppTray::new()
        } else {
            None
        };
        let window_visible = !(start_in_tray && tray.is_some());
        if !window_visible {
            let _ = collector.tx.send(CollectorCmd::SetWindowVisible(false));
        } else if start_in_tray {
            cc.egui_ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        }
        Self {
            config,
            shared,
            collector,
            tray,
            tab: Tab::Overview,
            search: String::new(),
            conn_search: String::new(),
            conn_filter: ConnFilter::All,
            show_hidden: false,
            editing_mac: None,
            alias_buf: String::new(),
            window_visible,
            hide_pending_frames: if window_visible { 0 } else { 2 },
            allow_close: false,
            updater: maprisma_windows_update::Updater::new(
                maprisma_windows_update::App::Wlan,
                env!("CARGO_PKG_VERSION"),
            ),
            quit_flag,
            autostart_in_tray,
            tray_error: None,
        }
    }

    fn save_config(&mut self) {
        set_language(&self.config.language);
        let _ = self
            .collector
            .tx
            .send(CollectorCmd::UpdateConfig(self.config.clone()));
        let _ = self.config.save();
    }

    fn handle_tray(&mut self, ctx: &egui::Context, snap: Option<&Snapshot>) {
        let actions = self.tray.as_ref().map(|t| t.poll_actions()).unwrap_or_default();
        for action in actions {
            match action {
                TrayAction::OpenWindow => {
                    self.hide_pending_frames = 0;
                    self.window_visible = true;
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                    let _ = self.collector.tx.send(CollectorCmd::SetWindowVisible(true));
                }
                TrayAction::ToggleWindow => {
                    self.hide_pending_frames = 0;
                    self.window_visible = !self.window_visible;
                    if self.window_visible {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                    } else {
                        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                    }
                    let _ = self
                        .collector
                        .tx
                        .send(CollectorCmd::SetWindowVisible(self.window_visible));
                }
                TrayAction::Rescan => {
                    let _ = self.collector.tx.send(CollectorCmd::Rescan);
                }
                TrayAction::OpenRouter => {
                    if let Some(gw) = snap.and_then(|s| s.connection.gateway_ip.as_deref()) {
                        open_url(&format!("http://{gw}"));
                    }
                }
                TrayAction::Quit => {
                    self.allow_close = true;
                    self.quit_flag.store(true, Ordering::SeqCst);
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }

        if let (Some(ref mut tray), Some(s)) = (&mut self.tray, snap) {
            let c = &s.connection;
            let state = if !c.connected {
                TrayVisualState::Disconnected
            } else {
                match c.signal_pct {
                    Some(70..=100) | None => TrayVisualState::Good,
                    Some(40..=69) => TrayVisualState::Fair,
                    Some(_) => TrayVisualState::Weak,
                }
            };
            let title = c
                .ssid
                .as_deref()
                .or_else(|| (!c.interface_name.is_empty()).then_some(c.interface_name.as_str()))
                .unwrap_or("Disconnected");
            let sig = c
                .signal_pct
                .map(|p| format!(" · {p}%"))
                .unwrap_or_default();
            let tip = format!(
                "{title}{sig} · {} devices · ↓ {} ↑ {}",
                s.devices.len(),
                format_rate(s.rx_bps),
                format_rate(s.tx_bps)
            );
            tray.update(state, &tip);
        }
    }
}

impl eframe::App for WlanMonitorApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let snap = self.shared.lock().ok().and_then(|g| g.clone());
        self.handle_tray(ctx, snap.as_ref());

        if poll_show_requested() {
            self.hide_pending_frames = 0;
            self.window_visible = true;
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            let _ = self.collector.tx.send(CollectorCmd::SetWindowVisible(true));
        }

        if self.hide_pending_frames > 0 {
            self.hide_pending_frames -= 1;
            if !self.window_visible {
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                if self.hide_pending_frames > 0 {
                    ctx.request_repaint();
                }
            }
        }

        if ctx.input(|i| i.viewport().close_requested())
            && !self.allow_close
            && !self.quit_flag.load(Ordering::SeqCst)
            && self.config.permanent_tray
            && self.tray.is_some()
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.window_visible = false;
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            let _ = self
                .collector
                .tx
                .send(CollectorCmd::SetWindowVisible(false));
        }

        ctx.request_repaint_after(Duration::from_millis(250));

        egui::CentralPanel::default()
            .frame(Frame::none().fill(BG).inner_margin(Margin::same(16.0)))
            .show(ctx, |ui| {
                self.draw_header(ui, snap.as_ref());
                let language = if self.config.language == "system" {
                    crate::i18n::detect_system_code()
                } else {
                    self.config.language.as_str()
                };
                if self.updater.show(ui, self.tab == Tab::Settings, language) {
                    self.allow_close = true;
                    self.quit_flag.store(true, Ordering::SeqCst);
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    return;
                }
                ui.add_space(10.0);

                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.tab, Tab::Overview, "Overview");
                    ui.selectable_value(&mut self.tab, Tab::Monitor, "Network Monitor");
                    ui.selectable_value(&mut self.tab, Tab::Settings, tr("Settings"));
                });
                ui.add_space(8.0);

                match self.tab {
                    Tab::Overview => {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| match snap.as_ref() {
                                None => {
                                    ui.label(RichText::new("Scanning network…").color(TEXT_DIM));
                                }
                                Some(s) => self.draw_overview(ui, s),
                            });
                    }
                    Tab::Monitor => {
                        match snap.as_ref() {
                            None => {
                                ui.label(RichText::new("Loading connections…").color(TEXT_DIM));
                            }
                            Some(s) => self.draw_monitor(ui, s),
                        }
                    }
                    Tab::Settings => {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| self.draw_settings(ui));
                    }
                }
            });
    }
}

impl WlanMonitorApp {
    fn draw_header(&mut self, ui: &mut Ui, snap: Option<&Snapshot>) {
        let c = snap.map(|s| &s.connection);
        let col = match c.and_then(|x| x.signal_pct) {
            Some(70..=100) => COL_GOOD,
            Some(40..=69) => COL_FAIR,
            Some(_) => COL_WEAK,
            None if c.map(|x| x.connected).unwrap_or(false) => COL_GOOD,
            None => TEXT_MUTED,
        };
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 6.0, col);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.label(RichText::new("WLAN Monitor").color(TEXT_PRI).size(16.0).strong());
                let sub = if let Some(ci) = c {
                    let net = ci
                        .ssid
                        .as_deref()
                        .or_else(|| (!ci.interface_name.is_empty()).then_some(ci.interface_name.as_str()))
                        .unwrap_or("Disconnected");
                    if let Some(ip) = ci.local_ip.as_deref() {
                        format!("{net}  ·  {ip}")
                    } else {
                        net.to_string()
                    }
                } else {
                    "Starting…".to_string()
                };
                ui.label(RichText::new(sub).color(TEXT_DIM).size(11.0));
            });

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("Rescan").size(11.5).color(TEXT_PRI))
                            .fill(SURFACE)
                            .stroke(Stroke::new(1.0_f32, TRACK)),
                    )
                    .clicked()
                {
                    let _ = self.collector.tx.send(CollectorCmd::Rescan);
                }
                if let Some(vpn) = c.and_then(|x| x.vpn_name.as_deref()) {
                    Frame::none()
                        .fill(SURFACE)
                        .stroke(Stroke::new(1.0_f32, COL_VPN.linear_multiply(0.7)))
                        .rounding(Rounding::same(4.0))
                        .inner_margin(Margin::symmetric(6.0, 2.0))
                        .show(ui, |ui| {
                            ui.label(RichText::new(format!("VPN: {vpn}")).color(COL_VPN).size(10.5));
                        });
                }
            });
        });
    }

    fn draw_overview(&mut self, ui: &mut Ui, s: &Snapshot) {
        if let Some(ref err) = s.error {
            ui.label(RichText::new(format!("Error: {err}")).color(COL_WEAK).size(11.5));
            ui.add_space(6.0);
        }

        let c = &s.connection;
        Frame::none()
            .fill(SURFACE)
            .stroke(Stroke::new(1.0_f32, TRACK))
            .rounding(Rounding::same(8.0))
            .inner_margin(Margin::same(12.0))
            .show(ui, |ui| {
                let mut left_parts = Vec::new();
                if let Some(sig) = c.signal_pct {
                    left_parts.push(format!("{} ({sig}%)", c.signal_label()));
                } else {
                    left_parts.push(c.signal_label().to_string());
                }
                if let Some(ref band) = c.band {
                    left_parts.push(band.clone());
                }
                if let Some(ch) = c.channel {
                    left_parts.push(format!("ch {ch}"));
                }
                let mut right_parts = Vec::new();
                if let Some(rx) = c.rx_mbps {
                    right_parts.push(format!("↓ {rx:.0} Mbps"));
                }
                if let Some(tx) = c.tx_mbps {
                    right_parts.push(format!("↑ {tx:.0} Mbps"));
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new(left_parts.join("  ·  ")).color(TEXT_PRI).strong().size(12.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(right_parts.join("  ")).color(TEXT_DIM).size(11.0));
                    });
                });

                if let Some(sig) = c.signal_pct {
                    ui.add_space(4.0);
                    let w = ui.available_width().max(1.0);
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 4.0), Sense::hover());
                    let col = if sig >= 70 { COL_GOOD } else if sig >= 40 { COL_FAIR } else { COL_WEAK };
                    ui.painter().rect_filled(rect, 2.0, TRACK);
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(rect.min, Vec2::new(w * (sig as f32 / 100.0), 4.0)),
                        2.0,
                        col,
                    );
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("↓ {}", format_rate(s.rx_bps))).color(COL_GOOD).size(12.0));
                    ui.add_space(10.0);
                    ui.label(RichText::new(format!("↑ {}", format_rate(s.tx_bps))).color(COL_CYAN).size(12.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(ref gw) = c.gateway_ip {
                            ui.label(RichText::new(format!("Gateway {gw}")).color(TEXT_MUTED).size(11.0));
                        }
                    });
                });
                ui.add_space(4.0);
                draw_sparkline(ui, &s.rx_history, &s.tx_history, 28.0);

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if let Some(ref gw) = c.gateway_ip {
                        if ui.button(RichText::new("Open Router").size(11.5)).clicked() {
                            open_url(&format!("http://{gw}"));
                        }
                    }
                    if ui.button(RichText::new("Network Settings").size(11.5)).clicked() {
                        open_network_settings();
                    }
                });
            });

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("DEVICES ({})", s.devices.len()))
                    .color(TEXT_MUTED)
                    .size(10.5)
                    .strong(),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("Filter IP / MAC / name…")
                        .desired_width(170.0),
                );
            });
        });
        ui.add_space(6.0);

        let q = self.search.trim().to_ascii_lowercase();
        let mut hidden_count = 0usize;
        let mut ordered: Vec<&LanDevice> = Vec::new();
        for d in &s.devices {
            let meta = self.config.device_meta.get(&d.mac);
            let is_hidden = meta.map(|m| m.hidden).unwrap_or(false);
            if is_hidden {
                hidden_count += 1;
                if !self.show_hidden {
                    continue;
                }
            }
            if !q.is_empty() {
                let alias = meta.map(|m| m.alias.to_ascii_lowercase()).unwrap_or_default();
                let host = d.hostname.as_deref().unwrap_or("").to_ascii_lowercase();
                if !d.ip.contains(&q) && !d.mac.to_ascii_lowercase().contains(&q) && !alias.contains(&q) && !host.contains(&q) {
                    continue;
                }
            }
            ordered.push(d);
        }
        ordered.sort_by(|a, b| {
            let pa = self.config.device_meta.get(&a.mac).map(|m| m.pinned).unwrap_or(false);
            let pb = self.config.device_meta.get(&b.mac).map(|m| m.pinned).unwrap_or(false);
            pb.cmp(&pa).then_with(|| b.is_gateway.cmp(&a.is_gateway))
        });

        let mut cfg_changed = false;
        let mut open_dev_url: Option<String> = None;

        for d in ordered {
            let meta = self.config.device_meta.get(&d.mac).cloned().unwrap_or_default();
            let display = if !meta.alias.is_empty() {
                meta.alias.clone()
            } else if d.is_gateway {
                "Router / Gateway".to_string()
            } else if let Some(ref h) = d.hostname {
                h.clone()
            } else {
                d.ip.clone()
            };

            Frame::none()
                .fill(SURFACE)
                .stroke(Stroke::new(1.0_f32, TRACK))
                .rounding(Rounding::same(6.0))
                .inner_margin(Margin::symmetric(10.0, 6.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let pin_prefix = if meta.pinned { "★ " } else { "" };
                        ui.vertical(|ui| {
                            ui.label(RichText::new(format!("{pin_prefix}{display}")).color(TEXT_PRI).strong().size(12.0));
                            ui.label(
                                RichText::new(format!("{}  ·  {}  ·  {}", d.ip, d.mac, d.state))
                                    .color(TEXT_MUTED)
                                    .size(10.5),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button(if meta.hidden { "Show" } else { "Hide" }).clicked() {
                                let entry = self.config.device_meta.entry(d.mac.clone()).or_default();
                                entry.hidden = !entry.hidden;
                                cfg_changed = true;
                            }
                            if ui.small_button(if meta.pinned { "Unpin" } else { "Pin" }).clicked() {
                                let entry = self.config.device_meta.entry(d.mac.clone()).or_default();
                                entry.pinned = !entry.pinned;
                                cfg_changed = true;
                            }
                            if ui.small_button("Web").clicked() {
                                open_dev_url = Some(format!("http://{}", d.ip));
                            }
                            if ui.small_button("Copy").clicked() {
                                ui.ctx().copy_text(d.ip.clone());
                            }
                            if ui.small_button("Edit").clicked() {
                                self.editing_mac = Some(d.mac.clone());
                                self.alias_buf = meta.alias.clone();
                            }
                        });
                    });

                    if self.editing_mac.as_deref() == Some(d.mac.as_str()) {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut self.alias_buf).hint_text("Custom name…").desired_width(180.0));
                            if ui.small_button("Save").clicked() {
                                let entry = self.config.device_meta.entry(d.mac.clone()).or_insert_with(DeviceMeta::default);
                                entry.alias = self.alias_buf.trim().to_string();
                                self.editing_mac = None;
                                cfg_changed = true;
                            }
                            if ui.small_button("Cancel").clicked() {
                                self.editing_mac = None;
                            }
                        });
                    }
                });
            ui.add_space(4.0);
        }

        if let Some(u) = open_dev_url {
            open_url(&u);
        }
        if cfg_changed {
            self.save_config();
        }
        if hidden_count > 0 {
            if ui.small_button(if self.show_hidden { format!("Hide {hidden_count} hidden") } else { format!("Show {hidden_count} hidden") }).clicked() {
                self.show_hidden = !self.show_hidden;
            }
        }
        ui.add_space(6.0);
        ui.label(RichText::new(format!("Maprisma WLAN Monitor v{APP_VERSION} (Windows)")).color(TEXT_MUTED).size(10.0));
    }

    fn draw_monitor(&mut self, ui: &mut Ui, s: &Snapshot) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.conn_filter, ConnFilter::All, "All");
            ui.selectable_value(&mut self.conn_filter, ConnFilter::Established, "Established");
            ui.selectable_value(&mut self.conn_filter, ConnFilter::Listen, "Listen");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.conn_search)
                        .hint_text("Search app / address…")
                        .desired_width(160.0),
                );
            });
        });
        ui.add_space(6.0);

        let q = self.conn_search.trim().to_ascii_lowercase();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for c in &s.connections {
                    match self.conn_filter {
                        ConnFilter::All => {}
                        ConnFilter::Established if !c.state.eq_ignore_ascii_case("Established") => continue,
                        ConnFilter::Listen if !c.state.eq_ignore_ascii_case("Listen") => continue,
                        _ => {}
                    }
                    if !q.is_empty()
                        && !c.process.to_ascii_lowercase().contains(&q)
                        && !c.local.contains(&q)
                        && !c.remote.contains(&q)
                    {
                        continue;
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&c.proto).color(COL_CYAN).size(10.5));
                        ui.label(RichText::new(&c.process).color(TEXT_PRI).strong().size(11.0));
                        ui.label(RichText::new(&c.state).color(TEXT_MUTED).size(10.5));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(format!("{} → {}", c.local, c.remote)).color(TEXT_DIM).size(10.5));
                        });
                    });
                    ui.separator();
                }
            });
    }

    fn draw_settings(&mut self, ui: &mut Ui) {
        let mut changed = false;
        Frame::none()
            .fill(SURFACE)
            .stroke(Stroke::new(1.0_f32, TRACK))
            .rounding(Rounding::same(8.0))
            .inner_margin(Margin::same(12.0))
            .show(ui, |ui| {
                ui.label(RichText::new(tr("Language")).strong().color(TEXT_PRI).size(12.5));
                let cur = if self.config.language == "system" {
                    trf("System ({0})", &[system_language_name()])
                } else {
                    LANGUAGES
                        .iter()
                        .find(|&&(c, _)| c == self.config.language)
                        .map(|&(_, n)| n.to_string())
                        .unwrap_or_else(|| "English".to_string())
                };
                egui::ComboBox::from_id_salt("wlan_lang")
                    .selected_text(cur)
                    .show_ui(ui, |ui| {
                        let sys = trf("System ({0})", &[system_language_name()]);
                        if ui.selectable_value(&mut self.config.language, "system".to_string(), sys).changed() {
                            changed = true;
                        }
                        for &(c, n) in LANGUAGES {
                            if ui.selectable_value(&mut self.config.language, c.to_string(), n).changed() {
                                changed = true;
                            }
                        }
                    });
                ui.add_space(10.0);
                ui.label(RichText::new("Refresh interval").strong().color(TEXT_PRI).size(12.5));
                ui.horizontal(|ui| {
                    for s in [5u64, 10, 15, 30, 60] {
                        if ui.selectable_label(self.config.refresh_interval == s, format!("{s} s")).clicked() {
                            self.config.refresh_interval = s;
                            changed = true;
                        }
                    }
                });

                ui.add_space(10.0);
                let mut permanent_tray = self.config.permanent_tray;
                if ui.checkbox(&mut permanent_tray, tr("Permanent tray icon")).changed() {
                    self.tray_error = None;
                    if permanent_tray {
                        if self.tray.is_none() {
                            self.tray = AppTray::new();
                        }
                        if self.tray.is_some() {
                            self.config.permanent_tray = true;
                            changed = true;
                        } else {
                            self.tray_error = Some(tr("Could not update the tray setting."));
                        }
                    } else {
                        let clear_autostart = has_run_entry(RUN_VALUE);
                        if clear_autostart && set_autostart_enabled(RUN_VALUE, false).is_err() {
                            self.tray_error = Some(tr("Could not update the tray setting."));
                        } else {
                            self.autostart_in_tray = false;
                            self.config.permanent_tray = false;
                            self.tray = None;
                            changed = true;
                        }
                    }
                }
                ui.label(
                    RichText::new(tr("Keep the app icon in the system tray when the window is closed."))
                        .color(TEXT_DIM)
                        .size(11.0),
                );

                ui.add_space(6.0);
                let mut autostart = self.autostart_in_tray;
                if ui.checkbox(&mut autostart, tr("Autostart as tray icon")).changed() {
                    self.tray_error = None;
                    if autostart {
                        if self.tray.is_none() {
                            self.tray = AppTray::new();
                        }
                        if self.tray.is_none() {
                            self.tray_error = Some(tr("Could not update the tray setting."));
                        } else if set_autostart_enabled(RUN_VALUE, true).is_err() {
                            if !self.config.permanent_tray {
                                self.tray = None;
                            }
                            self.tray_error = Some(tr("Could not update the tray setting."));
                        } else {
                            self.autostart_in_tray = true;
                            if !self.config.permanent_tray {
                                self.config.permanent_tray = true;
                                changed = true;
                            }
                        }
                    } else if set_autostart_enabled(RUN_VALUE, false).is_err() {
                        self.tray_error = Some(tr("Could not update the tray setting."));
                    } else {
                        self.autostart_in_tray = false;
                    }
                }
                ui.label(
                    RichText::new(tr("Start silently in the system tray when signing in to Windows."))
                        .color(TEXT_DIM)
                        .size(11.0),
                );
                if let Some(ref err) = self.tray_error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(err).color(COL_WEAK).size(11.0));
                }
            });
        if changed {
            self.save_config();
        }
    }
}

fn draw_sparkline(ui: &mut Ui, rx: &[f64], tx: &[f64], height: f32) {
    let w = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, height), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 3.0, Color32::from_rgb(18, 18, 22));
    let max_v = rx
        .iter()
        .chain(tx.iter())
        .copied()
        .fold(1024.0_f64, f64::max);
    let plot = |series: &[f64], col: Color32| {
        if series.len() < 2 {
            return;
        }
        let step = w / (series.len() - 1) as f32;
        let pts: Vec<egui::Pos2> = series
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                let frac = (v / max_v).clamp(0.0, 1.0) as f32;
                egui::pos2(rect.left() + i as f32 * step, rect.bottom() - frac * (height - 4.0) - 2.0)
            })
            .collect();
        p.add(egui::Shape::line(pts, Stroke::new(1.5_f32, col)));
    };
    plot(rx, COL_GOOD);
    plot(tx, COL_CYAN);
}

fn apply_visuals(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = BG;
    visuals.panel_fill = BG;
    visuals.faint_bg_color = SURFACE;
    visuals.extreme_bg_color = BG;
    visuals.override_text_color = Some(TEXT_PRI);
    ctx.set_visuals(visuals);
}

#[cfg(windows)]
fn enable_dark_titlebar(cc: &eframe::CreationContext<'_>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
    if let Ok(handle) = cc.window_handle() {
        if let RawWindowHandle::Win32(h) = handle.as_raw() {
            let hwnd = h.hwnd.get() as *mut std::ffi::c_void;
            let enabled: i32 = 1;
            unsafe {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                    &enabled as *const i32 as *const std::ffi::c_void,
                    std::mem::size_of::<i32>() as u32,
                );
            }
        }
    }
}

#[cfg(not(windows))]
fn enable_dark_titlebar(_cc: &eframe::CreationContext<'_>) {}
