#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod collector;
mod i18n;
mod model;
mod tray;
mod tray_autostart;
#[cfg(windows)]
mod tray_theme;
mod ui;

use std::sync::{Arc, Mutex};

use egui::IconData;

use crate::collector::spawn_collector;
use crate::i18n::set_language;
use crate::model::Config;
use crate::tray::{render_wifi_rgba, TrayVisualState};
use crate::ui::WlanMonitorApp;

fn main() -> eframe::Result<()> {
    #[cfg(windows)]
    tray_theme::follow_windows();
    let start_in_tray = std::env::args().any(|a| a == "--tray");
    if tray_autostart::activate_existing_instance("wlan-monitor", start_in_tray) {
        return Ok(());
    }
    let config = Config::load();
    set_language(&config.language);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Maprisma WLAN Monitor")
            .with_inner_size([520.0, 680.0])
            .with_min_inner_size([400.0, 460.0])
            .with_visible(!start_in_tray)
            .with_icon(Arc::new(IconData {
                rgba: render_wifi_rgba(TrayVisualState::Good),
                width: 32,
                height: 32,
            })),
        ..Default::default()
    };

    let shared = Arc::new(Mutex::new(None));
    let shared_for_app = Arc::clone(&shared);

    eframe::run_native(
        "Maprisma WLAN Monitor",
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            let collector = spawn_collector(
                config.clone(),
                shared,
                Box::new(move || ctx.request_repaint()),
            );
            Ok(Box::new(WlanMonitorApp::new(
                cc,
                config,
                shared_for_app,
                collector,
                start_in_tray,
            )))
        }),
    )
}
