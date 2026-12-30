// Prevents an additional console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod windows_instance;

fn main() {
    #[cfg(windows)]
    let Some(_session_guard) = windows_instance::enter() else {
        return;
    };
    knowstar_lib::run()
}
