use std::{
    fs::{Metadata, metadata, read_dir},
    path::Path,
    sync::Arc,
};

use anyhow::anyhow;
use droplet_rs::versions::types::VersionBackend;
use protobuf::Message;

use crate::{
    proto::{
        core::{DropBoundType, TorrentialBound},
        droplet::{
            HasBackendQuery, HasBackendResponse, ListFilesQuery, ListFilesResponse, PeekFileQuery,
            PeekFileResponse, VersionChangedQuery, VersionChangedResponse,
        },
    },
    server::DropServer,
};

pub async fn has_backend_rpc(
    server: Arc<DropServer>,
    message: TorrentialBound,
) -> Result<(), anyhow::Error> {
    let has_backend = HasBackendQuery::parse_from_bytes(&message.data)?;

    let has_backend = {
        let path = Path::new(&has_backend.path);
        let backend_constructor = droplet_rs::versions::create_backend_constructor(path);

        backend_constructor.is_some()
    };

    let mut response = HasBackendResponse::new();
    response.result = has_backend;

    server
        .send_message(
            DropBoundType::HAS_BACKEND_COMPLETE,
            response,
            Some(message.message_id),
        )
        .await?;

    Ok(())
}

fn create_backend(path: &String) -> Result<Box<dyn VersionBackend + Send + Sync>, anyhow::Error> {
    let backend_constructor = droplet_rs::versions::create_backend_constructor(Path::new(path))
        .ok_or(anyhow!("backend doesn't exist at path {path}"))?;
    let backend = backend_constructor()?;

    Ok(backend)
}

pub async fn list_files_rpc(
    server: Arc<DropServer>,
    message: TorrentialBound,
) -> Result<(), anyhow::Error> {
    let query = ListFilesQuery::parse_from_bytes(&message.data)?;

    let mut backend = create_backend(&query.path)?;

    let files = backend.list_files().await?;

    let mut response = ListFilesResponse::new();
    response.files = files.into_iter().map(|v| v.relative_filename).collect();

    server
        .send_message(
            DropBoundType::LIST_FILES_COMPLETE,
            response,
            Some(message.message_id),
        )
        .await?;

    Ok(())
}

pub async fn peek_file_rpc(
    server: Arc<DropServer>,
    message: TorrentialBound,
) -> Result<(), anyhow::Error> {
    let query = PeekFileQuery::parse_from_bytes(&message.data)?;

    let mut backend = create_backend(&query.path)?;
    let file_peek = backend.peek_file(query.filename).await?;

    let mut response = PeekFileResponse::new();
    response.size = file_peek.size;

    server
        .send_message(
            DropBoundType::PEEK_FILE_COMPLETE,
            response,
            Some(message.message_id),
        )
        .await?;

    Ok(())
}

/// When an inode last changed, in milliseconds since the epoch: its ctime,
/// which moves on any write, chmod, rename, or entry added to or removed
/// from a directory, and which nothing can set back. Elsewhere, where
/// there's no ctime, the modification time is the best there is.
fn changed_ms(metadata: &Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let secs = u64::try_from(metadata.ctime()).unwrap_or(0);
        let nanos = u64::try_from(metadata.ctime_nsec()).unwrap_or(0);
        secs * 1000 + nanos / 1_000_000
    }
    #[cfg(not(unix))]
    {
        metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|d| u64::try_from(d.as_millis()).ok())
            .unwrap_or(0)
    }
}

/// The newest change anywhere under `path`, directories included: a file
/// deleted or renamed shows up only as a change to the folder it was in, and
/// a folder moved in whole keeps its files' old ctimes but gets a new one
/// itself. Links aren't followed, the same as listing a version's files.
fn newest_change(path: &Path, metadata: &Metadata) -> anyhow::Result<u64> {
    let mut newest = changed_ms(metadata);
    if metadata.is_dir() {
        for entry in read_dir(path)? {
            let entry = entry?;
            let entry_metadata = entry.metadata()?;
            newest = newest.max(newest_change(&entry.path(), &entry_metadata)?);
        }
    }
    Ok(newest)
}

pub async fn version_changed_rpc(
    server: Arc<DropServer>,
    message: TorrentialBound,
) -> Result<(), anyhow::Error> {
    let query = VersionChangedQuery::parse_from_bytes(&message.data)?;

    let changed_ms = tokio::task::spawn_blocking(move || {
        let path = Path::new(&query.path);
        // The version itself is resolved through a link, the same as
        // listing it does.
        newest_change(path, &metadata(path)?)
    })
    .await??;

    let mut response = VersionChangedResponse::new();
    response.changed_ms = changed_ms;

    server
        .send_message(
            DropBoundType::VERSION_CHANGED_COMPLETE,
            response,
            Some(message.message_id),
        )
        .await?;

    Ok(())
}
