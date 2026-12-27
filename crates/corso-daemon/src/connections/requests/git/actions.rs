//! What every request has in common that does something to a repository.

use std::sync::Arc;

use corso_protocol::{
    CheckoutDiffGetResponsePayloadError as WireError,
    CheckoutDiffGetResponsePayloadErrorCode as Code,
};

use super::unknown;
use crate::adapters::git::NotDone;
use crate::connections::Daemon;
use crate::workspaces::Looker;

/// Does something to the repository of a folder, and then reads its state again.
pub async fn act<T: Send + 'static, E: Described + Send + 'static>(
    daemon: &Arc<Daemon>,
    folder: &str,
    by: Looker,
    action: impl Future<Output = Result<T, E>> + Send + 'static,
) -> Result<T, WireError> {
    // A folder that Paseo made is not part of a repository around it.
    let there = daemon.workspaces.absolute(folder);
    if daemon.workspaces.is_apart(&there) {
        return Err(NotDone::NoRepository(folder.to_owned()).described());
    }
    finish(daemon, folder, by, action).await
}

/// Does something that changes what is known about a folder, and then reads its state again.
pub async fn finish<T: Send + 'static, E: Described + Send + 'static>(
    daemon: &Arc<Daemon>,
    folder: &str,
    by: Looker,
    action: impl Future<Output = Result<T, E>> + Send + 'static,
) -> Result<T, WireError> {
    let (daemon, folder) = (Arc::clone(daemon), folder.to_owned());
    // A client that leaves must not stop Git in the middle of its work.
    let work = tokio::spawn(async move {
        let done = action.await.map_err(Described::described)?;
        daemon.workspaces.look(&folder, by);
        daemon.workspaces.read_again(&folder).await;
        Ok::<_, WireError>(done)
    });
    match work.await {
        Ok(done) => done,
        Err(error) => Err(unknown(&error)),
    }
}

/// An error that can be put as clients know it.
pub trait Described {
    fn described(self) -> WireError;
}

impl Described for WireError {
    fn described(self) -> WireError {
        self
    }
}

impl Described for NotDone {
    fn described(self) -> WireError {
        describe(&self)
    }
}

pub fn describe(error: &NotDone) -> WireError {
    let mut described = unknown(error);
    match error {
        NotDone::NoRepository(_) => described.code = Code::NOTGITREPO,
        NotDone::ConflictInBase(..) | NotDone::ConflictHere(..) => {
            described.code = Code::MERGECONFLICT;
        }
        _ => {}
    }
    described
}
