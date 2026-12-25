//! The files that go to a cluster, by their place in the team folder, and what `lab submit` sends:
//! those that the input hash covers.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use runtime::Error;
use runtime::commands::{experiment_path, load_team};
use runtime::error::Problem;
use runtime::experiment::ExperimentPlan;

/// A ConfigMap holds 1 MiB of contents.
const MAX_BYTES: usize = 1_000_000;
/// The paths are in the Job and in its pod. etcd takes 1.5 MiB for each object.
const MAX_PATH_BYTES: usize = 1_000_000;
/// What a file adds to the Job and the ConfigMap besides its path and its contents, rounded up.
const BYTES_PER_FILE: usize = 100;

pub struct TeamFiles {
    /// By path, with `/` between its parts.
    pub files: BTreeMap<String, Vec<u8>>,
    /// The environment variables with the keys the experiment needs.
    pub env_names: BTreeSet<String>,
}

/// Checks an experiment and collects its files. Loading it again from a copy with the same layout
/// proves that nothing is missing, that the pod will read what was checked here, and that its hash
/// is that of a local run.
pub async fn collect(root: &Path, agent: &str, experiment: &str) -> Result<TeamFiles, Error> {
    let (sent, hash) = read(root, agent, experiment).await?;
    check_size(&sent.files)?;
    let copy = tempfile::tempdir().map_err(Error::runtime)?;
    for (place, content) in &sent.files {
        let path = copy.path().join(place);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(Error::runtime)?;
        }
        std::fs::write(&path, content).map_err(Error::runtime)?;
    }
    let elsewhere = "the files do not work in another folder";
    let (again, hash_again) = read(copy.path(), agent, experiment)
        .await
        .map_err(|e| Error::Setup(format!("{elsewhere}: {e}")))?;
    if hash_again == hash && again.files == sent.files {
        return Ok(again);
    }
    let (_, hash_now) = read(root, agent, experiment).await?;
    Err(Error::Setup(if hash_now == hash {
        format!("{elsewhere}: a copy of them gives another experiment, perhaps because of a link")
    } else {
        "the files changed while they were read; try again".to_owned()
    }))
}

/// The files and their hash. Refuses those that must not be sent, or would be other files in the pod.
async fn read(root: &Path, agent: &str, experiment: &str) -> Result<(TeamFiles, String), Error> {
    let dir = root.join("agents").join(agent);
    let team = load_team(&root.join("models.yaml"), &root.join("tools.yaml"))?;
    let path = experiment_path(&dir, experiment)?;
    let plan = ExperimentPlan::load(&dir, &team, &path).await?;
    let inputs = plan.inputs(&team, &[])?;
    let read = inputs.files().map(|i| (i.path.clone(), i.content.clone()));
    let files = places(root, read, plan.moved_agent_files()?)?;
    let env_names = plan.env_names(&team);
    Ok((TeamFiles { files, env_names }, inputs.sha256()))
}

/// Files that were read from the team folder `root`, by their place in it. Refuses those that must
/// not leave it, or that would be other files in a pod, which has no links. `moved` has the agent
/// files that are not where their name says.
pub fn places(
    root: &Path,
    read: impl IntoIterator<Item = (PathBuf, Vec<u8>)>,
    moved: BTreeMap<PathBuf, PathBuf>,
) -> Result<BTreeMap<String, Vec<u8>>, Error> {
    let real_root = root.canonicalize().map_err(|e| Problem::new(root, e))?;
    let mut files = BTreeMap::new();
    let mut names: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    let mut refused = BTreeSet::new();
    for (path, content) in read {
        let path = &path;
        let failed = |e| Problem::new(path, e);
        let real = path.canonicalize().map_err(failed)?;
        let place = match allowed_place(root, &real_root, path, &real) {
            Ok(place) => place,
            Err(why) => {
                refused.insert(format!("{}: {why}", path.display()));
                continue;
            }
        };
        // The link may have led elsewhere when the content was read. What is sent is what the path
        // that was checked has.
        let is_same = std::fs::read(&real).map_err(failed)? == content;
        let before = files.insert(place.clone(), content.clone());
        if !is_same || before.is_some_and(|b| b != content) {
            return Err(Problem::new(path, "changed while it was read; try again").into());
        }
        names.entry(real).or_default().insert(place);
    }
    // On a disk that ignores case, one file can have two names. In the pod it would be two files.
    for place in names.values().filter(|n| n.len() > 1).flatten() {
        if !is_exact(root, place) {
            refused.insert(format!(
                "{}: the file's own name is written in another way, such as in another case; use that one",
                root.join(place).display()
            ));
        }
    }
    // What an agent file refers to is looked for where a link leads, and in the pod where it is
    // written. Both can exist and differ.
    for (path, real) in moved {
        refused.insert(format!(
            "{}: leads to {}, and in the pod, which has no links, an agent file can then use others than here; put the file itself in the agent folder, and refer to it by its own name",
            path.display(),
            real.display()
        ));
    }
    if !refused.is_empty() {
        let list = refused.into_iter().collect::<Vec<_>>().join("\n");
        return Err(Error::Setup(format!("not for a cluster:\n{list}")));
    }
    Ok(files)
}

/// The same for `files` of a deploy, which were read from the folder `dir` and are by their place in
/// it. They are written again, so a link would bring in a file from elsewhere.
pub fn from_inside(
    dir: &Path,
    files: BTreeMap<String, Vec<u8>>,
) -> Result<BTreeMap<String, Vec<u8>>, Error> {
    let read = files.into_iter().map(|(place, c)| (dir.join(place), c));
    places(dir, read, BTreeMap::new())
}

/// Refuses a `path` that leads out of the team folder `root`, or to something hidden in it. There
/// may be nothing at `path`.
pub fn check_inside(path: &Path, root: &Path) -> Result<(), Error> {
    if path.symlink_metadata().is_err() {
        return Ok(());
    }
    let real = |p: &Path| p.canonicalize().map_err(|e| Problem::new(p, e));
    check_real(&real(root)?, &real(path)?).map_err(|why| Problem::new(path, why))?;
    Ok(())
}

/// Why nothing may be used that is really at `real`.
fn check_real(real_root: &Path, real: &Path) -> Result<(), String> {
    let to = real.display();
    let Ok(below) = real.strip_prefix(real_root) else {
        let root = real_root.display();
        return Err(format!("leads to {to}, outside the team folder {root}"));
    };
    let is_hidden = |part: &OsStr| part.as_encoded_bytes().starts_with(b".");
    if below.iter().any(is_hidden) {
        return Err(format!("leads to {to}, which is hidden"));
    }
    Ok(())
}

/// The place of the file `path`, which leads to `real`, or why it is not sent.
fn allowed_place(
    root: &Path,
    real_root: &Path,
    path: &Path,
    real: &Path,
) -> Result<String, String> {
    check_real(real_root, real)?;
    let place = place(root, path).ok_or("by its name, it is outside the team folder")?;
    // `..` after a link leads to another folder than the name says.
    if root.join(&place).canonicalize().ok().as_deref() != Some(real) {
        let to = real.display();
        return Err(format!(
            "leads through a link to {to}, and in the pod, which has no links, it would not"
        ));
    }
    Ok(place)
}

/// Whether the folders have each part of `place` just as it is written.
fn is_exact(root: &Path, place: &str) -> bool {
    let mut folder = root.to_path_buf();
    place.split('/').all(|part| {
        let mut entries = std::fs::read_dir(&folder).into_iter().flatten().flatten();
        let is_there = entries.any(|e| e.file_name() == part);
        folder.push(part);
        is_there
    })
}

/// The path of a file below `root`; `None` when it is outside.
fn place(root: &Path, path: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for part in path.strip_prefix(root).ok()?.components() {
        match part {
            Component::Normal(name) => parts.push(name.to_str()?),
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(parts.join("/"))
}

/// Whether one ConfigMap and the object that names its files can hold them.
pub fn check_size(files: &BTreeMap<String, Vec<u8>>) -> Result<(), Error> {
    let total: usize = files.values().map(Vec::len).sum();
    if total > MAX_BYTES {
        let mut largest: Vec<_> = files.iter().map(|(place, c)| (c.len(), place)).collect();
        largest.sort_by_key(|(size, _)| Reverse(*size));
        let lines = largest.iter().take(5);
        let lines = lines.map(|(size, place)| format!("\n{size}  {place}"));
        return Err(Error::Setup(format!(
            "the files have {total} bytes, and a cluster takes at most {MAX_BYTES}; the largest are:{}",
            lines.collect::<String>()
        )));
    }
    let paths: usize = files.keys().map(|place| place.len() + BYTES_PER_FILE).sum();
    if paths > MAX_PATH_BYTES {
        return Err(Error::Setup(format!(
            "{} files are too many for a cluster: their paths, with {BYTES_PER_FILE} bytes more for each file, take {paths} bytes, and at most {MAX_PATH_BYTES} are possible",
            files.len()
        )));
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::job::Submission;

    /// As many files as are accepted, with paths of `path` bytes and all the contents.
    fn largest(path: usize) -> BTreeMap<String, Vec<u8>> {
        let count = MAX_PATH_BYTES / (path + BYTES_PER_FILE);
        let mut files: BTreeMap<_, _> = (0..count)
            .map(|i| (format!("{i:0>path$}"), vec![b'x'; MAX_BYTES / count]))
            .collect();
        let rest = MAX_BYTES - MAX_BYTES / count * count;
        files
            .first_entry()
            .unwrap()
            .get_mut()
            .extend(vec![b'x'; rest]);
        files
    }

    #[test]
    fn a_cluster_takes_the_largest_accepted_files() {
        // etcd's default for one object, and the API server's for one request.
        const OBJECT: usize = 1_572_864;
        const REQUEST: usize = 3 * 1_048_576;
        let digest = "0".repeat(64);
        let cluster = runtime::config::parse_yaml(&format!(
            "namespace: n\nimage: 'r/r@sha256:{digest}'\nreports: gs://b\n"
        ))
        .unwrap();
        for path in [11, 200, 4000] {
            let mut files = largest(path);
            check_size(&files).unwrap();
            let submission = Submission {
                cluster: &cluster,
                agent: "a",
                experiment: "x",
                user: "u",
                mark: "m",
                git: None,
                env_names: &BTreeSet::new(),
                files: &files,
            };
            // The Job is stored more compactly than as JSON.
            let job = submission.job("j").to_string().len();
            assert!(job + 100_000 < OBJECT, "{path}: {job}");
            let map = submission.config_map("j", "u").to_string().len();
            assert!(map < REQUEST, "{path}: {map}");
            // Stored, the contents are not base64. Each key comes twice: with its contents, and in
            // `managedFields`.
            let stored = MAX_BYTES + files.len() * 40;
            assert!(stored + 100_000 < OBJECT, "{path}: {stored}");

            files.insert("y".repeat(path + BYTES_PER_FILE), Vec::new());
            assert!(check_size(&files).is_err());
        }
    }

    #[test]
    fn a_place_is_inside_the_team_folder() {
        let place = |path: &str| place(Path::new("/t"), Path::new(path));
        let inside = Some("agents/b/evals/s.yaml".to_owned());
        assert_eq!(place("/t/agents/b/experiments/../evals/./s.yaml"), inside);
        assert_eq!(place("/t/agents/../../t/models.yaml"), None);
        assert_eq!(place("/team/models.yaml"), None);
    }
}
