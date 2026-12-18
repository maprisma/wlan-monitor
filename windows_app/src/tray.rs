#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    ToggleWindow,
    Rescan,
    OpenRouter,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayVisualState {
    Disconnected,
    Good,
    Fair,
    Weak,
}

pub fn render_wifi_rgba(state: TrayVisualState) -> Vec<u8> {
    const S: usize = 32;
    let mut px = vec![0u8; S * S * 4];
    let (r, g, b, a): (u8, u8, u8, u8) = match state {
        TrayVisualState::Disconnected => (130, 135, 145, 210),
        TrayVisualState::Good => (102, 204, 134, 255),
        TrayVisualState::Fair => (235, 188, 72, 255),
        TrayVisualState::Weak => (235, 92, 76, 255),
    };
    let set = |px: &mut [u8], x: usize, y: usize, col: (u8, u8, u8, u8)| {
        if x < S && y < S {
            let i = (y * S + x) * 4;
            px[i] = col.0;
            px[i + 1] = col.1;
            px[i + 2] = col.2;
            px[i + 3] = col.3;
        }
    };
    let cx = 15.5_f32;
    let cy = 24.5_f32;
    for y in 0..S {
        for x in 0..S {
            let dx = x as f32 - cx;
            let dy = cy - y as f32;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= 2.4 {
                set(&mut px, x, y, (r, g, b, a));
                continue;
            }
            if dy > 0.0 && dx.abs() <= dy * 1.15 {
                let on_arc = (dist - 7.5).abs() <= 1.25
                    || (dist - 13.0).abs() <= 1.25
                    || (dist - 18.5).abs() <= 1.25;
                if on_arc {
                    set(&mut px, x, y, (r, g, b, a));
                }
            }
        }
    }
    px
}

#[cfg(not(windows))]
pub struct AppTray;

#[cfg(not(windows))]
impl AppTray {
    pub fn new() -> Option<Self> {
        None
    }
    pub fn update(&mut self, _state: TrayVisualState, _tooltip: &str) {}
    pub fn poll_actions(&self) -> Vec<TrayAction> {
        Vec::new()
    }
}

#[cfg(windows)]
mod imp {
    use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    use super::{render_wifi_rgba, TrayAction, TrayVisualState};

    pub struct AppTray {
        tray: TrayIcon,
        last_state: TrayVisualState,
        last_tooltip: String,
    }

    impl AppTray {
        pub fn new() -> Option<Self> {
            let menu = Menu::new();
            let _ = menu.append(&MenuItem::with_id(MenuId::new("open"), "Open Maprisma WLAN Monitor", true, None));
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&MenuItem::with_id(MenuId::new("rescan"), "Rescan network", true, None));
            let _ = menu.append(&MenuItem::with_id(MenuId::new("router"), "Open router web page", true, None));
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&MenuItem::with_id(MenuId::new("quit"), "Quit", true, None));

            let icon = Icon::from_rgba(render_wifi_rgba(TrayVisualState::Disconnected), 32, 32).ok()?;
            let tooltip = "Maprisma WLAN Monitor".to_string();
            let tray = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip(&tooltip)
                .with_icon(icon)
                .build()
                .ok()?;

            Some(Self {
                tray,
                last_state: TrayVisualState::Disconnected,
                last_tooltip: tooltip,
            })
        }

        pub fn update(&mut self, state: TrayVisualState, tooltip: &str) {
            if state != self.last_state {
                if let Ok(icon) = Icon::from_rgba(render_wifi_rgba(state), 32, 32) {
                    let _ = self.tray.set_icon(Some(icon));
                    self.last_state = state;
                }
            }
            if tooltip != self.last_tooltip {
                let _ = self.tray.set_tooltip(Some(tooltip));
                self.last_tooltip = tooltip.to_string();
            }
        }

        pub fn poll_actions(&self) -> Vec<TrayAction> {
            let mut actions = Vec::new();
            while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = ev
                {
                    actions.push(TrayAction::ToggleWindow);
                }
            }
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                match ev.id.0.as_str() {
                    "open" => actions.push(TrayAction::ToggleWindow),
                    "rescan" => actions.push(TrayAction::Rescan),
                    "router" => actions.push(TrayAction::OpenRouter),
                    "quit" => actions.push(TrayAction::Quit),
                    _ => {}
                }
            }
            actions
        }
    }
}

#[cfg(windows)]
pub use imp::AppTray;
