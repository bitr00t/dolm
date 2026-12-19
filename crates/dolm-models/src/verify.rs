//! Checking that a model file is the one the manifest describes.
//!
//! Hashing a 4 GB file takes several seconds on the reference machine (its CPU
//! has no SHA extensions), so dolm doesn't do it on every launch. Import hashes
//! the whole file once and writes a stamp next to it: `<file>.verified`, which
//! records the hash, the size and the modification time it saw. Loading then
//! only compares the stamp against the manifest and the file's current
//! metadata. If anything moved, the model doesn't load until it's imported
//! again.
//!
//! This trades a full check on every load for a cheap one. Someone who can
//! rewrite the model file *and* restore its timestamp can get past it, but
//! that someone already controls the machine, and `THREAT_MODEL.md` puts a
//! compromised host out of scope.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::manifest::ModelEntry;

const STAMP_SUFFIX: &str = ".verified";
const CHUNK: usize = 1 << 20;

#[derive(Debug, thiserror::Error)]
pub enum VerifyError {
    #[error("model file {0} doesn't exist")]
    Missing(PathBuf),
    #[error("i/o error on {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error(
        "model {id:?} isn't pinned in the manifest yet; this file has size = {size} and sha256 = \"{sha256}\""
    )]
    Unpinned {
        id: String,
        size: u64,
        sha256: String,
    },
    #[error("size mismatch: the manifest says {expected} bytes, the file has {actual}")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("hash mismatch: the manifest says {expected}, the file hashes to {actual}")]
    HashMismatch { expected: String, actual: String },
    #[error("model {0:?} has no size and hash in the manifest yet; pin it first")]
    NotPinned(String),
    #[error("{0} hasn't been imported yet; run `dolm models import` first")]
    NotImported(PathBuf),
    #[error("{0} changed since it was imported; import it again")]
    Stale(PathBuf),
    #[error("the stamp next to {0} is unreadable; import the model again")]
    BadStamp(PathBuf),
}

/// What import saw when it hashed a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub sha256: String,
    pub size: u64,
    /// Modification time in nanoseconds since the Unix epoch. Fits an `i64`
    /// until the year 2262, which is what TOML integers can hold.
    pub modified_ns: i64,
}

/// The stamp file that belongs to a model file.
pub fn stamp_path(model: &Path) -> PathBuf {
    let mut name = model.as_os_str().to_owned();
    name.push(STAMP_SUFFIX);
    PathBuf::from(name)
}

/// Hash a file in 1 MiB chunks. `progress` gets the bytes done so far and the
/// total after every chunk.
pub fn sha256_file(path: &Path, mut progress: impl FnMut(u64, u64)) -> Result<String, VerifyError> {
    let io_err = |source| VerifyError::Io {
        path: path.to_owned(),
        source,
    };
    let mut file = File::open(path).map_err(io_err)?;
    let total = file.metadata().map_err(io_err)?.len();
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut done = 0u64;
    loop {
        let n = file.read(&mut buf).map_err(io_err)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        done += n as u64;
        progress(done, total);
    }
    Ok(to_hex(&hasher.finalize()))
}

/// SHA-256 of a byte string, as lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    to_hex(&Sha256::digest(bytes))
}

/// Hash `path` in full and compare it with the manifest entry. On success the
/// stamp is written next to the file and returned.
///
/// For an unpinned entry this still hashes the file, then fails with
/// [`VerifyError::Unpinned`], which carries the size and hash to pin.
pub fn import(
    entry: &ModelEntry,
    path: &Path,
    progress: impl FnMut(u64, u64),
) -> Result<Stamp, VerifyError> {
    let size = metadata_of(path)?.0;
    if let Some((expected, _)) = entry.pin()
        && expected != size
    {
        return Err(VerifyError::SizeMismatch {
            expected,
            actual: size,
        });
    }

    let sha256 = sha256_file(path, progress)?;
    let Some((_, expected)) = entry.pin() else {
        return Err(VerifyError::Unpinned {
            id: entry.id.clone(),
            size,
            sha256,
        });
    };
    if sha256 != expected {
        return Err(VerifyError::HashMismatch {
            expected: expected.to_owned(),
            actual: sha256,
        });
    }

    // Read the metadata again after hashing, so a file that changed while we
    // read it ends up with a stamp that won't match on the next load.
    let (size, modified_ns) = metadata_of(path)?;
    let stamp = Stamp {
        sha256,
        size,
        modified_ns,
    };
    let text = toml::to_string(&stamp).expect("a stamp always serializes");
    let stamp_file = stamp_path(path);
    std::fs::write(&stamp_file, text).map_err(|source| VerifyError::Io {
        path: stamp_file,
        source,
    })?;
    Ok(stamp)
}

/// The cheap check that runs before every load.
pub fn check(entry: &ModelEntry, path: &Path) -> Result<Stamp, VerifyError> {
    let (size, modified_ns) = metadata_of(path)?;
    let Some((pinned_size, pinned_sha)) = entry.pin() else {
        return Err(VerifyError::NotPinned(entry.id.clone()));
    };

    let stamp_file = stamp_path(path);
    let text = match std::fs::read_to_string(&stamp_file) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(VerifyError::NotImported(path.to_owned()));
        }
        Err(source) => {
            return Err(VerifyError::Io {
                path: stamp_file,
                source,
            });
        }
    };
    let stamp: Stamp = toml::from_str(&text).map_err(|_| VerifyError::BadStamp(path.to_owned()))?;

    // A stamp for a different pin means the manifest changed after import.
    if stamp.sha256 != pinned_sha || stamp.size != pinned_size {
        return Err(VerifyError::Stale(path.to_owned()));
    }
    if stamp.size != size || stamp.modified_ns != modified_ns {
        return Err(VerifyError::Stale(path.to_owned()));
    }
    Ok(stamp)
}

fn metadata_of(path: &Path) -> Result<(u64, i64), VerifyError> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(VerifyError::Missing(path.to_owned()));
        }
        Err(source) => {
            return Err(VerifyError::Io {
                path: path.to_owned(),
                source,
            });
        }
    };
    let modified = meta.modified().map_err(|source| VerifyError::Io {
        path: path.to_owned(),
        source,
    })?;
    let ns = modified
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
        .unwrap_or(0);
    Ok((meta.len(), ns))
}

fn to_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(DIGITS[usize::from(b >> 4)] as char);
        s.push(DIGITS[usize::from(b & 0x0f)] as char);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Provenance;
    use crate::prompt::Family;
    use std::io::Write;

    // SHA-256 of the three bytes "abc", from FIPS 180-2.
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn entry(pin: Option<(u64, &str)>) -> ModelEntry {
        ModelEntry {
            id: "m".into(),
            family: Family::TranslateGemma,
            file: "m.gguf".into(),
            quant: "Q8_0".into(),
            params: "4B".into(),
            license: "test".into(),
            source: "test".into(),
            provenance: Provenance::LocalBuild,
            size: pin.map(|p| p.0),
            sha256: pin.map(|p| p.1.to_owned()),
        }
    }

    fn write(dir: &Path, bytes: &[u8]) -> PathBuf {
        let path = dir.join("m.gguf");
        let mut f = File::create(&path).unwrap();
        f.write_all(bytes).unwrap();
        path
    }

    #[test]
    fn hashes_match_the_fips_vector() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), b"abc");
        let mut calls = Vec::new();
        let hash = sha256_file(&path, |done, total| calls.push((done, total))).unwrap();
        assert_eq!(hash, ABC);
        assert_eq!(calls, vec![(3, 3)]);
    }

    #[test]
    fn hashes_bytes_like_the_fips_vector() {
        assert_eq!(sha256_hex(b"abc"), ABC);
    }

    #[test]
    fn hashes_across_chunk_boundaries() {
        // One full chunk plus a bit, so the loop runs more than once.
        let dir = tempfile::tempdir().unwrap();
        let bytes: Vec<u8> = (0..CHUNK + 17).map(|i| (i % 251) as u8).collect();
        let path = write(dir.path(), &bytes);
        assert_eq!(sha256_file(&path, |_, _| {}).unwrap(), sha256_hex(&bytes));
    }

    #[test]
    fn import_then_check_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), b"abc");
        let e = entry(Some((3, ABC)));
        let stamp = import(&e, &path, |_, _| {}).unwrap();
        assert_eq!(stamp.sha256, ABC);
        assert!(stamp_path(&path).exists());
        assert_eq!(check(&e, &path).unwrap(), stamp);
    }

    #[test]
    fn a_flipped_byte_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), b"abd");
        let e = entry(Some((3, ABC)));
        assert!(matches!(
            import(&e, &path, |_, _| {}),
            Err(VerifyError::HashMismatch { .. })
        ));
        assert!(!stamp_path(&path).exists());
        assert!(matches!(check(&e, &path), Err(VerifyError::NotImported(_))));
    }

    #[test]
    fn a_wrong_size_fails_before_hashing() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), b"abcd");
        let e = entry(Some((3, ABC)));
        let mut hashed = false;
        let result = import(&e, &path, |_, _| hashed = true);
        assert!(matches!(result, Err(VerifyError::SizeMismatch { .. })));
        assert!(!hashed);
    }

    #[test]
    fn an_unpinned_entry_reports_the_pin_to_use() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), b"abc");
        match import(&entry(None), &path, |_, _| {}) {
            Err(VerifyError::Unpinned { size, sha256, .. }) => {
                assert_eq!(size, 3);
                assert_eq!(sha256, ABC);
            }
            other => panic!("expected Unpinned, got {other:?}"),
        }
        assert!(!stamp_path(&path).exists());
        assert!(matches!(
            check(&entry(None), &path),
            Err(VerifyError::NotPinned(_))
        ));
    }

    #[test]
    fn a_changed_file_needs_a_new_import() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), b"abc");
        let e = entry(Some((3, ABC)));
        import(&e, &path, |_, _| {}).unwrap();

        // Touch the file: same bytes, new mtime. The stamp can't tell a touch
        // from a rewrite, so it treats both as a change.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let f = File::options().write(true).open(&path).unwrap();
        f.set_modified(std::time::SystemTime::now()).unwrap();
        assert!(matches!(check(&e, &path), Err(VerifyError::Stale(_))));
    }

    #[test]
    fn a_stamp_for_another_pin_is_stale() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), b"abc");
        import(&entry(Some((3, ABC))), &path, |_, _| {}).unwrap();
        let other = "0".repeat(64);
        assert!(matches!(
            check(&entry(Some((3, &other))), &path),
            Err(VerifyError::Stale(_))
        ));
    }

    #[test]
    fn a_missing_file_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nope.gguf");
        assert!(matches!(
            check(&entry(Some((3, ABC))), &path),
            Err(VerifyError::Missing(_))
        ));
    }

    #[test]
    fn a_garbled_stamp_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), b"abc");
        std::fs::write(stamp_path(&path), "not toml at all [").unwrap();
        assert!(matches!(
            check(&entry(Some((3, ABC))), &path),
            Err(VerifyError::BadStamp(_))
        ));
    }
}
