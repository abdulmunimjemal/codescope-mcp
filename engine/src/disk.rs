//! The project's folder as one version of it has it: the disk, except where git
//! says a file was different, was there, or was not.

use oxc_resolver::{FileMetadata, FileSystem, FileSystemOs, ResolveError};
use rustc_hash::{FxHashMap, FxHashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct Disk(Arc<Over>);

#[derive(Default)]
struct Over {
    /// What a path holds in this version; `None`: nothing is there.
    files: FxHashMap<PathBuf, Option<Vec<u8>>>,
    /// Folders of the files that are there.
    dirs: FxHashSet<PathBuf>,
}

fn nothing<T>() -> io::Result<T> {
    Err(io::ErrorKind::NotFound.into())
}

impl Disk {
    pub fn with(files: FxHashMap<PathBuf, Option<Vec<u8>>>) -> Disk {
        let there = files.iter().filter(|(_, t)| t.is_some());
        let dirs = there.flat_map(|(p, _)| p.ancestors().skip(1).map(Path::to_path_buf)).collect();
        Disk(Arc::new(Over { files, dirs }))
    }

    pub fn text(&self, p: &Path) -> io::Result<String> {
        Ok(String::from_utf8_lossy(&FileSystem::read(self, p)?).into_owned())
    }
}

impl FileSystem for Disk {
    fn new() -> Self {
        Disk::default()
    }

    fn read(&self, p: &Path) -> io::Result<Vec<u8>> {
        match self.0.files.get(p) {
            Some(Some(b)) => Ok(b.clone()),
            Some(None) => nothing(),
            None => std::fs::read(p),
        }
    }

    fn read_to_string(&self, p: &Path) -> io::Result<String> {
        match self.0.files.contains_key(p) {
            true => self.text(p),
            false => FileSystemOs::new().read_to_string(p),
        }
    }

    fn metadata(&self, p: &Path) -> io::Result<FileMetadata> {
        match self.0.files.get(p) {
            Some(Some(_)) => Ok(FileMetadata::new(true, false, false)),
            Some(None) => nothing(),
            None if self.0.dirs.contains(p) => Ok(FileMetadata::new(false, true, false)),
            None => FileSystemOs::new().metadata(p),
        }
    }

    fn symlink_metadata(&self, p: &Path) -> io::Result<FileMetadata> {
        match self.0.files.contains_key(p) || self.0.dirs.contains(p) {
            true => self.metadata(p),
            false => FileSystemOs::new().symlink_metadata(p),
        }
    }

    fn read_link(&self, p: &Path) -> Result<PathBuf, ResolveError> {
        FileSystemOs::new().read_link(p)
    }

    fn canonicalize(&self, p: &Path) -> io::Result<PathBuf> {
        match self.0.files.contains_key(p) || self.0.dirs.contains(p) {
            true => self.metadata(p).map(|_| p.to_path_buf()),
            false => FileSystemOs::new().canonicalize(p),
        }
    }
}

/// The real path. Windows puts `\\?\` before it, and then no longer takes `/` for `\`.
pub fn canonical(p: &Path) -> io::Result<PathBuf> {
    let p = p.canonicalize()?;
    let plain = p.to_str().and_then(|s| s.strip_prefix(r"\\?\")).filter(|s| s.as_bytes().get(1) == Some(&b':') && s.len() < 250);
    Ok(plain.map_or(p.clone(), PathBuf::from))
}

/// A path as text, with `/` between its parts on every system.
pub fn slashed(p: &Path) -> std::borrow::Cow<'_, str> {
    let s = p.to_string_lossy();
    if cfg!(windows) && s.contains('\\') { s.replace('\\', "/").into() } else { s }
}
