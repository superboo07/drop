//! Whether Drop's windows are shown by gamescope itself.
//!
//! gamescope advertises its compositor in `GAMESCOPE_WAYLAND_DISPLAY`, and
//! everything started under it inherits that - including everything inside a
//! desktop that is itself running in gamescope, like SteamOS's nested desktop
//! (Plasma as a window in game mode). There Drop is an ordinary window on
//! Plasma, not a surface gamescope shows on its own, so the variable being set
//! doesn't make gamescope Drop's compositor.
//!
//! What tells them apart is `WAYLAND_DISPLAY`. A desktop running inside
//! gamescope hands its own apps its own Wayland socket; directly under
//! gamescope it is unset, or names gamescope's socket. GTK connects to
//! `WAYLAND_DISPLAY` when it can, so a different, live socket there is where
//! Drop's window actually goes. A name with no socket behind it is left over
//! from somewhere else: GTK falls back to X11 then, which in gamescope's
//! session is gamescope's own Xwayland.

use std::{env, ffi::OsStr, path::PathBuf};

/// True when gamescope shows Drop's windows itself (a Steam Deck's game mode,
/// a gamescope session), false on any desktop - including one that runs
/// inside gamescope.
pub fn shown_by_gamescope() -> bool {
    let Some(gamescope) = env::var_os("GAMESCOPE_WAYLAND_DISPLAY") else {
        return false;
    };
    match env::var_os("WAYLAND_DISPLAY") {
        Some(wayland) if !wayland.is_empty() && wayland != gamescope => {
            !wayland_socket_exists(&wayland)
        }
        _ => true,
    }
}

/// A Wayland display name is a socket path: absolute as given, otherwise
/// relative to `XDG_RUNTIME_DIR` - the same lookup libwayland-client does.
fn wayland_socket_exists(name: &OsStr) -> bool {
    let path = PathBuf::from(name);
    let path = if path.is_absolute() {
        path
    } else {
        match env::var_os("XDG_RUNTIME_DIR") {
            Some(runtime) => PathBuf::from(runtime).join(path),
            None => return false,
        }
    };
    path.exists()
}
