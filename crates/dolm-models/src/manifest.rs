//! `models.toml`: the models dolm is willing to load.
//!
//! The app never downloads anything, so the manifest is the only link between
//! a file on disk and the model it claims to be. Each entry names a file, its
//! size, and its SHA-256. An entry can also be *unpinned*: it describes a
//! model the user converts locally (TranslateGemma, which has no official GGUF
//! release), and its hash gets written in after the first conversion. Import
//! refuses to load an unpinned entry, so pinning is always a deliberate step
//! that shows up in a commit.

use std::collections::HashSet;
use std::path::Path;

use serde::Deserialize;

use crate::prompt::Family;

#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    #[error("can't read {path}: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("can't parse the manifest: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("model id {0:?} appears more than once")]
    DuplicateId(String),
    #[error("model {id:?}: sha256 must be 64 lowercase hex digits, got {got:?}")]
    BadHash { id: String, got: String },
    #[error("model {id:?}: a pinned entry needs both size and sha256")]
    HalfPinned { id: String },
    #[error("model {id:?}: file name {file:?} must be a bare name, not a path")]
    FileIsAPath { id: String, file: String },
    #[error("model {id:?}: an upstream model must be pinned in the manifest")]
    UnpinnedUpstream { id: String },
}

/// Where the bytes of a model come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Provenance {
    /// A file published by the model's authors. Size and hash come from them.
    Upstream,
    /// A file the user builds from official weights with llama.cpp's
    /// converter. Size and hash get pinned after the first build.
    LocalBuild,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelEntry {
    pub id: String,
    pub family: Family,
    /// File name inside the models directory.
    pub file: String,
    pub quant: String,
    pub params: String,
    pub license: String,
    pub source: String,
    pub provenance: Provenance,
    pub size: Option<u64>,
    pub sha256: Option<String>,
}

impl ModelEntry {
    /// Size and hash, if the entry is pinned.
    pub fn pin(&self) -> Option<(u64, &str)> {
        match (self.size, self.sha256.as_deref()) {
            (Some(size), Some(sha)) => Some((size, sha)),
            _ => None,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    #[serde(default, rename = "model")]
    models: Vec<ModelEntry>,
}

#[derive(Debug)]
pub struct Manifest {
    models: Vec<ModelEntry>,
}

impl Manifest {
    pub fn load(path: &Path) -> Result<Self, ManifestError> {
        let text = std::fs::read_to_string(path).map_err(|source| ManifestError::Read {
            path: path.display().to_string(),
            source,
        })?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        let raw: RawManifest = toml::from_str(text)?;
        let mut seen = HashSet::new();
        for m in &raw.models {
            if !seen.insert(m.id.as_str()) {
                return Err(ManifestError::DuplicateId(m.id.clone()));
            }
            if m.file.contains(['/', '\\']) || m.file == ".." || m.file == "." {
                return Err(ManifestError::FileIsAPath {
                    id: m.id.clone(),
                    file: m.file.clone(),
                });
            }
            if let Some(sha) = &m.sha256
                && !is_sha256_hex(sha)
            {
                return Err(ManifestError::BadHash {
                    id: m.id.clone(),
                    got: sha.clone(),
                });
            }
            if m.size.is_some() != m.sha256.is_some() {
                return Err(ManifestError::HalfPinned { id: m.id.clone() });
            }
            if m.provenance == Provenance::Upstream && m.pin().is_none() {
                return Err(ManifestError::UnpinnedUpstream { id: m.id.clone() });
            }
        }
        Ok(Self { models: raw.models })
    }

    pub fn models(&self) -> &[ModelEntry] {
        &self.models
    }

    pub fn find(&self, id: &str) -> Option<&ModelEntry> {
        self.models.iter().find(|m| m.id == id)
    }
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "5e85514635b80a62b64c9982810bfdfbdd482be9a59ed12c25ded2bf3aabddaf";

    fn entry(extra: &str) -> String {
        format!(
            r#"
[[model]]
id = "m"
family = "translategemma"
file = "m.gguf"
quant = "Q8_0"
params = "4B"
license = "Gemma Terms of Use"
source = "https://example.org"
{extra}
"#
        )
    }

    #[test]
    fn the_shipped_manifest_parses() {
        let text = include_str!("../../../models.toml");
        let manifest = Manifest::parse(text).unwrap();
        assert!(!manifest.models().is_empty());
        for m in manifest.models() {
            if m.provenance == Provenance::Upstream {
                assert!(m.pin().is_some(), "{} is upstream but unpinned", m.id);
            }
        }
    }

    #[test]
    fn accepts_pinned_and_unpinned_local_builds() {
        let pinned = entry(&format!(
            "provenance = \"local-build\"\nsize = 10\nsha256 = \"{HASH}\""
        ));
        let m = Manifest::parse(&pinned).unwrap();
        assert_eq!(m.find("m").unwrap().pin(), Some((10, HASH)));

        let unpinned = entry("provenance = \"local-build\"");
        let m = Manifest::parse(&unpinned).unwrap();
        assert_eq!(m.find("m").unwrap().pin(), None);
    }

    #[test]
    fn rejects_an_unpinned_upstream_model() {
        let text = entry("provenance = \"upstream\"");
        assert!(matches!(
            Manifest::parse(&text),
            Err(ManifestError::UnpinnedUpstream { .. })
        ));
    }

    #[test]
    fn rejects_bad_hashes_and_half_pins() {
        let upper = entry(&format!(
            "provenance = \"local-build\"\nsize = 1\nsha256 = \"{}\"",
            HASH.to_uppercase()
        ));
        assert!(matches!(
            Manifest::parse(&upper),
            Err(ManifestError::BadHash { .. })
        ));

        let short = entry("provenance = \"local-build\"\nsize = 1\nsha256 = \"abc\"");
        assert!(matches!(
            Manifest::parse(&short),
            Err(ManifestError::BadHash { .. })
        ));

        let half = entry("provenance = \"local-build\"\nsize = 1");
        assert!(matches!(
            Manifest::parse(&half),
            Err(ManifestError::HalfPinned { .. })
        ));
    }

    #[test]
    fn rejects_paths_duplicates_and_unknown_keys() {
        let path = entry("provenance = \"local-build\"").replace("m.gguf", "../m.gguf");
        assert!(matches!(
            Manifest::parse(&path),
            Err(ManifestError::FileIsAPath { .. })
        ));

        let one = entry("provenance = \"local-build\"");
        let twice = format!("{one}\n{one}");
        assert!(matches!(
            Manifest::parse(&twice),
            Err(ManifestError::DuplicateId(_))
        ));

        let typo = entry("provenance = \"local-build\"\nsha265 = \"x\"");
        assert!(matches!(
            Manifest::parse(&typo),
            Err(ManifestError::Parse(_))
        ));
    }
}
