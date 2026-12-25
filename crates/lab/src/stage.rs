//! Reads whole folders, and puts new contents of folders in place all at once or changes nothing.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use runtime::{Error, Problem};
use tempfile::TempDir;

use crate::render::Files;

/// The files in `dir` and below, and the links, which it does not follow; both without hidden names
/// and without the entries `skip` of `dir`.
fn walk(dir: &Path, skip: &[&str]) -> Result<(Vec<PathBuf>, Vec<PathBuf>), Problem> {
    let (mut files, mut links) = (Vec::new(), Vec::new());
    let mut open = vec![dir.to_path_buf()];
    while let Some(folder) = open.pop() {
        let failed = |e| Problem::new(&folder, e);
        for entry in std::fs::read_dir(&folder).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            let (kind, name) = (entry.file_type().map_err(failed)?, entry.file_name());
            let is_skipped = folder == dir && skip.iter().any(|s| name == *s);
            if is_skipped || name.as_encoded_bytes().starts_with(b".") {
                continue;
            }
            if kind.is_symlink() {
                links.push(entry.path());
            } else if kind.is_dir() {
                open.push(entry.path());
            } else {
                files.push(entry.path());
            }
        }
    }
    Ok((files, links))
}

/// The links in `dir` and below, without hidden ones and without the entries `skip` of `dir`.
pub fn find_links(dir: &Path, skip: &[&str]) -> Result<Vec<PathBuf>, Problem> {
    Ok(walk(dir, skip)?.1)
}

/// Every file in `dir` and below, without hidden ones and what is behind a link.
pub fn read_folder(dir: &Path) -> Result<Files, Error> {
    let mut out = Files::new();
    for path in walk(dir, &[])?.0 {
        let content = std::fs::read(&path).map_err(|e| Problem::new(&path, e))?;
        let place = path.strip_prefix(dir).unwrap_or(&path);
        let parts: Vec<_> = place.iter().map(|p| p.to_string_lossy()).collect();
        out.insert(parts.join("/"), content);
    }
    Ok(out)
}

/// Replaces the contents of a file at once or not at all. Its permissions stay.
pub fn replace_file(path: &Path, text: &str) -> Result<(), Error> {
    let replace = || {
        // Fails for a file that may not be written, which a rename would replace.
        let old = std::fs::File::options().write(true).open(path)?;
        let dir = path.parent().unwrap_or(path);
        let mut new = tempfile::Builder::new().prefix(".lab-").tempfile_in(dir)?;
        new.write_all(text.as_bytes())?;
        new.as_file()
            .set_permissions(old.metadata()?.permissions())?;
        new.persist(path)?;
        Ok(())
    };
    replace().map_err(|e| failed(path, &e))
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
            with(e, self.restore())
        })
    }

    fn undo(&mut self) -> Result<(), Error> {
        std::fs::rename(&self.target, self.path()).map_err(|e| self.not_restored(&e))?;
        self.restore()
    }

    fn restore(&mut self) -> Result<(), Error> {
        if !self.has_old() {
            return Ok(());
        }
        std::fs::rename(self.inside("old"), &self.target).map_err(|e| self.not_restored(&e))
    }

    /// Also for a link that leads nowhere from there.
    fn has_old(&self) -> bool {
        self.inside("old").symlink_metadata().is_ok()
    }

    /// Keeps the old contents where they are: it is the only copy.
    fn not_restored(&mut self, e: &std::io::Error) -> Error {
        let target = self.target.display();
        if !self.has_old() {
            return Error::Runtime(format!("{target}: {e}; it is new and was not removed"));
        }
        let old = self.inside("old");
        if let Some(work) = &mut self.work {
            work.disable_cleanup(true);
        }
        let old = old.display();
        Error::Runtime(format!("{target}: {e}; its old contents are in {old}"))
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

/// Replaces every target by its new contents. When one cannot be replaced, all stay as they were;
/// the error names those that could not be put back, and where their old contents are.
pub fn put_in_place(mut all: Vec<Staged>) -> Result<(), Error> {
    for i in 0..all.len() {
        if let Err(e) = all[i].swap() {
            return Err(undo_all(&mut all[..i], e));
        }
    }
    Ok(())
}

fn undo_all(done: &mut [Staged], e: Error) -> Error {
    done.iter_mut().rev().fold(e, |e, one| with(e, one.undo()))
}

/// `e`, and what went wrong while its effects were undone.
pub fn with(e: Error, undone: Result<(), Error>) -> Error {
    match undone {
        Ok(()) => e,
        Err(more) => Error::Runtime(format!("{e}\n{more}")),
    }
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

    #[cfg(unix)]
    #[test]
    fn a_failure_leaves_links_as_they_were() {
        let dir = tempfile::tempdir().unwrap();
        // Neither leads anywhere from the folder where the old contents wait.
        let links = [("a", "shared"), ("b", "nowhere")];
        std::fs::create_dir(dir.path().join("shared")).unwrap();
        for (name, to) in links {
            std::os::unix::fs::symlink(to, dir.path().join(name)).unwrap();
        }
        let staged = links.map(|(n, _)| Staged::write(&dir.path().join(n), &files("new")).unwrap());
        // The first is undone after its swap, the second in its swap.
        std::fs::remove_dir_all(staged[1].path()).unwrap();
        assert!(put_in_place(staged.into()).is_err());
        for (name, to) in links {
            let link = std::fs::read_link(dir.path().join(name));
            assert_eq!(link.ok(), Some(to.into()), "{name}");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn old_contents_that_cannot_be_put_back_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let names = ["first", "second", "third"];
        let stage = |text: &str| names.map(|n| Staged::write(&dir.path().join(n), &files(text)));
        let old = stage("old").into_iter().collect::<Result<_, _>>();
        put_in_place(old.unwrap()).unwrap();
        let mut staged = stage("new").map(Result::unwrap);
        for one in &mut staged {
            one.swap().unwrap();
        }
        // In the way of the new contents when they are taken back.
        for one in &staged[1..] {
            std::fs::create_dir_all(one.path().join("x")).unwrap();
        }
        let kept = [1, 2].map(|i: usize| staged[i].inside("old"));
        let e = undo_all(&mut staged, Error::Runtime("the cause".to_owned())).to_string();
        drop(staged);
        assert!(e.contains("the cause"), "{e}");
        for old in kept {
            assert!(e.contains(old.to_str().unwrap()), "{e}");
            assert_eq!(std::fs::read_to_string(old.join("a/b")).unwrap(), "old");
        }
        let first = dir.path().join("first/a/b");
        assert_eq!(std::fs::read_to_string(first).unwrap(), "old");
    }
}
