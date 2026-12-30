//! The Tauri plugin uses the bundle identifier, which can differ between a
//! preview and the installed edition. Take an additional per-session lock
//! before Tauri, the database or the sidecar starts, independent of that ID.
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, SetLastError},
    System::Threading::CreateMutexW,
    UI::WindowsAndMessaging::{
        FindWindowW, IsIconic, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindowAsync,
    },
};

fn claim(name: &[u16]) -> Option<OwnedHandle> {
    assert_eq!(name.last(), Some(&0));
    // SAFETY: name is NUL-terminated, lives through the call and contains
    // no pointers. Read the thread-local error before invoking another API.
    let (raw, duplicate) = unsafe {
        SetLastError(0);
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        (handle, GetLastError() == ERROR_ALREADY_EXISTS)
    };
    if raw.is_null() {
        return None;
    }
    // SAFETY: CreateMutexW gives the caller one owned handle, even when
    // opening an existing mutex. Never wait for it or take thread ownership.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    (!duplicate).then_some(handle)
}

pub fn enter() -> Option<OwnedHandle> {
    let name: Vec<u16> = "Local\\dev.knowstar.desktop.instance\0"
        .encode_utf16()
        .collect();
    let lock = claim(&name);
    // Older versions have the same window class and product name but do
    // not own the shared lock. Restore the existing instance on relaunch.
    // SAFETY: both names are static NUL-terminated strings. The APIs accept
    // a borrowed window handle and fail harmlessly if its owner has exited.
    unsafe {
        let window = FindWindowW(windows_sys::w!("Tauri Window"), windows_sys::w!("KnowStar"));
        if !window.is_null() {
            let cmd = if IsIconic(window) != 0 {
                SW_RESTORE
            } else {
                SW_SHOW
            };
            ShowWindowAsync(window, cmd);
            SetForegroundWindow(window);
            return None;
        }
    }
    lock
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_independent_lock_follows_handle_lifetime_without_launching_an_app() {
        // The test never touches the actual app lock or creates a desktop.
        let name = format!("Local\\KnowStar.UnitTest.{}\0", std::process::id());
        let wide: Vec<u16> = name.encode_utf16().collect();
        let first = claim(&wide).expect("initial claim");
        assert!(claim(&wide).is_none());
        drop(first);
        assert!(claim(&wide).is_some());
    }
}
