//! WebKitGTK settings that only take effect if made before WebKit starts.

use std::{
    env,
    path::Path,
    sync::atomic::{AtomicU8, Ordering},
};

use log::info;
use utils::render_node::has_drm_render_node;

const DISABLE_DMABUF: &str = "WEBKIT_DISABLE_DMABUF_RENDERER";

/// Why [`apply`] turned the DMA-BUF renderer off, for [`log_decision`].
const KEPT: u8 = 0;
const NO_RENDER_NODE: u8 = 1;
const NVIDIA: u8 = 2;

static DECISION: AtomicU8 = AtomicU8::new(KEPT);

/// WebKitGTK's DMA-BUF renderer has the web process draw into buffers
/// allocated with GBM on a DRM render node and hands them to the window. Two
/// kinds of system can't do that, and on both the window stays grey or never
/// appears at all:
///
/// - **No real render node.** DroidDeck, for one, has a `renderD0` that is its
///   own bridge to the phone's GPU (a dynamically assigned char major, not
///   DRM's), which Mesa renders through but GBM cannot allocate on.
/// - **NVIDIA's proprietary driver.** Its GBM/EGL path doesn't give WebKit
///   buffers it can use, so the web process dies during EGL setup ("Cannot get
///   default EGL display", then "Cannot create EGL context: invalid display").
///   This is a long-standing WebKitGTK/NVIDIA problem, not something about our
///   build, and every GTK WebKit app hits it; `WEBKIT_DISABLE_DMABUF_RENDERER`
///   is the standard remedy (Tauri documents it as such).
///
/// In both cases WebKit is switched to its shared-memory path, which works
/// anywhere at the cost of a slower blit. Systems that can use DMA-BUF keep
/// the faster path, and a value the user set is always left alone — WebKit
/// reads `0` as "use DMA-BUF", so `WEBKIT_DISABLE_DMABUF_RENDERER=0` forces
/// the fast path back on where this is wrong.
///
/// Must run before any other thread exists: it sets an environment variable.
pub fn apply() {
    if env::var_os(DISABLE_DMABUF).is_some() {
        return;
    }
    let reason = if !has_drm_render_node() {
        NO_RENDER_NODE
    } else if has_proprietary_nvidia() {
        NVIDIA
    } else {
        return;
    };
    // SAFETY: called first thing in `run()`, while this is the only thread.
    unsafe { env::set_var(DISABLE_DMABUF, "1") };
    DECISION.store(reason, Ordering::Relaxed);
}

/// Whether NVIDIA's own kernel driver is loaded. Both the proprietary module
/// and `nvidia-open` create this (they share the userspace GBM/EGL stack, so
/// they behave the same here); nouveau, which goes through Mesa like any other
/// driver and works with DMA-BUF, does not.
fn has_proprietary_nvidia() -> bool {
    Path::new("/proc/driver/nvidia/version").exists()
}

/// Logs what [`apply`] decided, once logging is set up.
pub fn log_decision() {
    let reason = match DECISION.load(Ordering::Relaxed) {
        NO_RENDER_NODE => "no DRM render node in /dev/dri",
        NVIDIA => "NVIDIA's driver can't feed it buffers",
        _ => return,
    };
    info!("WebKit's DMA-BUF renderer is off ({DISABLE_DMABUF}=1): {reason}");
}
