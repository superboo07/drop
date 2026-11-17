use bitcode::{Decode, Encode};
use database::{
    ApplicationTransientStatus, Database, DownloadableMetadata, GameDownloadStatus, GameVersion,
    borrow_db_checked, borrow_db_mut_checked,
    models::data::{InstalledGameType, UserConfiguration},
};
use log::{debug, info, warn};
use rayon::iter::{IntoParallelIterator, ParallelIterator};
use remote::{
    auth::generate_authorization_header,
    error::RemoteAccessError,
    requests::generate_url,
    utils::{DROP_CLIENT_ASYNC, DROP_CLIENT_SYNC},
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::fs::{remove_dir, remove_file};
use std::path::{Path, PathBuf};
use std::thread::spawn;
use tauri::AppHandle;
use utils::app_emit;

use crate::downloads::drop_data::{DROPDATA_PATH, DropData, hash_file};
use crate::proton_defaults::apply_proton_defaults;
use crate::state::{GameStatusManager, GameStatusWithTransient};

#[derive(Serialize, Deserialize, Debug)]
pub struct FetchGameStruct {
    pub game: Game,
    pub status: GameStatusWithTransient,
    pub version: Option<GameVersion>,
}

impl FetchGameStruct {
    pub fn new(game: Game, status: GameStatusWithTransient, version: Option<GameVersion>) -> Self {
        Self {
            game,
            status,
            version,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, Encode, Decode)]
#[serde(rename_all = "camelCase")]
pub struct Game {
    pub id: String,
    #[serde(rename = "type")]
    pub game_type: String,
    pub m_name: String,
    pub m_short_description: String,
    pub m_description: String,
    // mDevelopers
    // mPublishers
    pub m_icon_object_id: String,
    pub m_banner_object_id: String,
    pub m_cover_object_id: String,
    pub m_image_library_object_ids: Vec<String>,
    pub m_image_carousel_object_ids: Vec<String>,
    pub library_path: String,
}
impl Game {
    pub fn id(&self) -> &String {
        &self.id
    }
}
#[derive(serde::Serialize, Clone)]
pub struct GameUpdateEvent {
    pub game_id: String,
    pub status: (
        Option<GameDownloadStatus>,
        Option<ApplicationTransientStatus>,
    ),
    pub version: Option<GameVersion>,
}

/**
 * Called by:
 *  - on_cancel, when cancelled, for obvious reasons
 *  - when downloading, so if drop unexpectedly quits, we can resume the download. hidden by the "Downloading..." transient state, though
 *  - when scanning, to import the game
 */
pub fn set_partially_installed(
    meta: &DownloadableMetadata,
    install_dir: String,
    app_handle: Option<&AppHandle>,
    configuration: UserConfiguration,
) {
    set_partially_installed_db(&mut borrow_db_mut_checked(), meta, install_dir, app_handle, configuration);
}

pub fn set_partially_installed_db(
    db_lock: &mut Database,
    meta: &DownloadableMetadata,
    install_dir: String,
    app_handle: Option<&AppHandle>,
    configuration: UserConfiguration,
) {
    db_lock.applications.transient_statuses.remove(meta);
    db_lock.applications.game_statuses.insert(
        meta.id.clone(),
        GameDownloadStatus::Installed {
            install_type: InstalledGameType::PartiallyInstalled { configuration },
            version_id: meta.version.clone(),
            install_dir,
            update_available: false,
        },
    );
    db_lock
        .applications
        .installed_game_version
        .insert(meta.id.clone(), meta.clone());

    if let Some(app_handle) = app_handle {
        push_game_update(
            app_handle,
            &meta.id,
            None,
            GameStatusManager::fetch_state(&meta.id, db_lock),
        );
    }
}

pub fn uninstall_game_logic(meta: DownloadableMetadata, app_handle: &AppHandle) {
    debug!("triggered uninstall for agent");
    let mut db_handle = borrow_db_mut_checked();
    db_handle
        .applications
        .transient_statuses
        .insert(meta.clone(), ApplicationTransientStatus::Uninstalling {});

    push_game_update(
        app_handle,
        &meta.id,
        None,
        GameStatusManager::fetch_state(&meta.id, &db_handle),
    );

    let previous_state = db_handle.applications.game_statuses.get(&meta.id).cloned();

    let previous_state = if let Some(state) = previous_state {
        state
    } else {
        warn!("uninstall job doesn't have previous state, failing silently");
        return;
    };

    if let GameDownloadStatus::Installed { install_dir, .. } = previous_state {
        db_handle
            .applications
            .transient_statuses
            .insert(meta.clone(), ApplicationTransientStatus::Uninstalling {});

        drop(db_handle);

        let app_handle = app_handle.clone();
        spawn(move || {
            uninstall_files(&install_dir, &meta);
            let mut db_handle = borrow_db_mut_checked();
            db_handle.applications.transient_statuses.remove(&meta);
            db_handle
                .applications
                .installed_game_version
                .remove(&meta.id);
            db_handle
                .applications
                .game_statuses
                .insert(meta.id.clone(), GameDownloadStatus::Remote {});
            let _ = db_handle.applications.transient_statuses.remove(&meta);

            push_game_update(
                &app_handle,
                &meta.id,
                None,
                GameStatusManager::fetch_state(&meta.id, &db_handle),
            );

            debug!("uninstalled game id {}", meta.id);
            app_emit!(&app_handle, "update_library", ());
        });
    } else {
        warn!("invalid previous state for uninstall, failing silently.");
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
    // Nothing to check it against, so it stays.
    Unknown,
}

// Removes what Drop installed in `install_dir` and nothing else: a file is
// deleted only when it's provably the content Drop put there, unchanged.
// Anything the player (or the game) changed, added or replaced, and any file
// that can't be checked, stays where it is. The folder itself only goes once
// it's empty.
//
// What Drop installed comes from `.dropdata`'s `installed_files`. A file
// recorded without a hash, or a whole install with no record (installed
// before files were tracked, or imported from an existing folder), is checked
// against the server's hashes for the installed version instead; if those
// can't be had either (offline, old server), the file is kept.
fn uninstall_files(install_dir: &str, meta: &DownloadableMetadata) {
    let install_dir = Path::new(install_dir);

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
                "couldn't fetch the server's file hashes for {} ({e}); files Drop has no hash for are kept",
                meta.id
            ),
        }
    }

    let decisions: Vec<(String, bool)> = expected
        .into_par_iter()
        .map(|(relative_path, expected)| {
            let remove = is_safe_relative(&relative_path)
                && is_unchanged(&install_dir.join(&relative_path), &expected);
            (relative_path, remove)
        })
        .collect();

    let mut kept = 0usize;
    let mut parents = HashSet::new();
    for (relative_path, remove) in decisions {
        let file_path = install_dir.join(&relative_path);
        if !remove {
            if fs::symlink_metadata(&file_path).is_ok() {
                kept += 1;
                info!(
                    "keeping {}: not verifiably what Drop installed",
                    file_path.display()
                );
            }
            continue;
        }
        match remove_file(&file_path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => warn!("failed to remove {}: {e}", file_path.display()),
        }
        let mut parent = Path::new(&relative_path).parent();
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
            "uninstalled {}, keeping {kept} file(s) in {} that changed since install or couldn't be verified",
            meta.id,
            install_dir.display()
        );
    }
}

// Whether the file at `path` is still what Drop put there. Anything that
// can't be read, or isn't a file or link, counts as changed.
fn is_unchanged(path: &Path, expected: &Expected) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    if !metadata.is_file() && !metadata.is_symlink() {
        return false;
    }
    match expected {
        Expected::PartialWrite => true,
        // `hash_file` identifies a link by its target and never follows it.
        Expected::Content(baseline) => hash_file(path).is_ok_and(|hash| &hash == baseline),
        Expected::Unknown => false,
    }
}

// A path the manifest gave us must stay inside the install folder.
fn is_safe_relative(path: &str) -> bool {
    let path = Path::new(path);
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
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
        .header("Authorization", generate_authorization_header())
        .send()?;
    if !response.status().is_success() {
        return Err(RemoteAccessError::ManifestDownloadFailed(
            response.status(),
            response.text().unwrap_or_default(),
        ));
    }
    Ok(response.json::<ServerFileHashes>()?.file_hashes)
}

pub fn get_current_meta(game_id: &String) -> Option<DownloadableMetadata> {
    borrow_db_checked()
        .applications
        .installed_game_version
        .get(game_id)
        .cloned()
}

pub async fn on_game_complete(
    meta: &DownloadableMetadata,
    configuration: UserConfiguration,
    previous_version: Option<String>,
    install_dir: String,
    app_handle: &AppHandle,
) -> Result<(), RemoteAccessError> {
    // Fetch game version information from remote
    let response = generate_url(
        &["/api/v1/client/game", &meta.id, "version", &meta.version],
        &[],
    )?;
    let response = DROP_CLIENT_ASYNC
        .get(response)
        .header("Authorization", generate_authorization_header())
        .send()
        .await?;

    if !response.status().is_success() {
        return Err(RemoteAccessError::InvalidResponse(response.json().await?));
    }

    let mut game_version: GameVersion = response.json().await?;

    let mut handle = borrow_db_mut_checked();

    // The install dialog always starts from a default configuration, so an
    // update carries the player's settings over from the version it
    // replaces instead, keeping only the dialog's update preference.
    let previous = previous_version
        .filter(|v| *v != meta.version)
        .and_then(|v| handle.applications.game_versions.get(&v))
        .cloned();
    let mut configuration = match &previous {
        Some(previous) => UserConfiguration {
            enable_updates: configuration.enable_updates,
            ..previous.user_configuration.clone()
        },
        None => configuration,
    };
    apply_proton_defaults(
        &handle,
        &mut configuration,
        previous.as_ref().and_then(|v| v.proton_defaults.as_ref()),
        game_version.proton_defaults.as_ref(),
    );
    game_version.user_configuration = configuration;

    handle
        .applications
        .game_versions
        .insert(meta.version.clone(), game_version.clone());
    handle
        .applications
        .installed_game_version
        .insert(meta.id.clone(), meta.clone());

    drop(handle);

    let setup_configuration = game_version
        .setups
        .iter()
        .find(|v| v.platform == meta.target_platform);

    let status = GameDownloadStatus::Installed {
        version_id: meta.version.clone(),
        install_dir,
        install_type: if setup_configuration.is_none() {
            InstalledGameType::Installed
        } else {
            InstalledGameType::SetupRequired
        },
        update_available: false,
    };

    let mut db_handle = borrow_db_mut_checked();
    db_handle
        .applications
        .game_statuses
        .insert(meta.id.clone(), status.clone());
    db_handle.applications.transient_statuses.remove(meta);
    drop(db_handle);
    app_emit!(
        app_handle,
        &format!("update_game/{}", meta.id),
        GameUpdateEvent {
            game_id: meta.id.clone(),
            status: (Some(status), None),
            version: Some(game_version),
        }
    );

    app_emit!(app_handle, "update_library", ());

    Ok(())
}

pub fn push_game_update(
    app_handle: &AppHandle,
    game_id: &String,
    version: Option<GameVersion>,
    status: GameStatusWithTransient,
) {
    if let Some(GameDownloadStatus::Installed {
        install_type: InstalledGameType::Installed | InstalledGameType::SetupRequired,
        ..
    }) = &status.0
        && version.is_none()
    {
        panic!("pushed game for installed game that doesn't have version information");
    }

    app_emit!(
        app_handle,
        &format!("update_game/{game_id}"),
        GameUpdateEvent {
            game_id: game_id.clone(),
            status,
            version,
        }
    );
}