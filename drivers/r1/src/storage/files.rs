// SPDX-License-Identifier: Apache-2.0
// Adapted from EvenRealities. See NOTICE.

use super::{Result, StorageError};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

pub(super) struct Files(PathBuf);

impl Files {
    pub(super) fn open(directory: PathBuf) -> Result<Self> {
        if !directory.is_absolute() {
            return Err(StorageError::InvalidDirectory);
        }
        fs::create_dir_all(&directory)
            .and_then(|()| directory.canonicalize())
            .map(Self)
            .map_err(|error| io_error("Opening", "storage directory", error))
    }

    pub(super) fn directory(&self) -> &Path {
        &self.0
    }

    pub(super) fn read(&self, name: &str) -> Result<Option<String>> {
        let target = self.0.join(name);
        let read = || {
            self.recover(name, &target)?;
            match fs::read_to_string(target) {
                Ok(text) => Ok(Some(text)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error),
            }
        };
        read().map_err(|error| io_error("Reading", name, error))
    }

    pub(super) fn write(&self, name: &str, text: &str) -> Result<()> {
        let target = self.0.join(name);
        let temporary = self.0.join(format!("{name}.tmp"));
        let write = || {
            self.recover(name, &target)?;
            remove_file(&temporary)?;
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                options.mode(0o600);
            }
            let mut file = options.open(&temporary)?;
            let written = file
                .write_all(text.as_bytes())
                .and_then(|()| file.sync_all());
            drop(file);
            let committed = written.and_then(|()| fs::rename(&temporary, &target));
            if committed.is_err() {
                let _ = fs::remove_file(&temporary);
            }
            committed
        };
        write().map_err(|error| io_error("Writing", name, error))
    }

    pub(super) fn clear(&self, name: &str) -> Result<()> {
        let clear = || {
            remove_file(&self.0.join(format!("{name}.tmp")))?;
            remove_file(&self.0.join(format!("{name}.ready")))?;
            remove_file(&self.0.join(name))
        };
        clear().map_err(|error| io_error("Removing", name, error))
    }

    fn recover(&self, name: &str, target: &Path) -> io::Result<()> {
        regular_file_exists(target)?;
        // The previous document store could be interrupted after deleting its target.
        let ready = self.0.join(format!("{name}.ready"));
        if regular_file_exists(&ready)? {
            fs::rename(ready, target)?;
        }
        Ok(())
    }
}

fn regular_file_exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular file",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn io_error(action: &str, name: &str, error: io::Error) -> StorageError {
    StorageError::Io {
        action: action.into(),
        file: name.into(),
        detail: error.to_string(),
    }
}
