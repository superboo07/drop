use std::sync::nonpoison::Mutex;

use bitcode::{Decode, Encode};
use database::{
    DownloadableMetadata, GameDownloadStatus, ProtonDefaults, borrow_db_checked,
    borrow_db_mut_checked,
    models::data::{InstalledGameType, UserConfiguration},
    platform::Platform,
};
use games::{
    collections::collection::Collection,
    downloads::error::LibraryError,
    library::{FetchGameStruct, Game, get_current_meta, uninstall_game_logic},
    state::{GameStatusManager, GameStatusWithTransient},
    uninstall::{self, PendingUninstall},
};
use log::warn;
use process::PROCESS_MANAGER;
use remote::{
    auth::generate_authorization_header,
    cache::{cache_object, cache_object_db, get_cached_object},
    error::{DropServerError, RemoteAccessError},
    offline,
    requests::generate_url,
    utils::DROP_CLIENT_ASYNC,
};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::{AppState, collections::fetch_collections};

#[tauri::command]
pub async fn fetch_library(
    state: tauri::State<'_, Mutex<AppState>>,
    app_handle: AppHandle,
    hard_refresh: Option<bool>,
) -> Result<FetchLibraryResponse, RemoteAccessError> {
    offline!(
        state,
        fetch_library_logic,
        fetch_library_logic_offline,
        state,
        app_handle,
        hard_refresh
    )
    .await
}

#[derive(Encode, Decode, Serialize)]
pub struct FetchLibraryResponse {
    library: Vec<Game>,
    collections: Vec<Collection>,
    other: Vec<Game>,
    missing: Vec<Game>,
}

pub async fn fetch_library_logic(
    state: tauri::State<'_, Mutex<AppState>>,
    app_handle: AppHandle,
    hard_fresh: Option<bool>,
) -> Result<FetchLibraryResponse, RemoteAccessError> {
    let do_hard_refresh = hard_fresh.unwrap_or(false);
    if !do_hard_refresh && let Ok(library) = get_cached_object("library") {
        return Ok(library);
    }

    let response = generate_url(&["/api/v1/client/user/library"], &[])?;
    let auth_header = generate_authorization_header()?;
    let response = DROP_CLIENT_ASYNC
        .get(response)
        .header("Authorization", auth_header)
        .send()
        .await?;

    if response.status() != 200 {
        let err = response.json().await.unwrap_or(DropServerError {
            status_code: 500,
            status_message: "Server Error".to_owned(),
            message: "Invalid response from server.".to_owned(),
        });
        warn!("{err:?}");
        return Err(RemoteAccessError::InvalidResponse(err));
    }

    let library: Vec<Game> = response.json().await?;
    let collections = fetch_collections(state, hard_fresh).await?;

    let mut all_games = library.clone();
    all_games.extend(
        collections
            .iter()
            .flat_map(|v| v.entries.iter().map(|v| v.game.clone())),
    );

    let installed_metas = {
        let mut db_handle = borrow_db_mut_checked();

        for game in &all_games {
            if !db_handle.applications.game_statuses.contains_key(game.id()) {
                db_handle
                    .applications
                    .game_statuses
                    .insert(game.id().clone(), GameDownloadStatus::Remote {});
            }
            cache_object_db(&format!("game/{}", game.id), game, &db_handle)?;
        }

        db_handle
            .applications
            .installed_game_version
            .values()
            .cloned()
            .collect::<Vec<DownloadableMetadata>>()
    };

    // Add games that are installed but no longer in library
    let mut other = Vec::new();
    let mut missing = Vec::new();
    for meta in installed_metas {
        if all_games.iter().any(|e| *e.id() == meta.id) {
            continue;
        }
        // We should always have a cache of the object
        // Pass db_handle because otherwise we get a gridlock
        let game = match get_cached_object::<Game>(&format!("game/{}", meta.id)) {
            Ok(game) => game,
            Err(err) => {
                warn!(
                    "{} is installed, but encountered error fetching its error: {}.",
                    meta.id, err
                );
                /*
                 * We can't return a dummy object here because it needs to be in the cache to work
                 * So we uninstall the game so we don't "lose" it
                 */
                uninstall_game_logic(meta.clone(), &app_handle, false);
                continue;
            }
        };
        if game.game_type == "Game" {
            missing.push(game);
        } else {
            other.push(game);
        }
    }

    let response = FetchLibraryResponse {
        library,
        collections,
        other,
        missing,
    };

    cache_object("library", &response)?;

    Ok(response)
}
pub async fn fetch_library_logic_offline(
    _state: tauri::State<'_, Mutex<AppState>>,
    _app_handle: AppHandle,
    _hard_refresh: Option<bool>,
) -> Result<FetchLibraryResponse, RemoteAccessError> {
    let mut response: FetchLibraryResponse = get_cached_object("library")?;

    let db_handle = borrow_db_checked();

    let retain_filter = |game: &Game| {
        matches!(
            &db_handle
                .applications
                .game_statuses
                .get(game.id())
                .unwrap_or(&GameDownloadStatus::Remote {}),
            GameDownloadStatus::Installed {
                install_type: InstalledGameType::Installed | InstalledGameType::SetupRequired,
                ..
            }
        )
    };

    response.library.retain(retain_filter);
    response.other.retain(retain_filter);
    response.missing.retain(retain_filter);
    response
        .collections
        .iter_mut()
        .for_each(|k| k.entries.retain(|object| retain_filter(&object.game)));

    Ok(response)
}
pub async fn fetch_game_logic(
    id: String,
    state: tauri::State<'_, Mutex<AppState>>,
) -> Result<FetchGameStruct, RemoteAccessError> {
    let version = {
        let db_lock = borrow_db_checked();

        let metadata_option = db_lock.applications.installed_game_version.get(&id);

        match metadata_option {
            None => None,
            Some(metadata) => db_lock
                .applications
                .game_versions
                .get(&metadata.version)
                .cloned(),
        }
    };

    let game = match get_cached_object::<Game>(&format!("game/{}", id)) {
        Ok(value) => value,
        Err(_) => {
            let client = DROP_CLIENT_ASYNC.clone();
            let response = generate_url(&["/api/v1/client/game", &id], &[])?;
            let response = client
                .get(response)
                .header("Authorization", generate_authorization_header()?)
                .send()
                .await?;

            if response.status() == 404 {
                let offline_fetch = fetch_game_logic_offline(id.clone(), state).await;
                if let Ok(fetch_data) = offline_fetch {
                    return Ok(fetch_data);
                }

                return Err(RemoteAccessError::GameNotFound(id));
            }
            if response.status() != 200 {
                let err = response.json().await?;
                warn!("{err:?}");
                return Err(RemoteAccessError::InvalidResponse(err));
            }

            let game: Game = response.json().await?;
            game
        }
    };

    let mut db_handle = borrow_db_mut_checked();

    db_handle
        .applications
        .game_statuses
        .entry(id.clone())
        .or_insert(GameDownloadStatus::Remote {});

    let status = GameStatusManager::fetch_state(&id, &db_handle);

    drop(db_handle);

    let data = FetchGameStruct::new(game.clone(), status, version);

    cache_object(&format!("game/{}", id), &game)?;

    Ok(data)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VersionDownloadOptionRequiredContent {
    game_id: String,
    version_id: String,
    name: String,
    icon_object_id: String,
    short_description: String,
    size: GameSize,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionDownloadOption {
    pub game_id: String,
    pub version_id: String,
    display_name: Option<String>,
    version_path: String,
    pub platform: Platform,
    size: GameSize,
    required_content: Vec<VersionDownloadOptionRequiredContent>,
    // Shown in the install dialog; only sent for Windows options
    #[serde(default)]
    proton_defaults: Option<ProtonDefaults>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameSize {
    install_size: usize,
    download_size: usize,
}

pub async fn fetch_game_version_options_logic(
    game_id: String,
    state: tauri::State<'_, Mutex<AppState>>,
) -> Result<Vec<VersionDownloadOption>, RemoteAccessError> {
    let client = DROP_CLIENT_ASYNC.clone();

    let previous_id = borrow_db_checked()
        .applications
        .installed_game_version
        .get(&game_id)
        .map(|v| v.version.clone());

    let response = generate_url(
        &["/api/v1/client/game", &game_id, "versions"],
        &[("previous", &previous_id.unwrap_or(String::new()))],
    )?;
    let response = client
        .get(response)
        .header("Authorization", generate_authorization_header()?)
        .send()
        .await?;

    if response.status() != 200 {
        let err = response.json().await?;
        warn!("{err:?}");
        return Err(RemoteAccessError::InvalidResponse(err));
    }

    let data: Vec<VersionDownloadOption> = response.json().await?;

    let state_lock = state.lock();
    let process_manager_lock = PROCESS_MANAGER.lock();
    let data: Vec<VersionDownloadOption> = data
        .into_iter()
        .filter(|v| process_manager_lock.valid_platform(&v.platform))
        .collect();
    //data.dedup_by_key(|v| v.platform);
    drop(process_manager_lock);
    drop(state_lock);

    Ok(data)
}

pub async fn fetch_game_logic_offline(
    id: String,
    _state: tauri::State<'_, Mutex<AppState>>,
) -> Result<FetchGameStruct, RemoteAccessError> {
    let db_handle = borrow_db_checked();
    let metadata_option = db_handle.applications.installed_game_version.get(&id);
    let version = match metadata_option {
        None => None,
        Some(metadata) => db_handle
            .applications
            .game_versions
            .get(&metadata.version)
            .cloned(),
    };

    let status = GameStatusManager::fetch_state(&id, &db_handle);
    let game = get_cached_object::<Game>(&format!("game/{}", id))?;

    drop(db_handle);

    Ok(FetchGameStruct::new(game, status, version))
}

#[tauri::command]
pub async fn fetch_game(
    game_id: String,
    state: tauri::State<'_, Mutex<AppState>>,
) -> Result<FetchGameStruct, RemoteAccessError> {
    offline!(
        state,
        fetch_game_logic,
        fetch_game_logic_offline,
        game_id,
        state
    )
    .await
}

#[tauri::command]
pub fn fetch_game_status(id: String) -> GameStatusWithTransient {
    let db_handle = borrow_db_checked();
    GameStatusManager::fetch_state(&id, &db_handle)
}

#[tauri::command]
pub fn uninstall_game(game_id: String, app_handle: AppHandle) -> Result<(), LibraryError> {
    let meta = match get_current_meta(&game_id) {
        Some(data) => data,
        None => return Err(LibraryError::MetaNotFound(game_id)),
    };
    uninstall_game_logic(meta, &app_handle, true);

    Ok(())
}

/// Uninstalls waiting on the player to say which changed files to delete,
/// for a window that opens after the prompt was first sent.
#[tauri::command]
pub fn fetch_uninstall_choices() -> Vec<PendingUninstall> {
    uninstall::list_pending()
}

/// The player's answer to an uninstall prompt: the changed files to delete
/// along with Drop's own. Anything not listed is kept.
#[tauri::command]
pub fn resolve_uninstall_choices(game_id: String, delete: Vec<String>) -> Result<(), String> {
    if uninstall::answer_pending(&game_id, Some(delete.into_iter().collect())) {
        Ok(())
    } else {
        Err("This uninstall isn't waiting for an answer any more.".to_string())
    }
}

/// Calls off an uninstall that's waiting on the player: nothing is deleted.
#[tauri::command]
pub fn cancel_uninstall(game_id: String) -> Result<(), String> {
    if uninstall::answer_pending(&game_id, None) {
        Ok(())
    } else {
        Err("This uninstall isn't waiting for an answer any more.".to_string())
    }
}

#[tauri::command]
pub async fn fetch_game_version_options(
    game_id: String,
    state: tauri::State<'_, Mutex<AppState>>,
) -> Result<Vec<VersionDownloadOption>, RemoteAccessError> {
    fetch_game_version_options_logic(game_id, state).await
}

#[tauri::command]
pub fn update_game_configuration(
    game_id: String,
    options: UserConfiguration,
) -> Result<(), LibraryError> {
    let mut handle = borrow_db_mut_checked();
    let installed_version = handle
        .applications
        .installed_game_version
        .get(&game_id)
        .ok_or(LibraryError::MetaNotFound(game_id))?;

    let _id = installed_version.id.clone();
    let version = installed_version.version.clone();

    let mut existing_configuration = handle
        .applications
        .game_versions
        .get(&version)
        .unwrap()
        .clone();

    existing_configuration.user_configuration = options;

    handle
        .applications
        .game_versions
        .insert(version.to_string(), existing_configuration);

    Ok(())
}

/// The object ids of a game's art, as the server sends them. Read straight
/// from the server rather than added to the cached `Game`: that is
/// bitcode-encoded, so a new field would stop old caches decoding (and an
/// installed game whose cache can't be read gets uninstalled).
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct GameArtIds {
    #[serde(default)]
    m_cover_object_id: String,
    #[serde(default)]
    m_banner_object_id: String,
    #[serde(default)]
    m_icon_object_id: String,
    #[serde(default)]
    m_hero_object_id: Option<String>,
    #[serde(default)]
    m_logo_object_id: Option<String>,
}

/// The Steam-style art the game page draws its header from: the hero
/// behind, the logo over it. Cached on its own key, so offline the page
/// still has it, and a cache this can't read only costs the hero.
#[derive(Serialize, Deserialize, Clone, Default, Encode, Decode)]
#[serde(rename_all = "camelCase")]
pub struct GameLibraryArt {
    hero_object_id: Option<String>,
    logo_object_id: Option<String>,
}

fn library_art_cache_key(game_id: &str) -> String {
    format!("game_art/{game_id}")
}

async fn fetch_game_art_ids(game_id: &str) -> Result<GameArtIds, RemoteAccessError> {
    let url = generate_url(&["/api/v1/client/game", game_id], &[])?;
    let response = DROP_CLIENT_ASYNC
        .get(url)
        .header("Authorization", generate_authorization_header()?)
        .send()
        .await?;
    if response.status() != 200 {
        let err = response.json().await?;
        return Err(RemoteAccessError::InvalidResponse(err));
    }
    let ids: GameArtIds = response.json().await?;
    let art = GameLibraryArt {
        hero_object_id: ids.m_hero_object_id.clone().filter(|id| !id.is_empty()),
        logo_object_id: ids.m_logo_object_id.clone().filter(|id| !id.is_empty()),
    };
    if let Err(e) = cache_object(&library_art_cache_key(game_id), &art) {
        warn!("Could not cache {game_id}'s library art: {e}");
    }
    Ok(ids)
}

#[tauri::command]
pub async fn fetch_game_library_art(game_id: String) -> GameLibraryArt {
    match fetch_game_art_ids(&game_id).await {
        Ok(ids) => GameLibraryArt {
            hero_object_id: ids.m_hero_object_id.filter(|id| !id.is_empty()),
            logo_object_id: ids.m_logo_object_id.filter(|id| !id.is_empty()),
        },
        Err(e) => {
            warn!("Could not fetch {game_id}'s library art, using the cached copy: {e}");
            get_cached_object::<GameLibraryArt>(&library_art_cache_key(&game_id))
                .unwrap_or_default()
        }
    }
}

#[cfg(target_os = "linux")]
#[tauri::command]
pub async fn add_to_steam(
    game_id: String,
    app_name: String,
) -> Result<::client::steam_shortcut::AddToSteamOutcome, ::client::steam_shortcut::SteamShortcutError>
{
    use ::client::steam_shortcut::{SteamArt, SteamArtKind, add_game_to_steam};

    let ids = match fetch_game_art_ids(&game_id).await {
        Ok(ids) => ids,
        Err(e) => {
            // Offline: the cached game, plus the hero and logo if the game
            // page has cached them.
            warn!("Could not fetch {game_id}'s art from the server, using the cached game: {e}");
            match get_cached_object::<Game>(&format!("game/{game_id}")) {
                Ok(game) => {
                    let art = get_cached_object::<GameLibraryArt>(&library_art_cache_key(
                        &game_id,
                    ))
                    .unwrap_or_default();
                    GameArtIds {
                        m_cover_object_id: game.m_cover_object_id,
                        m_banner_object_id: game.m_banner_object_id,
                        m_icon_object_id: game.m_icon_object_id,
                        m_hero_object_id: art.hero_object_id,
                        m_logo_object_id: art.logo_object_id,
                    }
                }
                Err(_) => GameArtIds::default(),
            }
        }
    };

    // Only the art Drop has: the banner isn't a hero (it may have text on
    // it, and has the wrong shape), so with no hero set Steam keeps its own.
    let wanted = [
        (SteamArtKind::Capsule, Some(ids.m_cover_object_id)),
        (SteamArtKind::WideCapsule, Some(ids.m_banner_object_id)),
        (SteamArtKind::Hero, ids.m_hero_object_id),
        (SteamArtKind::Logo, ids.m_logo_object_id),
        (SteamArtKind::Icon, Some(ids.m_icon_object_id)),
    ];
    let mut art = Vec::new();
    for (kind, id) in wanted {
        let Some(id) = id.filter(|id| !id.is_empty()) else {
            continue;
        };
        match remote::fetch_object::fetch_object_by_id(&id).await {
            Ok(response) if !response.body().is_empty() => art.push(SteamArt {
                kind,
                bytes: response.into_body(),
            }),
            Ok(_) => warn!("Steam {kind:?} art {id} for {game_id} came back empty"),
            Err(e) => warn!("Could not fetch Steam {kind:?} art {id} for {game_id}: {e}"),
        }
    }

    tauri::async_runtime::spawn_blocking(move || add_game_to_steam(&game_id, &app_name, art))
        .await
        .expect("Steam shortcut task panicked")
}
