//! Cheap bus watching for the tray: one `DBusProxy` and a `NameOwnerChanged` signal stream
//! instead of creating a proxy and calling `GetNameOwner` every few seconds. Also a file
//! stamp so settings files are only re-read when they actually changed.
use futures_util::StreamExt;
use std::{path::PathBuf, time::Duration, time::SystemTime};
use zbus::{Connection, fdo::DBusProxy};

pub const WATCHER: &str = "org.kde.StatusNotifierWatcher";
/// Pace of the fallback poll (only used if the signal stream cannot be set up or ends) and of
/// retrying a failed registration.
const RETRY: Duration = Duration::from_secs(2);

/// Follows the owner of one well-known bus name.
pub struct NameWatch {
    dbus: DBusProxy<'static>,
    name: &'static str,
    changes: Option<zbus::fdo::NameOwnerChangedStream>,
}

impl NameWatch {
    /// Subscribes before anyone asks for the current owner, so no change is missed.
    pub async fn new(connection: &Connection, name: &'static str) -> zbus::Result<Self> {
        let dbus = DBusProxy::new(connection).await?;
        let changes = dbus
            .receive_name_owner_changed_with_args(&[(0, name)])
            .await
            .ok();
        Ok(Self { dbus, name, changes })
    }

    /// The current owner's unique name.
    pub async fn owner(&self) -> Option<String> {
        let name = self.name.try_into().ok()?;
        self.dbus
            .get_name_owner(name)
            .await
            .ok()
            .map(|owner| owner.to_string())
    }

    /// Waits for the next owner change and returns the new owner (`None`: the name is gone).
    /// Without a signal stream it falls back to polling the owner.
    pub async fn next(&mut self) -> Option<String> {
        if let Some(changes) = self.changes.as_mut() {
            while let Some(signal) = changes.next().await {
                if let Ok(args) = signal.args()
                    && args.name().as_str() == self.name
                {
                    return args.new_owner().as_ref().map(|owner| owner.to_string());
                }
            }
            self.changes = None; // stream ended: poll from now on
        }
        tokio::time::sleep(RETRY).await;
        self.owner().await
    }
}

/// Whether the item must (re-)register: a watcher runs and it is not the one we registered with.
pub fn should_register(owner: Option<&str>, registered: Option<&str>) -> bool {
    matches!(owner, Some(owner) if registered != Some(owner))
}

async fn register(connection: &Connection, owner: &str, item: &str) -> bool {
    let Ok(proxy) = zbus::Proxy::new(connection, owner, "/StatusNotifierWatcher", WATCHER).await
    else {
        return false;
    };
    proxy
        .call::<_, _, ()>("RegisterStatusNotifierItem", &(item,))
        .await
        .is_ok()
}

/// Registers `item` with the StatusNotifierWatcher now and again whenever a watcher appears
/// (Plasma started after us, panel/shell restarts). A failed registration is retried.
pub async fn keep_registered(connection: Connection, item: &'static str) {
    let mut watch = loop {
        match NameWatch::new(&connection, WATCHER).await {
            Ok(watch) => break watch,
            Err(_) => tokio::time::sleep(RETRY).await,
        }
    };
    let mut owner = watch.owner().await;
    let mut registered: Option<String> = None;
    loop {
        if owner.is_none() {
            registered = None;
        } else if should_register(owner.as_deref(), registered.as_deref()) {
            let current = owner.clone().unwrap_or_default();
            if register(&connection, &current, item).await {
                registered = Some(current);
            }
        }
        owner = if should_register(owner.as_deref(), registered.as_deref()) {
            tokio::select! {
                next = watch.next() => next,
                _ = tokio::time::sleep(RETRY) => owner,
            }
        } else {
            watch.next().await
        };
    }
}

/// Remembers a file's modification time; `changed` is true only after the file changed
/// (appeared, vanished or was written).
pub struct FileStamp {
    path: PathBuf,
    stamp: Option<SystemTime>,
}

impl FileStamp {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let stamp = Self::read(&path);
        Self { path, stamp }
    }
    fn read(path: &std::path::Path) -> Option<SystemTime> {
        std::fs::metadata(path).and_then(|m| m.modified()).ok()
    }
    pub fn changed(&mut self) -> bool {
        let stamp = Self::read(&self.path);
        if stamp == self.stamp {
            return false;
        }
        self.stamp = stamp;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn registers_only_with_a_new_watcher() {
        assert!(!should_register(None, None));
        assert!(!should_register(None, Some(":1.5")));
        assert!(should_register(Some(":1.5"), None));
        assert!(!should_register(Some(":1.5"), Some(":1.5")));
        assert!(should_register(Some(":1.9"), Some(":1.5")));
    }

    #[test]
    fn file_stamp_sees_writes_only() {
        let dir = std::env::temp_dir().join(format!("tray-stamp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        let _ = std::fs::remove_file(&file);
        let mut stamp = FileStamp::new(&file);
        assert!(!stamp.changed());
        std::fs::write(&file, "{}").unwrap();
        assert!(stamp.changed());
        assert!(!stamp.changed());
        let later = SystemTime::now() + Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert!(stamp.changed());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(stamp.changed());
    }

    struct FakeWatcher(Arc<Mutex<Vec<String>>>);
    #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
    impl FakeWatcher {
        fn register_status_notifier_item(&self, item: String) {
            self.0.lock().unwrap().push(item);
        }
    }

    async fn start_watcher(address: &str, seen: Arc<Mutex<Vec<String>>>) -> Connection {
        zbus::connection::Builder::address(address)
            .unwrap()
            .serve_at("/StatusNotifierWatcher", FakeWatcher(seen))
            .unwrap()
            .name(WATCHER)
            .unwrap()
            .build()
            .await
            .unwrap()
    }

    async fn wait_for(seen: &Arc<Mutex<Vec<String>>>, count: usize) -> bool {
        for _ in 0..100 {
            if seen.lock().unwrap().len() >= count {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    /// Against a private bus: registers with a running watcher, and again after the watcher
    /// is restarted (panel restart), without polling.
    #[tokio::test(flavor = "current_thread")]
    async fn re_registers_when_the_watcher_comes_back() {
        let Ok(mut daemon) = std::process::Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(std::process::Stdio::piped())
            .spawn()
        else {
            eprintln!("dbus-daemon not available: skipped");
            return;
        };
        let mut address = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(daemon.stdout.take().unwrap()),
            &mut address,
        )
        .unwrap();
        let address = address.trim().to_string();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let watcher = start_watcher(&address, seen.clone()).await;
        let tray = zbus::connection::Builder::address(address.as_str())
            .unwrap()
            .build()
            .await
            .unwrap();
        let task = tokio::spawn(keep_registered(tray, "test.Tray"));
        assert!(wait_for(&seen, 1).await, "first registration");
        watcher.close().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(seen.lock().unwrap().len(), 1);
        let _watcher = start_watcher(&address, seen.clone()).await;
        assert!(wait_for(&seen, 2).await, "registration after restart");
        assert_eq!(*seen.lock().unwrap(), vec!["test.Tray", "test.Tray"]);
        task.abort();
        let _ = daemon.kill();
        let _ = daemon.wait();
    }
}
