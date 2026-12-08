use maprisma_wlan_monitor::i18n::{self, tr};
mod model;
mod watch;
use maprisma_kit::present;
use maprisma_wlan_monitor::{APP_NAME, ICON, WINDOW_BUS, icon_for, script_path};
use model::Action;
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::{Mutex, mpsc};
use zbus::{
    Connection,
    object_server::SignalEmitter,
    zvariant::{OwnedObjectPath, OwnedValue, Value as Variant},
};

const TRAY_NAME: &str = "io.github.ubruckhaus.CosmicMaprismaWlanMonitor.Tray";
type Props = HashMap<String, OwnedValue>;
type Layout = (i32, Props, Vec<OwnedValue>);
type Pixmaps = Vec<(i32, i32, Vec<u8>)>;
struct State {
    tooltip: String,
    connected: bool,
    menu: model::Item,
    revision: u32,
}
impl State {
    fn status(&self) -> &'static str {
        "Active"
    }
    fn tooltip(&self) -> String {
        self.tooltip.clone()
    }
}
type Shared = Arc<Mutex<State>>;
#[derive(Clone)]
struct Menu {
    state: Shared,
    tx: mpsc::UnboundedSender<Action>,
}
fn owned<T: Into<Variant<'static>>>(value: T) -> OwnedValue {
    OwnedValue::try_from(value.into()).unwrap()
}
fn properties(item: &model::Item, names: &[String]) -> Props {
    let mut props = Props::new();
    props.insert("label".into(), owned(item.label.clone()));
    props.insert("enabled".into(), owned(item.enabled));
    props.insert("visible".into(), owned(true));
    if !item.children.is_empty() {
        props.insert("children-display".into(), owned("submenu"));
    }
    if item.separator {
        props.insert("type".into(), owned("separator"));
    }
    if !names.is_empty() {
        props.retain(|key, _| names.contains(key));
    }
    props
}
fn layout(item: &model::Item, depth: i32, names: &[String]) -> Layout {
    (
        item.id,
        properties(item, names),
        if depth == 0 {
            vec![]
        } else {
            item.children
                .iter()
                .map(|c| {
                    OwnedValue::try_from(Variant::new(layout(
                        c,
                        if depth < 0 { -1 } else { depth - 1 },
                        names,
                    )))
                    .unwrap()
                })
                .collect()
        },
    )
}
impl Menu {
    async fn dispatch(&self, id: i32, event: &str) -> bool {
        let s = self.state.lock().await;
        let menu = s.menu.clone();
        let Some(item) = menu.find(id) else {
            return false;
        };
        if event == "clicked" {
            if let Some(action) = menu.activate(item.id) {
                let _ = self.tx.send(action);
            }
        }
        true
    }
}
#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }
    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }
    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }
    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        vec![]
    }
    async fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        property_names: Vec<String>,
    ) -> zbus::fdo::Result<(u32, Layout)> {
        let s = self.state.lock().await;
        let menu = s.menu.clone();
        let item = menu
            .find(parent_id)
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs("Unknown menu ID".into()))?;
        Ok((s.revision, layout(item, recursion_depth, &property_names)))
    }
    async fn get_group_properties(
        &self,
        ids: Vec<i32>,
        property_names: Vec<String>,
    ) -> Vec<(i32, Props)> {
        let s = self.state.lock().await;
        let menu = s.menu.clone();
        ids.iter()
            .filter_map(|id| {
                menu.find(*id)
                    .map(|i| (*id, properties(i, &property_names)))
            })
            .collect()
    }
    async fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<OwnedValue> {
        let s = self.state.lock().await;
        let menu = s.menu.clone();
        menu.find(id)
            .and_then(|i| properties(i, &[]).remove(&name))
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs("Unknown menu property".into()))
    }
    async fn event(&self, id: i32, event_id: String, _data: OwnedValue, _timestamp: u32) {
        self.dispatch(id, &event_id).await;
    }
    async fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
        let mut errors = vec![];
        for (id, event, _, _) in events {
            if !self.dispatch(id, &event).await {
                errors.push(id);
            }
        }
        errors
    }
    async fn about_to_show(&self, _id: i32) -> bool {
        false
    }
    async fn about_to_show_group(&self, ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        let s = self.state.lock().await;
        let menu = s.menu.clone();
        (
            vec![],
            ids.into_iter()
                .filter(|id| menu.find(*id).is_none())
                .collect(),
        )
    }
    #[zbus(signal)]
    async fn layout_updated(
        emitter: &SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;
}
struct Tray {
    state: Shared,
    tx: mpsc::UnboundedSender<Action>,
}
#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Tray {
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }
    #[zbus(property)]
    fn id(&self) -> &str {
        "maprisma-wlan-monitor"
    }
    #[zbus(property)]
    fn title(&self) -> &str {
        tr(APP_NAME)
    }
    #[zbus(property)]
    async fn status(&self) -> &str {
        self.state.lock().await.status()
    }
    #[zbus(property)]
    fn window_id(&self) -> u32 {
        0
    }
    #[zbus(property)]
    async fn icon_name(&self) -> &str {
        icon_for(self.state.lock().await.connected)
    }
    #[zbus(property)]
    fn icon_pixmap(&self) -> Pixmaps {
        vec![]
    }
    #[zbus(property)]
    fn overlay_icon_name(&self) -> &str {
        ""
    }
    #[zbus(property)]
    fn overlay_icon_pixmap(&self) -> Pixmaps {
        vec![]
    }
    #[zbus(property)]
    fn attention_icon_name(&self) -> &str {
        ICON
    }
    #[zbus(property)]
    fn attention_icon_pixmap(&self) -> Pixmaps {
        vec![]
    }
    #[zbus(property)]
    fn attention_movie_name(&self) -> &str {
        ""
    }
    #[zbus(property)]
    async fn tool_tip(&self) -> (String, Pixmaps, String, String) {
        (
            ICON.into(),
            vec![],
            tr(APP_NAME).into(),
            self.state.lock().await.tooltip(),
        )
    }
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from("/MenuBar").unwrap()
    }
    fn activate(&self, _x: i32, _y: i32) {
        let _ = self.tx.send(Action::Activate);
    }
    fn secondary_activate(&self, _x: i32, _y: i32) {
        let _ = self.tx.send(Action::Activate);
    }
    fn context_menu(&self, _x: i32, _y: i32) {} // The host displays the exported Menu.
    fn scroll(&self, _delta: i32, _orientation: String) {}
    #[zbus(signal)]
    async fn new_status(emitter: &SignalEmitter<'_>, status: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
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
        match watch::NameWatch::new(&connection, WINDOW_BUS).await {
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
/// A window this tray started is still running (it may not have claimed its name yet).
static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The open window's connection. A window this tray just started gets up to 2 s to claim its
/// name, so a second click while it is starting closes it instead of being lost.
async fn window_owner(dbus: &zbus::fdo::DBusProxy<'_>) -> Option<zbus::names::OwnedUniqueName> {
    for _ in 0..40 {
        if let Ok(owner) = dbus.get_name_owner(WINDOW_BUS.try_into().ok()?).await {
            return Some(owner);
        }
        if !STARTED.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    None
}
async fn window_action(
    connection: &Connection,
    toggle: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let dbus = zbus::fdo::DBusProxy::new(connection).await?;
    if let Some(owner) = window_owner(&dbus).await {
        if toggle {
            let proxy = zbus::Proxy::new(connection, owner.as_str(), "/Window", WINDOW_BUS).await?;
            proxy.call::<_, _, ()>("Close", &()).await?;
        } else {
            // "Open": a minimized or hidden window comes to the front.
            present::present(connection, owner.as_str()).await;
        }
    } else {
        let executable = std::env::current_exe()?.with_file_name("maprisma-wlan-monitor");
        let mut child = tokio::process::Command::new(executable)
            .arg("--window")
            .stdin(std::process::Stdio::null())
            .spawn()?;
        STARTED.store(true, std::sync::atomic::Ordering::Relaxed);
        tokio::spawn(async move {
            let _ = child.wait().await;
            STARTED.store(false, std::sync::atomic::Ordering::Relaxed);
        });
    }
    Ok(())
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let initial = State {
        tooltip: tr("Checking connection…").into(),
        connected: false,
        menu: model::menu(),
        revision: 1,
    };
    let state = Arc::new(Mutex::new(initial));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let connection = zbus::connection::Builder::session()?
        .serve_at(
            "/StatusNotifierItem",
            Tray {
                state: state.clone(),
                tx: tx.clone(),
            },
        )?
        .serve_at(
            "/MenuBar",
            Menu {
                state: state.clone(),
                tx,
            },
        )?
        .build()
        .await?;
    // One tray per session: a second one ends here (zbus would otherwise
    // queue the name request and keep running).
    match connection
        .request_name_with_flags(
            TRAY_NAME,
            zbus::fdo::RequestNameFlags::DoNotQueue.into(),
        )
        .await
    {
        Ok(_) => {}
        Err(zbus::Error::NameTaken) => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    // Registers now and again whenever a StatusNotifierWatcher appears (Plasma starting after
    // us, panel or shell restarts), driven by NameOwnerChanged instead of polling.
    tokio::spawn(watch::keep_registered(connection.clone(), TRAY_NAME));
    let (status_tx, mut status_rx) = mpsc::channel(1);
    tokio::spawn(background_collector(connection.clone(), status_tx));
    let mut status = serde_json::Value::Null;
    // The language may change in the window's Settings: only a changed file rebuilds the menu.
    let mut language = watch::FileStamp::new(i18n::settings_path());
    let mut language_tick = tokio::time::interval(Duration::from_secs(2));
    language_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            Some(current) = status_rx.recv() => {
                status = current;
                let (tooltip, connected) = status_text(&status);
                let mut s = state.lock().await;
                if s.connected != connected {
                    s.connected = connected;
                    Tray::new_icon(&SignalEmitter::new(&connection, "/StatusNotifierItem")?).await?;
                }
                if s.tooltip != tooltip {
                    s.tooltip = tooltip;
                    drop(s);
                    Tray::new_tool_tip(&SignalEmitter::new(&connection, "/StatusNotifierItem")?).await?;
                }
            }
            _ = language_tick.tick() => {
                if !language.changed() {
                    continue;
                }
                let mut s = state.lock().await;
                let menu = model::menu();
                if s.menu != menu {
                    s.menu = menu; s.revision += 1;
                    Menu::layout_updated(&SignalEmitter::new(&connection, "/MenuBar")?, s.revision, 0).await?;
                }
                if !status.is_null() {
                    let tooltip = status_text(&status).0;
                    if s.tooltip != tooltip {
                        s.tooltip = tooltip;
                        drop(s);
                        Tray::new_tool_tip(&SignalEmitter::new(&connection, "/StatusNotifierItem")?).await?;
                    }
                }
            }
            Some(action) = rx.recv() => {
                match action {
                    Action::Language(index) => {
                        if let Some((code, _)) = i18n::choices().get(index as usize) {
                            let mut s = state.lock().await;
                            if i18n::save_language(code).is_err() {
                                s.tooltip = tr("Could not save the language setting.").into();
                            } else if !status.is_null() {
                                s.tooltip = status_text(&status).0;
                            }
                            language.changed(); // our own write: already applied here
                            s.menu = model::menu(); s.revision += 1;
                            Menu::layout_updated(&SignalEmitter::new(&connection, "/MenuBar")?, s.revision, 0).await?;
                            Tray::new_tool_tip(&SignalEmitter::new(&connection, "/StatusNotifierItem")?).await?;
                        }
                    }
                    Action::Quit => return Ok(()),
                    Action::Open | Action::Activate => {
                        if let Err(error) = window_action(&connection, action == Action::Activate).await {
                            eprintln!("Window: {error}");
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_signature_and_filter() {
        let menu = model::menu();
        assert_eq!(
            Variant::new(layout(&menu, -1, &[]))
                .value_signature()
                .to_string(),
            "(ia{sv}av)"
        );
        assert!(layout(&menu, 0, &[]).2.is_empty());
        assert_eq!(layout(&menu, 1, &[]).2.len(), 3);
        let props = properties(menu.find(1).unwrap(), &["label".into()]);
        assert_eq!(props.len(), 1);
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
    #[tokio::test]
    async fn menu_events() {
        let state = Arc::new(Mutex::new(State {
            tooltip: String::new(),
            connected: false,
            menu: model::menu(),
            revision: 1,
        }));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let menu = Menu { state, tx };
        menu.event(1, "hovered".into(), owned(0i32), 0).await;
        assert!(rx.try_recv().is_err());
        assert_eq!(
            menu.event_group(vec![
                (1, "clicked".into(), owned(0i32), 0),
                (2, "clicked".into(), owned(0i32), 0),
                (99, "clicked".into(), owned(0i32), 0)
            ])
            .await,
            vec![99]
        );
        assert_eq!(rx.try_recv().unwrap(), Action::Open);
        assert_eq!(rx.try_recv().unwrap(), Action::Quit);
    }
}
