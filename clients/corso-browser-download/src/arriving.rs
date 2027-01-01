use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use aws_lc_rs::digest::{Context, SHA256};

use crate::list::Build;

/// A download on its way. If it is dropped, nothing of it stays.
pub struct Arriving {
    build: Build,
    file: File,
    archive: Archive,
    sum: Context,
    arrived: u64,
}

/// A download that is exactly what the list says.
#[derive(Debug)]
pub struct Whole {
    pub(crate) build: Build,
    pub(crate) archive: Archive,
}

/// Why a download does not count.
#[derive(Debug, thiserror::Error)]
pub enum Wrong {
    #[error("The download is not the browser that the list names.")]
    NotIt,
    #[error("The browser cannot be kept: {0}")]
    Disk(#[from] io::Error),
}

/// Goes when nobody needs it any more.
#[derive(Debug)]
pub(crate) struct Archive(PathBuf);

impl Archive {
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Archive {
    fn drop(&mut self) {
        // What cannot go now goes with the next start.
        let _ = fs::remove_file(&self.0);
    }
}

impl Arriving {
    pub(crate) fn new(build: Build, path: PathBuf) -> io::Result<Self> {
        let file = File::create(&path)?;
        Ok(Self {
            build,
            file,
            archive: Archive(path),
            sum: Context::new(&SHA256),
            arrived: 0,
        })
    }

    /// # Errors
    ///
    /// If there are more than the list says, or the disk takes no more.
    pub fn take(&mut self, piece: &[u8]) -> Result<(), Wrong> {
        self.arrived += piece.len() as u64;
        if self.arrived > self.build.size {
            return Err(Wrong::NotIt);
        }
        self.sum.update(piece);
        Ok(self.file.write_all(piece)?)
    }

    /// How many bytes are here.
    #[must_use]
    pub const fn arrived(&self) -> u64 {
        self.arrived
    }

    /// # Errors
    ///
    /// If it is not what the list says.
    pub fn finish(self) -> Result<Whole, Wrong> {
        let is_it = self.arrived == self.build.size;
        if !is_it || self.sum.finish().as_ref() != self.build.sha256 {
            return Err(Wrong::NotIt);
        }
        self.file.sync_all()?;
        Ok(Whole {
            build: self.build,
            archive: self.archive,
        })
    }
}
