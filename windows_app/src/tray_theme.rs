//! Opt native popup menus into the user's app theme before creating the tray.
use std::ffi::c_void;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(name: *const u16, file: isize, flags: u32) -> isize;
    fn GetProcAddress(module: isize, name: *const u8) -> *const c_void;
}

#[link(name = "ntdll")]
extern "system" {
    fn RtlGetNtVersionNumbers(major: *mut u32, minor: *mut u32, build: *mut u32);
}

pub fn follow_windows() {
    // UxTheme's optional SetPreferredAppMode export is available from
    // Windows 10 1903. Earlier builds use a different signature at 135.
    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x800;
    const ALLOW_DARK: i32 = 1;
    let dll: Vec<u16> = "uxtheme.dll\0".encode_utf16().collect();
    unsafe {
        let (mut major, mut minor, mut build) = (0, 0, 0);
        RtlGetNtVersionNumbers(&mut major, &mut minor, &mut build);
        if major != 10 || (build & 0xffff) < 18362 {
            return;
        }
        let module = LoadLibraryExW(dll.as_ptr(), 0, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if module == 0 {
            return;
        }
        let set_mode = GetProcAddress(module, 135usize as *const u8);
        if !set_mode.is_null() {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
            set_mode(ALLOW_DARK);
        }
    }
}
