use maprisma_wlan_monitor::i18n::{self, tr};
mod model;
use maprisma_kit_tray::{
    Event, Look, MenuItem, Tray,
    watch::{FileStamp, NameWatch},
    window::AppWindow,
};
use maprisma_wlan_monitor::{APP_NAME, ICON, WINDOW_BUS, icon_for, script_path};
use model::Action;
use std::{sync::Arc, time::Duration};
use tokio::sync::mpsc;
use zbus::Connection;

const TRAY_NAME: &str = "io.github.ubruckhaus.CosmicMaprismaWlanMonitor.Tray";

/// The app's menu (with its actions) as the shared tray shows it.
fn menu_of(item: &model::Item) -> MenuItem {
    let entry = if item.separator { MenuItem::separator(item.id) } else { MenuItem::item(item.id, item.label.clone()) };
    entry.enabled(item.enabled).children(item.children.iter().map(menu_of).collect())
}

fn look(tooltip: String, connected: bool) -> Look {
    Look {
        id: "maprisma-wlan-monitor".into(),
        title: tr(APP_NAME).into(),
        icon_name: icon_for(connected).into(),
        attention_icon_name: ICON.into(),
        tooltip_icon: ICON.into(),
        tooltip_title: tr(APP_NAME).into(),
        tooltip_body: tooltip,
        menu: menu_of(&model::menu()),
        ..Default::default()
    }
}

/// Menu, title and tooltip again (the language changed); `tooltip` None keeps the shown text.
async fn relabel(tray: &Tray, tooltip: Option<String>) -> zbus::Result<()> {
    let (menu, title) = (menu_of(&model::menu()), tr(APP_NAME).to_string());
    tray.update(|l| {
        l.menu = menu;
        l.title = title.clone();
        l.tooltip_title = title;
        if let Some(tooltip) = tooltip {
            l.tooltip_body = tooltip;
        }
    })
    .await
}

/// What a tray event does: left and middle click both open or close the window, a menu entry
/// its action in [menu] (the app's menu as shown).
fn action_of(event: Event, menu: &model::Item) -> Option<Action> {
    match event {
        Event::Activate { .. } | Event::SecondaryActivate { .. } => Some(Action::Activate),
        Event::Menu(id) => menu.activate(id),
        _ => None,
    }
}

/// What the tray's own collector does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CollectorStep {
    Start,
    Stop,
    Keep,
}

/// The tray runs the collector while no window is open (an open window runs its own), so
/// discovery and new-device alerts go on after the window closes, as with COSMIC's applet.
fn collector_step(window_open: bool, running: bool) -> CollectorStep {
    match (window_open, running) {
        (false, false) => CollectorStep::Start,
        (true, true) => CollectorStep::Stop,
        _ => CollectorStep::Keep,
    }
}

/// The collector with its snapshots on a pipe: they feed the tooltip, so no extra Python
/// process is needed for it while the collector runs.
fn spawn_collector() -> Option<tokio::process::Child> {
    let script = script_path("wlan-monitor.py")?;
    let mut command = tokio::process::Command::new("python3");
    command
        .arg("-I")
        .arg(script)
        // No commands: it stays in its "panel closed" pace.
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    // Ends with the tray, also when the tray is killed.
    unsafe {
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    command.spawn().ok()
}

/// The parts of a collector snapshot the tooltip shows, in the shape `read_status` prints.
/// An error line (the collector failed this round but keeps running) shows "Status
/// unavailable", as a failed read did before; other lines are `None`.
fn snapshot_status(snapshot: &serde_json::Value) -> Option<serde_json::Value> {
    if snapshot.get("error").is_some() && snapshot.get("active").is_none() {
        return Some(serde_json::json!({ "message": "Status unavailable" }));
    }
    let active = snapshot.get("active")?.as_bool()?;
    let mut status = serde_json::json!({ "active": active });
    if active && let Some(link) = snapshot["link"].as_object() {
        let field = |key: &str| link.get(key).cloned().unwrap_or_default();
        status["iface"] = field("iface");
        // The collector names a wired link "Ethernet"; the tooltip shows its interface.
        if link.get("is_wireless").and_then(serde_json::Value::as_bool) == Some(true) {
            status["ssid"] = field("ssid");
            status["quality"] = field("quality");
        }
        status["vpn"] = field("vpn");
    }
    Some(status)
}

/// Forwards the tooltip data of each collector snapshot, only when it changed.
fn forward_snapshots(
    stdout: tokio::process::ChildStdout,
    status: mpsc::Sender<serde_json::Value>,
    reported: Arc<std::sync::atomic::AtomicBool>,
) {
    use tokio::io::AsyncBufReadExt;
    tokio::spawn(async move {
        let mut lines = tokio::io::BufReader::new(stdout).lines();
        let mut last = None;
        // Always drained, so the collector never blocks on a full pipe.
        while let Ok(Some(line)) = lines.next_line().await {
            let Some(current) = serde_json::from_str::<serde_json::Value>(&line)
                .ok()
                .as_ref()
                .and_then(snapshot_status)
            else {
                continue;
            };
            reported.store(true, std::sync::atomic::Ordering::Relaxed);
            if last.as_ref() != Some(&current) {
                last = Some(current.clone());
                if status.send(current).await.is_err() {
                    break;
                }
            }
        }
    });
}

async fn child_exit(child: &mut Option<tokio::process::Child>) {
    match child {
        Some(running) => {
            let _ = running.wait().await;
        }
        None => std::future::pending().await,
    }
}

/// Runs the collector while no window is open and feeds the tooltip from it. Without a
/// running collector (window open, collector missing or failing) the tooltip is read the
/// old way every 10 s. The window is followed by bus signals, not polled.
async fn background_collector(connection: Connection, status: mpsc::Sender<serde_json::Value>) {
    const RESTART: Duration = Duration::from_secs(3);
    let mut window = loop {
        match NameWatch::new(&connection, WINDOW_BUS).await {
            Ok(window) => break window,
            Err(_) => tokio::time::sleep(RESTART).await,
        }
    };
    let mut window_open = window.owner().await.is_some();
    // The collector's first snapshot can take several seconds (a sweep on trusted
    // networks): one quick read meanwhile, only when the first collector really started
    // (otherwise the fallback reads at once), dropped if anything else reported first.
    let reported = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut quick_read = true;
    let mut child: Option<tokio::process::Child> = None;
    let mut restart_at = tokio::time::Instant::now();
    let mut fallback = tokio::time::interval(Duration::from_secs(10));
    fallback.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        match collector_step(window_open, child.is_some()) {
            CollectorStep::Start if tokio::time::Instant::now() >= restart_at => {
                child = spawn_collector();
                match child.as_mut().and_then(|c| c.stdout.take()) {
                    Some(stdout) => {
                        forward_snapshots(stdout, status.clone(), reported.clone());
                        if std::mem::take(&mut quick_read) {
                            let (status, reported) = (status.clone(), reported.clone());
                            tokio::spawn(async move {
                                let first = read_status().await;
                                if !reported.load(std::sync::atomic::Ordering::Relaxed) {
                                    let _ = status.send(first).await;
                                }
                            });
                        }
                    }
                    None => restart_at = tokio::time::Instant::now() + RESTART,
                }
            }
            CollectorStep::Stop => {
                if let Some(mut running) = child.take() {
                    let _ = running.kill().await;
                }
            }
            _ => {}
        }
        let idle = child.is_none();
        tokio::select! {
            owner = window.next() => window_open = owner.is_some(),
            _ = child_exit(&mut child) => {
                child = None; // it ended: started again after a pause
                restart_at = tokio::time::Instant::now() + RESTART;
            }
            _ = tokio::time::sleep_until(restart_at), if idle && !window_open => {}
            _ = fallback.tick(), if idle => {
                let current = read_status().await;
                reported.store(true, std::sync::atomic::Ordering::Relaxed);
                if status.send(current).await.is_err() {
                    return;
                }
            }
        }
    }
}

/// Tooltip text and whether a link is up, from collector data or a fixed message.
fn status_text(status: &serde_json::Value) -> (String, bool) {
    match status["message"].as_str() {
        Some("Collector not installed") => (tr("Collector not installed").into(), false),
        Some(_) => (tr("Status unavailable").into(), false),
        None => (model::tooltip(status), status["active"].as_bool() == Some(true)),
    }
}

// Read only the collector's interface/signal/VPN helpers for the tooltip. Never construct its
// Monitor or run --once here: discovery runs in background_collector (or the open window).
/// Tooltip data while the tray's collector does not run.
async fn read_status() -> serde_json::Value {
    let Some(script) = script_path("wlan-monitor.py") else {
        return serde_json::json!({ "message": "Collector not installed" });
    };
    let code = r#"import importlib.util,json,sys
spec=importlib.util.spec_from_file_location('wlan',sys.argv[1])
m=importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)
n=m.detect_interface({})
d={'active': bool(n)}
if n:
 d.update(m.wireless_details(n['iface']) if n['is_wireless'] else {})
 d['iface']=n['iface']
 d['vpn']=m.detect_vpn(n['iface'])
print(json.dumps(d))
"#;
    let mut command = tokio::process::Command::new("python3");
    command
        .args(["-I", "-B", "-c", code])
        .arg(script)
        .kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(8), command.output()).await {
        Ok(Ok(output)) if output.status.success() => serde_json::from_slice::<serde_json::Value>(&output.stdout)
            .unwrap_or_else(|_| serde_json::json!({ "message": "Status unavailable" })),
        _ => serde_json::json!({ "message": "Status unavailable" }),
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // One tray per session: a second one ends here.
    let Some((tray, mut events)) = maprisma_kit_tray::start(TRAY_NAME, look(tr("Checking connection…").into(), false)).await? else {
        return Ok(());
    };
    let window = AppWindow::sibling(WINDOW_BUS, "/Window", WINDOW_BUS, "maprisma-wlan-monitor", &["--window"]);
    let (status_tx, mut status_rx) = mpsc::channel(1);
    tokio::spawn(background_collector(tray.connection().clone(), status_tx));
    let mut status = serde_json::Value::Null;
    // The language may change in the window's Settings: only a changed file rebuilds the menu.
    let mut language = FileStamp::new(i18n::settings_path());
    let mut language_tick = tokio::time::interval(Duration::from_secs(2));
    language_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            Some(current) = status_rx.recv() => {
                status = current;
                let (tooltip, connected) = status_text(&status);
                tray.update(|l| {
                    l.icon_name = icon_for(connected).into();
                    l.tooltip_body = tooltip;
                })
                .await?;
            }
            _ = language_tick.tick() => {
                if !language.changed() {
                    continue;
                }
                let tooltip = (!status.is_null()).then(|| status_text(&status).0);
                relabel(&tray, tooltip).await?;
            }
            Some(event) = events.recv() => {
                match action_of(event, &model::menu()) {
                    Some(Action::Language(index)) => {
                        if let Some((code, _)) = i18n::choices().get(index as usize) {
                            let tooltip = if i18n::save_language(code).is_err() {
                                Some(tr("Could not save the language setting.").into())
                            } else {
                                (!status.is_null()).then(|| status_text(&status).0)
                            };
                            language.changed(); // our own write: already applied here
                            relabel(&tray, tooltip).await?;
                        }
                    }
                    Some(Action::Quit) => return Ok(()),
                    Some(Action::Open) => window.open(tray.connection()).await,
                    Some(Action::Activate) => window.toggle(tray.connection()).await,
                    None => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_shared_menu_mirrors_the_apps() {
        let ours = model::menu();
        let shown = menu_of(&ours);
        assert_eq!(shown.children.len(), ours.children.len());
        for id in [1, 2, 3, 10] {
            let (a, b) = (shown.find(id).unwrap(), ours.find(id).unwrap());
            assert_eq!((a.label.as_str(), a.enabled, a.kind == maprisma_kit_tray::Kind::Separator), (b.label.as_str(), b.enabled, b.separator), "{id}");
        }
        assert!(shown.find(2).unwrap().enabled);
        assert_eq!(shown.find(3).unwrap().children.len(), ours.find(3).unwrap().children.len());
        assert_eq!(shown.find(10).unwrap().label, ours.find(10).unwrap().label);
        // Clicks map back to the app's actions.
        assert_eq!(ours.activate(1), Some(Action::Open));
        assert_eq!(ours.activate(2), Some(Action::Quit));
        assert_eq!(ours.activate(10), Some(Action::Language(0)));
        assert_eq!(ours.activate(99), None);
    }
    #[test]
    fn events_map_to_the_old_actions() {
        let menu = model::menu();
        assert_eq!(action_of(Event::Activate { x: 1, y: 2 }, &menu), Some(Action::Activate));
        assert_eq!(action_of(Event::SecondaryActivate { x: 1, y: 2 }, &menu), Some(Action::Activate));
        assert_eq!(action_of(Event::Menu(1), &menu), Some(Action::Open));
        assert_eq!(action_of(Event::Menu(2), &menu), Some(Action::Quit));
        assert_eq!(action_of(Event::Menu(10), &menu), Some(Action::Language(0)));
        assert_eq!(action_of(Event::Menu(3), &menu), None);
        assert_eq!(action_of(Event::Menu(99), &menu), None);
        assert_eq!(action_of(Event::Scroll { delta: 1, orientation: "vertical".into() }, &menu), None);
        assert_eq!(action_of(Event::MenuOpened(0), &menu), None);
        assert_eq!(action_of(Event::MenuClosed(0), &menu), None);
    }
    #[test]
    fn the_look_starts_checking_with_the_off_icon() {
        let l = look("x".into(), false);
        assert_eq!(l.id, "maprisma-wlan-monitor");
        assert_eq!((l.icon_name.as_str(), l.attention_icon_name.as_str(), l.tooltip_icon.as_str(), l.tooltip_body.as_str()), (icon_for(false), ICON, ICON, "x"));
        assert_eq!(look(String::new(), true).icon_name, icon_for(true));
        assert_eq!(l.status, maprisma_kit_tray::Status::Active);
    }
    #[test]
    fn collector_runs_only_while_no_window_is_open() {
        assert_eq!(collector_step(false, false), CollectorStep::Start);
        assert_eq!(collector_step(false, true), CollectorStep::Keep);
        assert_eq!(collector_step(true, true), CollectorStep::Stop);
        assert_eq!(collector_step(true, false), CollectorStep::Keep);
    }
    #[test]
    fn collector_snapshots_give_the_same_tooltip() {
        use serde_json::json;
        // As `read_status` prints it for the same link.
        let wifi = json!({"active": true, "iface": "wlan0", "ssid": "Home", "quality": 80, "vpn": {"name": "WireGuard"}});
        let snapshot = json!({"active": true, "devices": [], "link": {"iface": "wlan0", "is_wireless": true,
            "ssid": "Home", "quality": 80, "signal_dbm": -50, "vpn": {"name": "WireGuard", "iface": "wg0"}}});
        assert_eq!(status_text(&snapshot_status(&snapshot).unwrap()), status_text(&wifi));
        let wired = json!({"active": true, "iface": "eth0", "vpn": null});
        let snapshot = json!({"active": true, "link": {"iface": "eth0", "is_wireless": false,
            "ssid": "Ethernet", "quality": null, "vpn": null}});
        assert_eq!(status_text(&snapshot_status(&snapshot).unwrap()), status_text(&wired));
        assert_eq!(status_text(&wired).0, "eth0");
        let off = snapshot_status(&json!({"active": false, "link": null})).unwrap();
        assert_eq!(status_text(&off), (tr("Not connected").into(), false));
        // A collector that keeps failing must not leave the old status up.
        let failed = snapshot_status(&json!({"error": "boom"})).expect("error lines count");
        assert_eq!(status_text(&failed), (tr("Status unavailable").into(), false));
        assert!(snapshot_status(&json!({"event": "progress"})).is_none());
        assert_eq!(status_text(&json!({"message": "Status unavailable"})).0, tr("Status unavailable"));
    }
}
