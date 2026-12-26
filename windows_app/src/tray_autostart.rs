use std::sync::OnceLock;

#[cfg(windows)]
static INSTANCE_HANDLES: OnceLock<(isize, isize)> = OnceLock::new();
#[cfg(windows)]
static SHOW_SIGNALED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(windows)]
static WAKEUP_STARTED: OnceLock<()> = OnceLock::new();

/// Splits a Windows command line string respecting double quotes.
pub fn parse_cmdline(cmd: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in cmd.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch.is_whitespace() && !in_quotes {
            if !cur.is_empty() {
                args.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        args.push(cur);
    }
    args
}

fn normalize_exe_path(path: &std::path::Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = resolved.to_string_lossy();
    let trimmed = s.strip_prefix(r"\\?\").unwrap_or(&s);
    trimmed.to_ascii_lowercase()
}

/// Checks that a Windows `Run` command line launches `expected_exe` with `--tray`.
pub fn cmdline_matches_tray_exe(cmd: &str, expected_exe: &std::path::Path) -> bool {
    let args = parse_cmdline(cmd);
    let Some(arg0) = args.first() else {
        return false;
    };
    if normalize_exe_path(std::path::Path::new(arg0)) != normalize_exe_path(expected_exe) {
        return false;
    }
    args.iter().skip(1).any(|a| a == "--tray")
}

#[cfg(windows)]
fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
pub fn activate_existing_instance(app_id: &str, start_in_tray: bool) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::{CreateEventW, CreateMutexW, SetEvent};

    let show_name = to_wide(&format!("Local\\Maprisma.Show.{app_id}"));
    let mutex_name = to_wide(&format!("Local\\Maprisma.WinApp.{app_id}"));

    unsafe {
        let show_evt = CreateEventW(std::ptr::null(), 0, 0, show_name.as_ptr());
        let mutex = CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr());
        if mutex.is_null() {
            if !show_evt.is_null() {
                CloseHandle(show_evt);
            }
            return false;
        }
        if GetLastError() != ERROR_ALREADY_EXISTS {
            let _ = INSTANCE_HANDLES.set((mutex as isize, show_evt as isize));
            return false;
        }
        CloseHandle(mutex);
        if !show_evt.is_null() {
            if !start_in_tray {
                SetEvent(show_evt);
            }
            CloseHandle(show_evt);
        }
        true
    }
}

#[cfg(not(windows))]
pub fn activate_existing_instance(_app_id: &str, _start_in_tray: bool) -> bool {
    false
}

#[cfg(windows)]
pub fn hwnd_is_hidden(hwnd: isize) -> bool {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};
    if hwnd == 0 {
        return false;
    }
    unsafe {
        let h = hwnd as HWND;
        IsWindowVisible(h) == 0 || IsIconic(h) != 0
    }
}

#[cfg(not(windows))]
pub fn hwnd_is_hidden(_hwnd: isize) -> bool {
    false
}

#[cfg(windows)]
pub fn wake_hwnd_show(hwnd: isize) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsIconic, SetForegroundWindow, SetWindowPos, ShowWindow, HWND_TOP, SWP_NOMOVE,
        SWP_NOSIZE, SWP_SHOWWINDOW, SW_RESTORE, SW_SHOW,
    };
    if hwnd == 0 {
        return;
    }
    unsafe {
        let h = hwnd as HWND;
        if IsIconic(h) != 0 {
            ShowWindow(h, SW_RESTORE);
        } else {
            ShowWindow(h, SW_SHOW);
        }
        SetWindowPos(
            h,
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        SetForegroundWindow(h);
    }
}

#[cfg(not(windows))]
pub fn wake_hwnd_show(_hwnd: isize) {}

#[cfg(windows)]
pub fn wake_hwnd_quit(hwnd: isize) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNA};
    if hwnd != 0 {
        unsafe {
            ShowWindow(hwnd as HWND, SW_SHOWNA);
        }
    }
}

#[cfg(not(windows))]
pub fn wake_hwnd_quit(_hwnd: isize) {}

#[cfg(windows)]
pub fn post_hwnd_close(hwnd: isize) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    if hwnd != 0 {
        unsafe {
            PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
        }
    }
}

#[cfg(not(windows))]
pub fn post_hwnd_close(_hwnd: isize) {}

#[cfg(windows)]
pub fn start_instance_wakeup_thread(hwnd: isize, ctx: egui::Context) {
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{WaitForSingleObject, INFINITE};

    if hwnd == 0 || WAKEUP_STARTED.set(()).is_err() {
        return;
    }
    let Some(&(_, show_evt)) = INSTANCE_HANDLES.get() else {
        return;
    };
    if show_evt == 0 {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("win-instance-wake".to_string())
        .spawn(move || loop {
            if unsafe { WaitForSingleObject(show_evt as HANDLE, INFINITE) } == WAIT_OBJECT_0 {
                SHOW_SIGNALED.store(true, Ordering::SeqCst);
                wake_hwnd_show(hwnd);
                ctx.request_repaint();
            } else {
                break;
            }
        });
}

#[cfg(not(windows))]
pub fn start_instance_wakeup_thread(_hwnd: isize, _ctx: egui::Context) {}

#[cfg(windows)]
pub fn poll_show_requested() -> bool {
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    if SHOW_SIGNALED.swap(false, Ordering::SeqCst) {
        return true;
    }
    let Some(&(_, show_evt)) = INSTANCE_HANDLES.get() else {
        return false;
    };
    if show_evt == 0 {
        return false;
    }
    unsafe { WaitForSingleObject(show_evt as HANDLE, 0) == WAIT_OBJECT_0 }
}

#[cfg(not(windows))]
pub fn poll_show_requested() -> bool {
    false
}

/// Returns whether Task Manager's StartupApproved flag marks `bytes` as disabled.
pub fn is_startup_approved_bytes(bytes: &[u8]) -> bool {
    bytes.first().map(|b| (b & 0x01) == 0).unwrap_or(true)
}

#[cfg(windows)]
fn is_startup_approved(run_value: &str) -> bool {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
        REG_BINARY,
    };

    let subkey =
        to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
    let name = to_wide(run_value);
    unsafe {
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey)
            != ERROR_SUCCESS
        {
            return true;
        }
        let mut kind: u32 = 0;
        let mut bytes: u32 = 0;
        let rc = RegQueryValueExW(
            hkey,
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut kind,
            std::ptr::null_mut(),
            &mut bytes,
        );
        if rc != ERROR_SUCCESS || kind != REG_BINARY || bytes == 0 {
            RegCloseKey(hkey);
            return true;
        }
        let mut buf = vec![0u8; bytes as usize];
        let mut out_bytes = bytes;
        let rc2 = RegQueryValueExW(
            hkey,
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut kind,
            buf.as_mut_ptr(),
            &mut out_bytes,
        );
        RegCloseKey(hkey);
        if rc2 != ERROR_SUCCESS {
            return true;
        }
        is_startup_approved_bytes(&buf[..out_bytes as usize])
    }
}

#[cfg(windows)]
fn clear_startup_disabled(run_value: &str) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
    };

    if is_startup_approved(run_value) {
        return Ok(());
    }
    let subkey =
        to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
    let name = to_wide(run_value);
    unsafe {
        let mut hkey: HKEY = std::ptr::null_mut();
        let rc = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        );
        if rc != ERROR_SUCCESS {
            return Err(format!("RegOpenKeyExW failed: {rc}"));
        }
        let d_rc = RegDeleteValueW(hkey, name.as_ptr());
        RegCloseKey(hkey);
        if d_rc == ERROR_SUCCESS || d_rc == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("RegDeleteValueW failed: {d_rc}"))
        }
    }
}

#[cfg(windows)]
pub fn has_run_entry(run_value: &str) -> bool {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
    };

    let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let name = to_wide(run_value);
    unsafe {
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey)
            != ERROR_SUCCESS
        {
            return false;
        }
        let mut kind: u32 = 0;
        let rc = RegQueryValueExW(
            hkey,
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut kind,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        RegCloseKey(hkey);
        rc == ERROR_SUCCESS && kind == REG_SZ
    }
}

#[cfg(not(windows))]
pub fn has_run_entry(_run_value: &str) -> bool {
    false
}

#[cfg(windows)]
pub fn is_autostart_enabled(run_value: &str) -> bool {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
    };

    if !is_startup_approved(run_value) {
        return false;
    }

    let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let name = to_wide(run_value);
    unsafe {
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey)
            != ERROR_SUCCESS
        {
            return false;
        }
        let mut kind: u32 = 0;
        let mut bytes: u32 = 0;
        let rc = RegQueryValueExW(
            hkey,
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut kind,
            std::ptr::null_mut(),
            &mut bytes,
        );
        if rc != ERROR_SUCCESS || kind != REG_SZ || bytes < 2 {
            RegCloseKey(hkey);
            return false;
        }
        let mut buf = vec![0u16; (bytes as usize / 2) + 1];
        let mut out_bytes = (buf.len() * 2) as u32;
        let rc2 = RegQueryValueExW(
            hkey,
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut kind,
            buf.as_mut_ptr() as *mut u8,
            &mut out_bytes,
        );
        RegCloseKey(hkey);
        if rc2 != ERROR_SUCCESS || kind != REG_SZ {
            return false;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let value = String::from_utf16_lossy(&buf[..len]);
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        cmdline_matches_tray_exe(&value, &exe)
    }
}

#[cfg(not(windows))]
pub fn is_autostart_enabled(_run_value: &str) -> bool {
    false
}

#[cfg(windows)]
pub fn set_autostart_enabled(run_value: &str, enabled: bool) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let name = to_wide(run_value);
    unsafe {
        let mut hkey: HKEY = std::ptr::null_mut();
        let rc = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            std::ptr::null_mut(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        );
        if rc != ERROR_SUCCESS {
            return Err(format!("RegCreateKeyExW failed: {rc}"));
        }
        let res = if enabled {
            let exe = std::env::current_exe().map_err(|e| {
                RegCloseKey(hkey);
                e.to_string()
            })?;
            let cmd = format!("\"{}\" --tray", exe.display());
            if cmd.chars().count() > 260 {
                RegCloseKey(hkey);
                return Err("Startup command exceeds Windows Run 260-char limit".to_string());
            }
            let wide = to_wide(&cmd);
            let bytes = (wide.len() * 2) as u32;
            let s_rc = RegSetValueExW(
                hkey,
                name.as_ptr(),
                0,
                REG_SZ,
                wide.as_ptr() as *const u8,
                bytes,
            );
            if s_rc == ERROR_SUCCESS {
                if let Err(e) = clear_startup_disabled(run_value) {
                    let _ = RegDeleteValueW(hkey, name.as_ptr());
                    Err(e)
                } else {
                    Ok(())
                }
            } else {
                Err(format!("RegSetValueExW failed: {s_rc}"))
            }
        } else {
            let d_rc = RegDeleteValueW(hkey, name.as_ptr());
            if d_rc == ERROR_SUCCESS || d_rc == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(format!("RegDeleteValueW failed: {d_rc}"))
            }
        };
        RegCloseKey(hkey);
        res
    }
}

#[cfg(not(windows))]
pub fn set_autostart_enabled(_run_value: &str, _enabled: bool) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{cmdline_matches_tray_exe, is_startup_approved_bytes};
    use std::path::Path;

    #[test]
    fn parses_tray_arg_without_false_positives() {
        let exe = Path::new(r"C:\Apps\Monitor.exe");
        assert!(cmdline_matches_tray_exe("\"C:\\Apps\\Monitor.exe\" --tray", exe));
        assert!(cmdline_matches_tray_exe("\"c:\\apps\\monitor.exe\" --tray", exe));
        assert!(!cmdline_matches_tray_exe("\"C:\\Other\\Monitor.exe\" --tray", exe));
        assert!(!cmdline_matches_tray_exe("\"C:\\Apps\\example--tray\\Monitor.exe\"", exe));
        assert!(!cmdline_matches_tray_exe("\"C:\\Apps\\Monitor.exe\" --other", exe));
        assert!(is_startup_approved_bytes(&[0x02, 0x00]));
        assert!(!is_startup_approved_bytes(&[0x03, 0x00]));
    }
}
