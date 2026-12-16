use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

use log::info;

pub static COMPAT_INFO: LazyLock<Option<CompatInfo>> = LazyLock::new(create_new_compat_info);

pub static UMU_LAUNCHER_EXECUTABLE: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
    let x = get_umu_executable();
    info!("{:?}", x);
    x
});

#[derive(Clone)]
pub struct CompatInfo {
    pub umu_installed: bool,
}

fn create_new_compat_info() -> Option<CompatInfo> {
    #[cfg(target_os = "windows")]
    return None;

    let has_umu_installed = UMU_LAUNCHER_EXECUTABLE.is_some();
    Some(CompatInfo {
        umu_installed: has_umu_installed,
    })
}

const UMU_BASE_LAUNCHER_EXECUTABLE: &str = "umu-run";
const UMU_INSTALL_DIRS: [&str; 4] = ["/app/share", "/use/local/share", "/usr/share", "/opt"];

fn get_umu_executable() -> Option<PathBuf> {
    if on_path(UMU_BASE_LAUNCHER_EXECUTABLE) {
        return Some(PathBuf::from(UMU_BASE_LAUNCHER_EXECUTABLE));
    }

    for dir in UMU_INSTALL_DIRS {
        let p = PathBuf::from(dir).join(UMU_BASE_LAUNCHER_EXECUTABLE);
        if is_executable(&p) {
            return Some(p);
        }
    }

    // Fall back to the umu-run we vendor inside the AppImage, for systems
    // with no distro package manager to install umu-launcher on (e.g. the
    // Steam Deck). It's a self-contained Python zipapp, so this still
    // needs a system python3 to run it.
    if let Ok(appdir) = std::env::var("APPDIR") {
        let p = PathBuf::from(appdir)
            .join("usr/libexec/drop-tools")
            .join(UMU_BASE_LAUNCHER_EXECUTABLE);
        if is_executable(&p) && on_path("python3") {
            return Some(p);
        }
    }

    None
}

// These look on disk rather than running the candidate: umu-run is a Python
// program, so spawning it just to see whether it exists cost a Python
// interpreter start (per candidate) on the startup path.

fn on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| is_executable(&dir.join(name))))
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}
