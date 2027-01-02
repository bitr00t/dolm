//! Looking for a marker in the files a process could have written.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use memchr::memmem;
use serde::Serialize;

const CHUNK: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Encoding {
    Utf8,
    Utf16Le,
}

/// The markers to look for, prepared once: lowercased (ASCII only) and
/// encoded both ways.
pub struct Needles {
    forms: Vec<(usize, Encoding, Vec<u8>)>,
    longest: usize,
}

impl Needles {
    /// # Panics
    ///
    /// On an empty marker, which would match everywhere.
    pub fn new<S: AsRef<str>>(markers: &[S]) -> Self {
        let mut forms = Vec::new();
        for (i, m) in markers.iter().enumerate() {
            let lower = m.as_ref().to_ascii_lowercase();
            assert!(!lower.is_empty(), "an empty marker matches everything");
            let utf16: Vec<u8> = lower.encode_utf16().flat_map(u16::to_le_bytes).collect();
            forms.push((i, Encoding::Utf8, lower.into_bytes()));
            forms.push((i, Encoding::Utf16Le, utf16));
        }
        let longest = forms.iter().map(|(_, _, f)| f.len()).max().unwrap_or(0);
        Self { forms, longest }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Hit {
    pub path: PathBuf,
    /// Which marker, by its position in the list given to [`Needles::new`].
    pub marker: usize,
    pub encoding: Encoding,
}

#[derive(Debug, Default, Serialize)]
pub struct ScanReport {
    /// Files new enough to read.
    pub files: u64,
    pub bytes: u64,
    /// Files and directories that couldn't be read, usually for lack of
    /// permission. They're counted, not hidden.
    pub unreadable: u64,
    pub hits: Vec<Hit>,
}

/// Read every regular file under `roots` modified at or after `since`, and
/// report each marker found in it. Symbolic links aren't followed, and
/// anything under a path in `skip` is left out.
pub fn scan(
    roots: &[PathBuf],
    since: SystemTime,
    needles: &Needles,
    skip: &[PathBuf],
) -> ScanReport {
    let mut report = ScanReport::default();
    for root in roots {
        walk(root, since, needles, skip, &mut report);
    }
    report.hits.sort_by(|a, b| a.path.cmp(&b.path));
    report.hits.dedup();
    report
}

fn walk(
    path: &Path,
    since: SystemTime,
    needles: &Needles,
    skip: &[PathBuf],
    report: &mut ScanReport,
) {
    if skip.iter().any(|s| path.starts_with(s)) {
        return;
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        report.unreadable += 1;
        return;
    };
    if meta.is_dir() {
        let Ok(entries) = std::fs::read_dir(path) else {
            report.unreadable += 1;
            return;
        };
        for entry in entries.flatten() {
            walk(&entry.path(), since, needles, skip, report);
        }
    } else if meta.is_file() {
        let fresh = meta.modified().is_ok_and(|m| m >= since);
        if !fresh {
            return;
        }
        report.files += 1;
        report.bytes += meta.len();
        match scan_file(path, needles) {
            Ok(found) => report
                .hits
                .extend(found.into_iter().map(|(marker, encoding)| Hit {
                    path: path.to_owned(),
                    marker,
                    encoding,
                })),
            Err(_) => report.unreadable += 1,
        }
    }
}

/// The markers in one file, read in chunks that overlap by the longest
/// marker so nothing slips through at a boundary.
pub fn scan_file(path: &Path, needles: &Needles) -> io::Result<Vec<(usize, Encoding)>> {
    let mut file = File::open(path)?;
    let mut found: Vec<(usize, Encoding)> = Vec::new();
    let keep = needles.longest.saturating_sub(1);
    let mut window: Vec<u8> = Vec::with_capacity(CHUNK + keep);
    let mut chunk = vec![0u8; CHUNK];
    loop {
        let n = file.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        window.extend(chunk[..n].iter().map(u8::to_ascii_lowercase));
        for (marker, encoding, form) in &needles.forms {
            if !found.contains(&(*marker, *encoding)) && memmem::find(&window, form).is_some() {
                found.push((*marker, *encoding));
            }
        }
        let cut = window.len().saturating_sub(keep);
        window.drain(..cut);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const MARKER: &str = "qz-canary-Wq81";

    fn utf16(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn finds_the_marker_in_either_encoding_and_any_case() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("a.txt"),
            format!("x {} y", MARKER.to_uppercase()),
        )
        .unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(
            dir.path().join("sub/b.ldb"),
            utf16(&format!("{{\"v\":\"{MARKER}\"}}")),
        )
        .unwrap();
        std::fs::write(dir.path().join("c.txt"), "nothing here").unwrap();

        let r = scan(
            &[dir.path().to_owned()],
            SystemTime::UNIX_EPOCH,
            &Needles::new(&[MARKER]),
            &[],
        );
        assert_eq!(r.files, 3);
        let found: Vec<_> = r
            .hits
            .iter()
            .map(|h| (h.path.file_name().unwrap().to_owned(), h.encoding))
            .collect();
        assert_eq!(
            found,
            vec![
                ("a.txt".into(), Encoding::Utf8),
                ("b.ldb".into(), Encoding::Utf16Le)
            ]
        );
    }

    #[test]
    fn a_marker_across_a_chunk_boundary_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let mut bytes = vec![b'.'; CHUNK - 5];
        bytes.extend_from_slice(MARKER.as_bytes());
        bytes.extend(std::iter::repeat_n(b'.', 100));
        let path = dir.path().join("big.bin");
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(
            scan_file(&path, &Needles::new(&[MARKER])).unwrap(),
            vec![(0, Encoding::Utf8)]
        );
    }

    #[test]
    fn old_files_and_skipped_paths_stay_unread() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("old.txt"), MARKER).unwrap();
        let later = SystemTime::now() + Duration::from_secs(3600);
        let r = scan(
            &[dir.path().to_owned()],
            later,
            &Needles::new(&[MARKER]),
            &[],
        );
        assert_eq!((r.files, r.hits.len()), (0, 0));

        let r = scan(
            &[dir.path().to_owned()],
            SystemTime::UNIX_EPOCH,
            &Needles::new(&[MARKER]),
            &[dir.path().join("old.txt")],
        );
        assert_eq!((r.files, r.hits.len()), (0, 0));
    }

    #[test]
    fn several_markers_are_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("t.txt"), "DER MIETER KÜNDIGT").unwrap();
        let r = scan(
            &[dir.path().to_owned()],
            SystemTime::UNIX_EPOCH,
            &Needles::new(&[MARKER, "der Mieter kÜndigt"]),
            &[],
        );
        assert_eq!(r.hits.len(), 1);
        assert_eq!(r.hits[0].marker, 1);
    }
}
