#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    OpenWindow,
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
    pub fn register_window(
        _hwnd: isize,
        _ctx: egui::Context,
        _quit_flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
        _bg_dispatch: std::sync::Arc<dyn Fn(TrayAction) + Send + Sync>,
    ) {
    }
    pub fn update(&mut self, _state: TrayVisualState, _tooltip: &str) {}
    pub fn poll_actions(&self) -> Vec<TrayAction> {
        Vec::new()
    }
}

#[cfg(windows)]
mod imp {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};

    use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    use crate::tray_autostart::{hwnd_is_hidden, post_hwnd_close, wake_hwnd_quit, wake_hwnd_show};

    use super::{render_wifi_rgba, TrayAction, TrayVisualState};

    #[derive(Clone)]
    struct TrayMenuIds {
        id_open: MenuId,
        id_rescan: MenuId,
        id_router: MenuId,
        id_quit: MenuId,
    }

    #[derive(Default)]
    struct TrayRouter {
        hwnd: isize,
        ctx: Option<egui::Context>,
        ids: Option<TrayMenuIds>,
        queue: VecDeque<TrayAction>,
        quit_flag: Option<Arc<AtomicBool>>,
        bg_dispatch: Option<Arc<dyn Fn(TrayAction) + Send + Sync>>,
        suppress_next_up: bool,
    }

    static ROUTER: OnceLock<Mutex<TrayRouter>> = OnceLock::new();
    static HANDLERS_INSTALLED: OnceLock<()> = OnceLock::new();

    fn router() -> &'static Mutex<TrayRouter> {
        ROUTER.get_or_init(|| Mutex::new(TrayRouter::default()))
    }

    fn ensure_handlers_installed() {
        HANDLERS_INSTALLED.get_or_init(|| {
            TrayIconEvent::set_event_handler(Some(|ev: TrayIconEvent| {
                let is_down = matches!(
                    ev,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Down,
                        ..
                    }
                );
                let is_dbl = matches!(ev, TrayIconEvent::DoubleClick { button: MouseButton::Left, .. });
                let is_up = matches!(
                    ev,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                );
                if !is_down && !is_up && !is_dbl {
                    return;
                }
                let (hwnd, ctx) = {
                    let Ok(mut r) = router().lock() else {
                        return;
                    };
                    if r.ids.is_none() {
                        return;
                    }
                    if is_down {
                        r.suppress_next_up = false;
                        return;
                    }
                    let hidden = hwnd_is_hidden(r.hwnd);
                    if is_dbl {
                        r.suppress_next_up = true;
                        r.queue.retain(|a| !matches!(a, TrayAction::ToggleWindow));
                        r.queue.push_back(TrayAction::OpenWindow);
                        (r.hwnd, r.ctx.clone())
                    } else if r.suppress_next_up {
                        r.suppress_next_up = false;
                        return;
                    } else if hidden {
                        r.queue.push_back(TrayAction::OpenWindow);
                        (r.hwnd, r.ctx.clone())
                    } else {
                        r.queue.push_back(TrayAction::ToggleWindow);
                        (0, r.ctx.clone())
                    }
                };
                if hwnd != 0 {
                    wake_hwnd_show(hwnd);
                }
                if let Some(c) = ctx {
                    c.request_repaint();
                }
            }));

            MenuEvent::set_event_handler(Some(|ev: MenuEvent| {
                let (wake_hwnd, close_hwnd, bg, action, ctx) = {
                    let Ok(mut r) = router().lock() else {
                        return;
                    };
                    let Some(ref ids) = r.ids else {
                        return;
                    };
                    let act = if ev.id == ids.id_open {
                        TrayAction::OpenWindow
                    } else if ev.id == ids.id_rescan {
                        TrayAction::Rescan
                    } else if ev.id == ids.id_router {
                        TrayAction::OpenRouter
                    } else if ev.id == ids.id_quit {
                        TrayAction::Quit
                    } else {
                        return;
                    };
                    let hidden = hwnd_is_hidden(r.hwnd);
                    match act {
                        TrayAction::OpenWindow => {
                            r.suppress_next_up = false;
                            r.queue.push_back(act);
                            (r.hwnd, 0, None, act, r.ctx.clone())
                        }
                        TrayAction::Rescan | TrayAction::OpenRouter => {
                            if hidden {
                                (0, 0, r.bg_dispatch.clone(), act, None)
                            } else {
                                r.queue.push_back(act);
                                (0, 0, None, act, r.ctx.clone())
                            }
                        }
                        TrayAction::Quit => {
                            if let Some(ref flag) = r.quit_flag {
                                flag.store(true, Ordering::SeqCst);
                            }
                            r.queue.push_back(act);
                            (0, r.hwnd, None, act, r.ctx.clone())
                        }
                        TrayAction::ToggleWindow => (0, 0, None, act, r.ctx.clone()),
                    }
                };
                if let Some(cb) = bg {
                    cb(action);
                }
                if wake_hwnd != 0 {
                    wake_hwnd_show(wake_hwnd);
                }
                if close_hwnd != 0 {
                    if hwnd_is_hidden(close_hwnd) {
                        wake_hwnd_quit(close_hwnd);
                    }
                    post_hwnd_close(close_hwnd);
                }
                if let Some(c) = ctx {
                    c.request_repaint();
                }
            }));
        });
    }

    pub struct AppTray {
        tray: TrayIcon,
        last_state: TrayVisualState,
        last_tooltip: String,
    }

    impl Drop for AppTray {
        fn drop(&mut self) {
            if let Ok(mut r) = router().lock() {
                r.ids = None;
                r.queue.clear();
            }
        }
    }

    impl AppTray {
        pub fn register_window(
            hwnd: isize,
            ctx: egui::Context,
            quit_flag: Arc<AtomicBool>,
            bg_dispatch: Arc<dyn Fn(TrayAction) + Send + Sync>,
        ) {
            ensure_handlers_installed();
            if let Ok(mut r) = router().lock() {
                r.hwnd = hwnd;
                r.ctx = Some(ctx);
                r.quit_flag = Some(quit_flag);
                r.bg_dispatch = Some(bg_dispatch);
            }
        }

        pub fn new() -> Option<Self> {
            ensure_handlers_installed();
            let menu = Menu::new();
            let item_open = MenuItem::new("Open Maprisma WLAN Monitor", true, None);
            let item_rescan = MenuItem::new("Rescan network", true, None);
            let item_router = MenuItem::new("Open router web page", true, None);
            let item_quit = MenuItem::new("Quit", true, None);

            let ids = TrayMenuIds {
                id_open: item_open.id().clone(),
                id_rescan: item_rescan.id().clone(),
                id_router: item_router.id().clone(),
                id_quit: item_quit.id().clone(),
            };

            let _ = menu.append(&item_open);
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&item_rescan);
            let _ = menu.append(&item_router);
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&item_quit);

            let icon = Icon::from_rgba(render_wifi_rgba(TrayVisualState::Disconnected), 32, 32).ok()?;
            let tooltip = "Maprisma WLAN Monitor".to_string();
            let tray = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .with_tooltip(&tooltip)
                .with_icon(icon)
                .build()
                .ok()?;

            if let Ok(mut r) = router().lock() {
                r.ids = Some(ids);
            }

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
            let Ok(mut r) = router().lock() else {
                return Vec::new();
            };
            r.queue.drain(..).collect()
        }
    }
}

#[cfg(windows)]
pub use imp::AppTray;
