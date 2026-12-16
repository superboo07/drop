use std::{
    collections::HashMap,
    env,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use client::{app_status::AppStatus, user::User};
use database::{DatabaseAuth, interface::borrow_db_checked};
use gethostname::gethostname;
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use log::{error, warn};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::{
    error::{DropServerError, RemoteAccessError},
    requests::{REQUEST_TIMEOUT, make_authenticated_get},
    utils::{DROP_CLIENT_ASYNC, DROP_CLIENT_SYNC},
};

use super::{
    cache::{cache_object, get_cached_object},
    requests::generate_url,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CapabilityConfiguration {}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InitiateRequestBody {
    name: String,
    platform: String,
    capabilities: HashMap<String, CapabilityConfiguration>,
    mode: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HandshakeRequestBody {
    client_id: String,
    token: String,
}

impl HandshakeRequestBody {
    pub fn new(client_id: String, token: String) -> Self {
        Self { client_id, token }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandshakeResponse {
    private: String,
    certificate: String,
    id: String,
}

impl From<HandshakeResponse> for DatabaseAuth {
    fn from(value: HandshakeResponse) -> Self {
        DatabaseAuth::new(value.private, value.certificate, value.id, None)
    }
}

#[derive(Serialize, Deserialize)]
struct Claims {
    exp: usize,
    nbf: usize,
}

/// The client has no stored credentials: it was never paired with a server,
/// or it was signed out. Anything that needs to authenticate has to handle
/// this - signing out leaves the app running, and the frontend and background
/// tasks keep making requests.
#[derive(Debug, Clone, Copy)]
pub struct NotSignedIn;

impl std::fmt::Display for NotSignedIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "This client isn't signed in to a server.")
    }
}

impl std::error::Error for NotSignedIn {}

pub fn generate_authorization_header() -> Result<String, NotSignedIn> {
    let certs = {
        let db = borrow_db_checked();
        db.auth.clone().ok_or(NotSignedIn)?
    };

    let system_time: usize = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::from_secs(0))
        .as_secs() as usize;

    let claims = Claims {
        nbf: system_time,
        exp: system_time + 10,
    };

    let jwt = jsonwebtoken::encode(
        &Header::new(Algorithm::ES384),
        &claims,
        &EncodingKey::from_ec_pem(certs.private.as_bytes()).unwrap(),
    )
    .expect("failed to sign jwt");

    Ok(format!("JWT {} {}", certs.client_id, jwt))
}

pub async fn fetch_user() -> Result<User, RemoteAccessError> {
    let response = make_authenticated_get(generate_url(&["/api/v1/client/user"], &[])?).await?;
    if response.status() != 200 {
        let err: DropServerError = response.json().await?;
        warn!("{err:?}");

        if err.message == "Nonce expired" {
            return Err(RemoteAccessError::OutOfSync);
        }

        return Err(RemoteAccessError::InvalidResponse(err));
    }

    response
        .json::<User>()
        .await
        .map_err(std::convert::Into::into)
}

pub fn auth_initiate_logic(mode: String) -> Result<String, RemoteAccessError> {
    let base_url = {
        let db_lock = borrow_db_checked();
        Url::parse(&db_lock.base_url.clone())?
    };

    let hostname = gethostname();

    let endpoint = base_url.join("/api/v1/client/auth/initiate")?;
    let body = InitiateRequestBody {
        name: format!("{} (Desktop)", hostname.display()),
        platform: env::consts::OS.to_string(),
        capabilities: HashMap::from([
            ("peerAPI".to_owned(), CapabilityConfiguration {}),
            ("cloudSaves".to_owned(), CapabilityConfiguration {}),
            ("trackPlaytime".to_owned(), CapabilityConfiguration {}),
            ("clientLogs".to_owned(), CapabilityConfiguration {}),
        ]),
        mode,
    };

    let client = DROP_CLIENT_SYNC.clone();
    let response = client.post(endpoint.to_string()).json(&body).send()?;

    if response.status() != 200 {
        let data: DropServerError = response.json()?;
        error!("could not start handshake: {:?}", data);

        return Err(RemoteAccessError::HandshakeFailed(data.message));
    }

    let response = response.text()?;

    Ok(response)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RequestCapabilityBody {
    capability: String,
    configuration: CapabilityConfiguration,
}

// Capabilities are otherwise only ever granted at pairing time
// (auth_initiate_logic, above) - a client paired before a given capability
// existed would never get it without this. The server-side upsert is a
// no-op if the client already has the capability, so this is safe to call
// on every startup.
pub async fn request_capability(capability: &str) -> Result<(), RemoteAccessError> {
    let url = generate_url(&["/api/v1/client/capability"], &[])?;
    let body = RequestCapabilityBody {
        capability: capability.to_owned(),
        configuration: CapabilityConfiguration {},
    };

    let response = DROP_CLIENT_ASYNC
        .post(url.to_string())
        .header("Authorization", generate_authorization_header()?)
        .timeout(REQUEST_TIMEOUT)
        .json(&body)
        .send()
        .await?;

    if !response.status().is_success() {
        warn!(
            "failed to request capability {capability}: {}",
            response.status()
        );
    }

    Ok(())
}

/// The app state at startup, from the local database and cache alone - no
/// network, so the window opens straight away even with the server
/// unreachable. A paired client starts signed in as the cached user (or
/// offline, if no user is cached yet); `setup` then runs in the background
/// and corrects it once the server has answered.
pub fn cached_setup() -> (AppStatus, Option<User>) {
    if borrow_db_checked().auth.is_none() {
        return (AppStatus::SignedOut, None);
    }

    match get_cached_object::<User>("user") {
        Ok(user) => (AppStatus::SignedIn, Some(user)),
        Err(_) => (AppStatus::Offline, None),
    }
}

/// Re-requests the server-gated capabilities this client uses, so installs
/// paired before a capability existed still get it. Idempotent server-side.
/// Nothing waits on the result, so this runs detached and concurrently.
fn request_capabilities_in_background() {
    for capability in ["trackPlaytime", "clientLogs"] {
        tauri::async_runtime::spawn(async move {
            if let Err(e) = request_capability(capability).await {
                warn!("failed to request {capability} capability: {e:?}");
            }
        });
    }
}

pub async fn setup() -> (AppStatus, Option<User>) {
    let auth = {
        let data = borrow_db_checked();
        data.auth.clone()
    };

    if auth.is_some() {
        let user_result = match fetch_user().await {
            Ok(data) => data,
            Err(RemoteAccessError::FetchError(_)) => {
                let user = get_cached_object::<User>("user").ok();
                return (AppStatus::Offline, user);
            }
            Err(_) => return (AppStatus::SignedInNeedsReauth, None),
        };
        if let Err(e) = cache_object("user", &user_result) {
            warn!("Could not cache user object with error {e}");
        }

        request_capabilities_in_background();

        return (AppStatus::SignedIn, Some(user_result));
    }

    (AppStatus::SignedOut, None)
}
