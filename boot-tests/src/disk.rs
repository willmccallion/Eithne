//! Disks that one test has for itself.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process;

use xtask::Image;

use crate::error::BootError;

const BLANK_DISK_BYTES: u64 = 1024 * 1024;

/// A disk that keeps what machines write to it, and is deleted with this.
#[derive(Debug)]
pub struct PrivateDisk {
    path: PathBuf,
}

impl PrivateDisk {
    /// Copies the disk of `image`. No other test may use the same `name`.
    ///
    /// # Errors
    ///
    /// Fails if the disk was not built or there is no space for the copy.
    pub fn copy_of(image: Image, name: &str) -> Result<Self, BootError> {
        let original = image.disk();
        let disk = Self::beside(&original, name);
        let _size = fs::copy(&original, &disk.path)
            .map_err(|source| BootError::host("copy the disk", source))?;
        Ok(disk)
    }

    /// Creates a disk of zeros. No other test may use the same `name`.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be created.
    pub fn blank(name: &str) -> Result<Self, BootError> {
        let disk = Self::beside(&Image::Shell.disk(), name);
        File::create(&disk.path)
            .and_then(|file| file.set_len(BLANK_DISK_BYTES))
            .map_err(|source| BootError::host("create a blank disk", source))?;
        Ok(disk)
    }

    /// Several runs of the tests can happen at the same time.
    fn beside(other: &Path, name: &str) -> Self {
        Self {
            path: other.with_file_name(format!("{name}-{}.img", process::id())),
        }
    }

    /// Where the disk is on the host.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for PrivateDisk {
    fn drop(&mut self) {
        // It fails if the disk was never created.
        let _ = fs::remove_file(&self.path);
    }
}
