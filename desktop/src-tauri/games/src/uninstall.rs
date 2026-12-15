//! Removes what Drop installed and never anything of the player's.
//!
//! A file is deleted without asking only when it's provably the content Drop
//! put there, unchanged. A file that changed since install, or one that
//! can't be checked, is the player's call: they're shown a list and pick
//! what to keep, with everything kept unless they say otherwise. Files Drop
//! never installed aren't looked at at all.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, remove_dir, remove_file},
    path::{Component, Path, PathBuf},
    sync::{
        LazyLock, Mutex,
        mpsc::{Sender, channel},
    },
};

use database::DownloadableMetadata;
use log::{debug, info, warn};
use rayon::iter::{IntoParallelIterator, ParallelIterator};
use remote::{
    auth::generate_authorization_header, cache::get_cached_object, error::RemoteAccessError,
    requests::generate_url, utils::DROP_CLIENT_SYNC,
};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use utils::{app_emit, lock};

use crate::downloads::drop_data::{DROPDATA_PATH, DropData, hash_file};
use crate::downloads::file_plan::FileDetails;
use crate::library::Game;

/// Why a file is put to the player instead of being deleted.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    /// Its content isn't what Drop installed any more.
    Changed,
    /// There's nothing to check it against (e.g. the server couldn't be
    /// reached for an install with no record), or it couldn't be read.
    Unverified,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct UninstallFile {
    pub path: String,
    pub kind: ChangeKind,
    pub details: FileDetails,
}

/// What the frontend shows the player while an uninstall waits on them.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PendingUninstall {
    pub meta: DownloadableMetadata,
    pub game_name: String,
    pub install_dir: String,
    pub files: Vec<UninstallFile>,
}

// The player's answer: the paths to delete, or `None` to call the uninstall
// off. Keyed by game ID.
type Answer = Option<HashSet<String>>;
type Waiting = (PendingUninstall, Sender<Answer>);
static PENDING: LazyLock<Mutex<HashMap<String, Waiting>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Uninstalls waiting on the player, for a window opened after the prompt.
pub fn list_pending() -> Vec<PendingUninstall> {
    lock!(PENDING).values().map(|(p, _)| p.clone()).collect()
}

/// Passes on the player's answer. Returns false when no uninstall of that
/// game is waiting.
pub fn answer_pending(game_id: &str, answer: Answer) -> bool {
    match lock!(PENDING).remove(game_id) {
        Some((_, sender)) => sender.send(answer).is_ok(),
        None => false,
    }
}

// What a file Drop may have installed has to contain for uninstall to
// remove it.
enum Expected {
    // Drop had started writing this file and hadn't finished: what's there
    // is Drop's own half-written file (see `pending_hash`).
    PartialWrite,
    // The content Drop installed. Removed only while it's still exactly that.
    Content(String),
    // Nothing to check it against.
    Unknown,
}

enum Decision {
    Remove,
    Offer(ChangeKind),
    // Gone already, not a file, or outside the install folder.
    Leave,
}

/// Removes Drop's files from `install_dir`. With `ask`, changed or
/// unverifiable files are put to the player, and the call blocks until they
/// answer; without it, all of those are kept. Returns false when the player
/// called the uninstall off, in which case nothing was touched.
pub fn uninstall_files(
    install_dir: &str,
    meta: &DownloadableMetadata,
    ask: Option<&AppHandle>,
) -> bool {
    let install_dir = Path::new(install_dir);

    let decisions: Vec<(String, Decision)> = expected_files(install_dir, meta)
        .into_par_iter()
        .map(|(relative_path, expected)| {
            let decision = decide(install_dir, &relative_path, &expected);
            (relative_path, decision)
        })
        .collect();

    let mut remove: Vec<String> = Vec::new();
    let mut offered: Vec<UninstallFile> = Vec::new();
    for (path, decision) in decisions {
        match decision {
            Decision::Remove => remove.push(path),
            Decision::Offer(kind) => offered.push(UninstallFile {
                details: FileDetails::of(&install_dir.join(&path)),
                path,
                kind,
            }),
            Decision::Leave => {}
        }
    }
    offered.sort_by(|a, b| a.path.cmp(&b.path));

    let chosen = match ask {
        Some(app_handle) if !offered.is_empty() => {
            match ask_player(app_handle, meta, install_dir, &offered) {
                Some(chosen) => chosen,
                None => {
                    info!("uninstall of {} called off by the player", meta.id);
                    return false;
                }
            }
        }
        _ => HashSet::new(),
    };
    let mut kept = 0usize;
    for file in offered {
        if chosen.contains(&file.path) {
            remove.push(file.path);
        } else {
            kept += 1;
            info!(
                "keeping {}: {:?} since install",
                install_dir.join(&file.path).display(),
                file.kind
            );
        }
    }

    let mut parents = HashSet::new();
    for relative_path in &remove {
        let file_path = install_dir.join(relative_path);
        match remove_file(&file_path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => warn!("failed to remove {}: {e}", file_path.display()),
        }
        let mut parent = Path::new(relative_path).parent();
        while let Some(dir) = parent
            && !dir.as_os_str().is_empty()
        {
            parents.insert(dir.to_path_buf());
            parent = dir.parent();
        }
    }
    let _ = remove_file(install_dir.join(DROPDATA_PATH));

    // Folders Drop's files were in, deepest first; `remove_dir` only removes
    // one that's now empty. Never through a link, which would reach a
    // folder outside the install.
    let mut parents: Vec<PathBuf> = parents.into_iter().collect();
    parents.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for dir in parents {
        if is_real_dir_within(install_dir, &dir) {
            let _ = remove_dir(install_dir.join(dir));
        }
    }
    let _ = remove_dir(install_dir);

    if kept > 0 {
        warn!(
            "uninstalled {}, keeping {kept} file(s) in {}",
            meta.id,
            install_dir.display()
        );
    }
    true
}

// Shows the player the files that aren't provably Drop's and waits for which
// to delete. `None`: they called the uninstall off.
fn ask_player(
    app_handle: &AppHandle,
    meta: &DownloadableMetadata,
    install_dir: &Path,
    offered: &[UninstallFile],
) -> Answer {
    let game_name = get_cached_object::<Game>(&format!("game/{}", meta.id))
        .map(|g| g.m_name)
        .unwrap_or_else(|_| meta.id.clone());
    let pending = PendingUninstall {
        meta: meta.clone(),
        game_name,
        install_dir: install_dir.display().to_string(),
        files: offered.to_vec(),
    };

    let (sender, receiver) = channel();
    lock!(PENDING).insert(meta.id.clone(), (pending.clone(), sender));
    info!(
        "{}: {} file(s) changed since install, waiting for the player's choice",
        meta.id,
        offered.len()
    );
    app_emit!(app_handle, "uninstall_file_choices", pending);

    // A dropped sender (a newer prompt for the same game replaced this one)
    // counts as calling it off: nothing is deleted on a guess.
    let answer = receiver.recv().unwrap_or(None);
    app_emit!(app_handle, "uninstall_file_choices_cleared", &meta.id);

    // Only paths that were actually offered can be chosen.
    answer.map(|chosen| {
        chosen
            .into_iter()
            .filter(|path| offered.iter().any(|f| &f.path == path))
            .collect()
    })
}

// Every file Drop may have installed, with what it has to contain to still
// be Drop's. From `.dropdata`; a file recorded without a hash, or an install
// with no record at all (from before files were tracked, or imported from an
// existing folder), is checked against the server's hashes for the installed
// version instead, when they can be had.
fn expected_files(install_dir: &Path, meta: &DownloadableMetadata) -> HashMap<String, Expected> {
    let records = match DropData::read(install_dir) {
        Ok(drop_data) => drop_data.get_installed_files(),
        Err(e) => {
            debug!("no readable .dropdata in {}: {e}", install_dir.display());
            HashMap::new()
        }
    };

    let mut expected: HashMap<String, Expected> = records
        .iter()
        .map(|(path, record)| {
            let expected = if record.pending_hash.is_some() {
                Expected::PartialWrite
            } else if let Some(baseline) = record.baseline() {
                Expected::Content(baseline.to_string())
            } else {
                Expected::Unknown
            };
            (path.clone(), expected)
        })
        .collect();

    if records.is_empty() || expected.values().any(|e| matches!(e, Expected::Unknown)) {
        match fetch_server_hashes(meta) {
            Ok(server) => {
                let untracked = records.is_empty();
                for (path, hash) in server {
                    match expected.get_mut(&path) {
                        Some(e @ Expected::Unknown) => *e = Expected::Content(hash),
                        Some(_) => {}
                        None if untracked => {
                            expected.insert(path, Expected::Content(hash));
                        }
                        None => {}
                    }
                }
            }
            Err(e) => warn!(
                "couldn't fetch the server's file hashes for {} ({e}); files Drop has no hash for can't be checked",
                meta.id
            ),
        }
    }
    expected
}

fn decide(install_dir: &Path, relative_path: &str, expected: &Expected) -> Decision {
    if !is_safe_relative(relative_path) {
        return Decision::Leave;
    }
    let path = install_dir.join(relative_path);
    let Ok(metadata) = fs::symlink_metadata(&path) else {
        return Decision::Leave;
    };
    if !metadata.is_file() && !metadata.is_symlink() {
        return Decision::Leave;
    }
    match expected {
        Expected::PartialWrite => Decision::Remove,
        // `hash_file` identifies a link by its target and never follows it.
        Expected::Content(baseline) => match hash_file(&path) {
            Ok(hash) if &hash == baseline => Decision::Remove,
            Ok(_) => Decision::Offer(ChangeKind::Changed),
            Err(_) => Decision::Offer(ChangeKind::Unverified),
        },
        Expected::Unknown => Decision::Offer(ChangeKind::Unverified),
    }
}

// A path the manifest gave us must stay inside the install folder.
fn is_safe_relative(path: &str) -> bool {
    let path = Path::new(path);
    !path.as_os_str().is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)))
}

// Whether every component of `relative` under `base` is a real directory,
// not a link to one.
fn is_real_dir_within(base: &Path, relative: &Path) -> bool {
    let mut current = base.to_path_buf();
    relative.components().all(|component| {
        current.push(component);
        fs::symlink_metadata(&current).is_ok_and(|m| m.is_dir())
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerFileHashes {
    #[serde(default)]
    file_hashes: HashMap<String, String>,
}

// The server's whole-file hashes for the installed version, for files Drop
// has no hash of its own for.
fn fetch_server_hashes(
    meta: &DownloadableMetadata,
) -> Result<HashMap<String, String>, RemoteAccessError> {
    let url = generate_url(
        &["/api/v1/client/game/manifest"],
        &[
            ("id", &meta.id),
            ("version", &meta.version),
            ("previous", ""),
            ("refresh", "false"),
        ],
    )?;
    let response = DROP_CLIENT_SYNC
        .get(url)
        .header("Authorization", generate_authorization_header()?)
        .send()?;
    if !response.status().is_success() {
        return Err(RemoteAccessError::ManifestDownloadFailed(
            response.status(),
            response.text().unwrap_or_default(),
        ));
    }
    Ok(response.json::<ServerFileHashes>()?.file_hashes)
}
