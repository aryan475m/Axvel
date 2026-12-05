//! Content-addressed BLAKE3 blob store (`~/.axvel/blobs/<prefix2>/<hash>`).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;

use crate::error::CoreError;

/// Metadata returned when storing or inspecting a blob.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobEntry {
    /// Hex-encoded 256-bit BLAKE3 digest.
    pub hash: String,
    /// Size of the blob payload in bytes.
    pub bytes: u64,
    /// MIME type associated with the blob.
    pub mime: String,
    /// On-disk path inside the blob store.
    pub path: PathBuf,
}

/// Content-addressed local blob storage backed by BLAKE3 digests and atomic writes.
#[derive(Debug, Clone)]
pub struct BlobStore {
    root: PathBuf,
}

impl BlobStore {
    /// Create a blob store handle rooted at `root`.
    pub fn new(root: PathBuf) -> Result<Self, CoreError> {
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    /// Root directory of this blob store.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Store `bytes` under its BLAKE3 hash (deduplicated) and return its metadata.
    pub fn put_bytes(&self, bytes: &[u8], mime: impl Into<String>) -> Result<BlobEntry, CoreError> {
        let hash = blake3::hash(bytes).to_hex().to_string();
        let path = self.path_for_hash(&hash)?;
        let mime = mime.into();

        if path.exists() {
            let meta = fs::metadata(&path)?;
            return Ok(BlobEntry {
                hash,
                bytes: meta.len(),
                mime,
                path,
            });
        }

        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let parent = path
            .parent()
            .ok_or_else(|| CoreError::Blob("blob path missing parent directory".into()))?;
        let mut tmp = NamedTempFile::new_in(parent)?;
        tmp.write_all(bytes)?;
        tmp.as_file().sync_all()?;

        match tmp.persist_noclobber(&path) {
            Ok(_) => {}
            Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(CoreError::Io(err.error)),
        }

        Ok(BlobEntry {
            hash,
            bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            mime,
            path,
        })
    }

    /// Read a blob by hash and verify its BLAKE3 digest matches.
    pub fn get_bytes(&self, hash: &str) -> Result<Vec<u8>, CoreError> {
        let path = self.path_for_hash(hash)?;
        if !path.exists() {
            return Err(CoreError::NotFound(format!("blob {hash}")));
        }
        let data = fs::read(&path)?;
        let actual = blake3::hash(&data).to_hex().to_string();
        if actual != hash {
            return Err(CoreError::Blob(format!(
                "corrupt blob {hash}: computed {actual}"
            )));
        }
        Ok(data)
    }

    /// Read a byte range `[offset, offset + len)` from a blob without loading the full file into the return buffer.
    pub fn read_range(&self, hash: &str, offset: u64, len: usize) -> Result<Vec<u8>, CoreError> {
        let data = self.get_bytes(hash)?;
        let start = usize::try_from(offset)
            .unwrap_or(data.len())
            .min(data.len());
        let end = start.saturating_add(len).min(data.len());
        Ok(data[start..end].to_vec())
    }

    /// Check whether a blob exists on disk.
    pub fn exists(&self, hash: &str) -> Result<bool, CoreError> {
        Ok(self.path_for_hash(hash)?.exists())
    }

    /// Delete a blob from disk if present.
    pub fn delete(&self, hash: &str) -> Result<bool, CoreError> {
        let path = self.path_for_hash(hash)?;
        if !path.exists() {
            return Ok(false);
        }
        fs::remove_file(&path)?;
        Ok(true)
    }

    /// Compute and validate the on-disk path for a 64-char lowercase hex BLAKE3 digest.
    pub fn path_for_hash(&self, hash: &str) -> Result<PathBuf, CoreError> {
        validate_blake3_hex(hash)?;
        let prefix = &hash[..2];
        Ok(self.root.join(prefix).join(hash))
    }
}

fn validate_blake3_hex(hash: &str) -> Result<(), CoreError> {
    if hash.len() != 64 || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(CoreError::Blob(format!(
            "invalid blake3 hash '{hash}': expected 64 lowercase hex characters"
        )));
    }
    Ok(())
}
