//! Reads whole folders, and puts new contents of folders in place all at once or changes nothing.

use std::path::{Path, PathBuf};

use runtime::inputs::folder_files;
use runtime::{Error, Problem};
use tempfile::TempDir;

use crate::render::Files;

/// Every file in `dir` and below, without hidden ones.
pub fn read_folder(dir: &Path) -> Result<Files, Error> {
    let mut out = Files::new();
    for (name, path) in folder_files("", dir, &[])? {
        let content = std::fs::read(&path).map_err(|e| Problem::new(&path, e))?;
        out.insert(name.trim_start_matches('/').to_owned(), content);
    }
    Ok(out)
}

/// New contents for the folder `target`, in a folder beside it until [`put_in_place`].
pub struct Staged {
    target: PathBuf,
    /// Has `new`, and later `old`. `None` only while it is dropped.
    work: Option<TempDir>,
    /// The folders above `target` that did not exist.
    made: Vec<PathBuf>,
}

impl Staged {
    pub fn write(target: &Path, files: &Files) -> Result<Self, Error> {
        let parent = target.parent().unwrap_or(target);
        let missing = parent.ancestors().take_while(|d| !d.exists());
        let mut staged = Self {
            target: target.to_path_buf(),
            work: None,
            made: missing.map(Path::to_path_buf).collect(),
        };
        std::fs::create_dir_all(parent).map_err(|e| failed(parent, &e))?;
        let work = tempfile::Builder::new().prefix(".lab-").tempdir_in(parent);
        staged.work = Some(work.map_err(|e| failed(parent, &e))?);
        std::fs::create_dir(staged.path()).map_err(|e| failed(parent, &e))?;
        staged.add("", files)?;
        Ok(staged)
    }

    /// Writes more files to `folder` in the new contents.
    pub fn add(&self, folder: &str, files: &Files) -> Result<(), Error> {
        for (place, content) in files {
            let path = self.path().join(folder).join(place);
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| failed(dir, &e))?;
            }
            std::fs::write(&path, content).map_err(|e| failed(&path, &e))?;
        }
        Ok(())
    }

    /// Where the new contents are until they are in place.
    pub fn path(&self) -> PathBuf {
        self.inside("new")
    }

    fn inside(&self, name: &str) -> PathBuf {
        let work = self.work.as_ref().map_or(Path::new(""), TempDir::path);
        work.join(name)
    }

    fn swap(&mut self) -> Result<(), Error> {
        let has_old = self.target.symlink_metadata().is_ok();
        if has_old {
            let moved = std::fs::rename(&self.target, self.inside("old"));
            moved.map_err(|e| failed(&self.target, &e))?;
        }
        std::fs::rename(self.path(), &self.target).map_err(|e| {
            let e = failed(&self.target, &e);
            self.restore().err().unwrap_or(e)
        })
    }

    fn undo(&mut self) -> Result<(), Error> {
        let removed = std::fs::rename(&self.target, self.path());
        removed.map_err(|e| failed(&self.target, &e))?;
        self.restore()
    }

    fn restore(&mut self) -> Result<(), Error> {
        let old = self.inside("old");
        if !old.exists() {
            return Ok(());
        }
        std::fs::rename(&old, &self.target).map_err(|e| {
            // The only copy.
            if let Some(work) = &mut self.work {
                work.disable_cleanup(true);
            }
            let (target, old) = (self.target.display(), old.display());
            Error::Runtime(format!("{target}: {e}; its old contents are in {old}"))
        })
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        self.work = None;
        // One that has something in it stays.
        for dir in &self.made {
            let _ = std::fs::remove_dir(dir);
        }
    }
}

/// Replaces every target by its new contents. When one cannot be replaced, all stay as they were.
pub fn put_in_place(mut all: Vec<Staged>) -> Result<(), Error> {
    for i in 0..all.len() {
        if let Err(e) = all[i].swap() {
            for done in all[..i].iter_mut().rev() {
                done.undo()?;
            }
            return Err(e);
        }
    }
    Ok(())
}

fn failed(path: &Path, e: &std::io::Error) -> Error {
    Error::Runtime(format!("{}: {e}", path.display()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn files(text: &str) -> Files {
        [("a/b".to_owned(), text.into())].into()
    }

    #[test]
    fn a_failure_at_the_last_step_leaves_every_folder_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let read = |name: &str| std::fs::read_to_string(dir.path().join(name).join("a/b")).unwrap();
        let stage = |text: &str| {
            let one = ["first", "second"].map(|n| Staged::write(&dir.path().join(n), &files(text)));
            one.into_iter().collect::<Result<Vec<_>, _>>().unwrap()
        };
        put_in_place(stage("old")).unwrap();
        let mut staged = stage("new");
        staged.push(Staged::write(&dir.path().join("made/x"), &files("new")).unwrap());
        std::fs::remove_dir_all(staged[1].path()).unwrap();
        assert!(put_in_place(staged).is_err());
        assert_eq!([read("first"), read("second")], ["old", "old"]);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);

        put_in_place(stage("new")).unwrap();
        assert_eq!([read("first"), read("second")], ["new", "new"]);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
