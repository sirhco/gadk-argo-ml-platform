//! The files an experiment depends on: their hash, and a copy to keep.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

use crate::error::Problem;
use crate::telemetry::hex;

/// One file, as it was when it was read.
#[derive(Debug, Clone)]
pub struct Input {
    pub path: PathBuf,
    pub content: Vec<u8>,
}

/// Files by a name that does not depend on where the checkout is.
#[derive(Debug, Clone, Default)]
pub struct Inputs(BTreeMap<String, Input>);

impl Inputs {
    pub(crate) fn add(&mut self, name: impl Into<String>, path: &Path) -> Result<(), Problem> {
        let input = Input {
            path: path.to_path_buf(),
            content: std::fs::read(path).map_err(|e| Problem::new(path, e))?,
        };
        self.0.insert(name.into(), input);
        Ok(())
    }

    /// Adds the files in `dir` and below, without the folders in `skip` and without names that start
    /// with a `.`: hidden files, and the copies `..data` and `..<timestamp>` in a Kubernetes
    /// ConfigMap volume, whose names change with every update.
    pub(crate) fn add_folder(
        &mut self,
        name: &str,
        dir: &Path,
        skip: &[PathBuf],
    ) -> Result<(), Problem> {
        let failed = |e| Problem::new(dir, e);
        if skip.contains(&dir.canonicalize().map_err(failed)?) {
            return Ok(());
        }
        for entry in std::fs::read_dir(dir).map_err(failed)? {
            let path = entry.map_err(failed)?.path();
            let file = path.file_name().and_then(|n| n.to_str());
            let file = file.ok_or_else(|| Problem::new(&path, "the file name must be UTF-8"))?;
            if file.starts_with('.') {
                continue;
            }
            let name = format!("{name}/{file}");
            if path.is_dir() {
                self.add_folder(&name, &path, skip)?;
            } else {
                self.add(name, &path)?;
            }
        }
        Ok(())
    }

    /// Every file, some more than once: an eval set in the agent folder has two names.
    pub fn files(&self) -> impl Iterator<Item = &Input> {
        self.0.values()
    }

    /// Hashes names, lengths and contents, so that moving bytes between files changes the result.
    pub fn sha256(&self) -> String {
        let mut hash = Sha256::new();
        for (name, input) in &self.0 {
            for bytes in [name.as_bytes(), &input.content] {
                hash.update((bytes.len() as u64).to_be_bytes());
                hash.update(bytes);
            }
        }
        hex(&hash.finalize())
    }

    /// The hash and every file by name, as text or else as base64.
    pub fn to_json(&self) -> String {
        let content = |i: &Input| match std::str::from_utf8(&i.content) {
            Ok(text) => json!({ "text": text }),
            Err(_) => json!({ "base64": STANDARD.encode(&i.content) }),
        };
        let files: Map<String, Value> = self
            .0
            .iter()
            .map(|(name, input)| (name.clone(), content(input)))
            .collect();
        json!({ "inputs_sha256": self.sha256(), "files": files }).to_string()
    }
}

/// Whether a part of `path`, as it is written, starts with a `.`. The parts `.` and `..` do not
/// count.
pub(crate) fn is_hidden(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, Component::Normal(name) if name.as_encoded_bytes().starts_with(b".")))
}

pub(crate) const HIDDEN: &str =
    "a hidden file (a name that starts with '.') cannot be part of an experiment";

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_keeps_every_byte() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), "é\n").unwrap();
        std::fs::write(dir.path().join("b"), [0xff, 0x00]).unwrap();
        let mut inputs = Inputs::default();
        inputs.add_folder("agent", dir.path(), &[]).unwrap();
        let copy: Value = serde_json::from_str(&inputs.to_json()).unwrap();
        assert_eq!(copy["inputs_sha256"], inputs.sha256());
        assert_eq!(copy["files"]["agent/a"]["text"], "é\n");
        assert_eq!(copy["files"]["agent/b"]["base64"], "/wA=");
    }

    #[test]
    fn dots_alone_are_not_hidden() {
        for (path, want) in [
            ("../evals/s.yaml", false),
            ("./s.yaml", false),
            ("a/.b/c", true),
            (".s.yaml", true),
        ] {
            assert_eq!(is_hidden(Path::new(path)), want, "{path}");
        }
    }
}
