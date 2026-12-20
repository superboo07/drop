use database::{DB};
use http::{Response, header::CONTENT_TYPE, response::Builder as ResponseBuilder};
use log::{debug, warn};
use tauri::UriSchemeResponder;

use crate::{error::CacheError, utils::DROP_CLIENT_ASYNC};

use super::{
    auth::generate_authorization_header,
    cache::{ObjectCache, cache_object, get_cached_object},
};

pub async fn fetch_object_wrapper(request: http::Request<Vec<u8>>, responder: UriSchemeResponder) {
    match fetch_object(request).await {
        Ok(r) => responder.respond(r),
        Err(e) => {
            warn!("Cache error: {e}");
            responder.respond(
                Response::builder()
                    .status(500)
                    .body(Vec::new())
                    .expect("Failed to build error response"),
            );
        }
    };
}

pub async fn fetch_object(
    request: http::Request<Vec<u8>>,
) -> Result<Response<Vec<u8>>, CacheError> {
    // Drop leading /
    fetch_object_by_id(&request.uri().path()[1..]).await
}

/// Fetches a server object (an image, mostly) the same way the `object://`
/// scheme does, cache included, for code that needs the bytes itself.
pub async fn fetch_object_by_id(object_id: &str) -> Result<Response<Vec<u8>>, CacheError> {
    let cache_result = get_cached_object::<ObjectCache>(object_id);
    if let Ok(cache_result) = &cache_result
        && !cache_result.has_expired()
    {
        return cache_result.try_into();
    }

    // Signed out: no fetching, but whatever is cached (even expired) still
    // serves, the same as when the server can't be reached.
    let header = match generate_authorization_header() {
        Ok(header) => header,
        Err(e) => {
            return match cache_result {
                Ok(cache_result) => cache_result.try_into(),
                Err(_) => Err(CacheError::Remote(e.into())),
            };
        }
    };
    let client = DROP_CLIENT_ASYNC.clone();
    let url = format!("{}api/v1/client/object/{object_id}", DB.fetch_base_url());
    let response = client.get(url).header("Authorization", header).send().await;

    match response {
        Ok(r) => {
            let resp_builder = ResponseBuilder::new().header(
                CONTENT_TYPE,
                r.headers()
                    .get("Content-Type")
                    .expect("Failed get Content-Type header"),
            );
            let data = match r.bytes().await {
                Ok(data) => Vec::from(data),
                Err(e) => {
                    warn!("Could not get data from cache object {object_id} with error {e}",);
                    Vec::new()
                }
            };
            let resp = resp_builder
                .body(data)
                .expect("Failed to build object cache response body");
            if cache_result.map_or(true, |x| x.has_expired()) {
                cache_object::<ObjectCache>(object_id, &resp.clone().try_into()?)
                    .expect("Failed to create cached object");
            }

            Ok(resp)
        }
        Err(e) => {
            debug!("Object fetch failed with error {e}. Attempting to download from cache");
            match cache_result {
                Ok(cache_result) => cache_result.try_into(),
                Err(e) => {
                    warn!("{e}");
                    Err(CacheError::Remote(e))
                }
            }
        }
    }
}
