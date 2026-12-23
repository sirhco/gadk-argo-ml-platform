//! What `lab submit` sends: the files that the input hash covers, by their place in the team folder.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

use runtime::Error;
use runtime::commands::{experiment_path, load_team};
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
/// proves that nothing is missing, and that the pod will read what was checked here.
pub async fn collect(root: &Path, agent: &str, experiment: &str) -> Result<TeamFiles, Error> {
    let sent = read(root, agent, experiment).await?;
    check_size(&sent.files)?;
    let copy = tempfile::tempdir().map_err(Error::runtime)?;
    for (place, content) in &sent.files {
        let path = copy.path().join(place);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(Error::runtime)?;
        }
        std::fs::write(&path, content).map_err(Error::runtime)?;
    }
    let again = read(copy.path(), agent, experiment)
        .await
        .map_err(|e| Error::Setup(format!("the files do not work in another folder: {e}")))?;
    if again.files != sent.files {
        return Err(Error::Setup(
            "the files changed while they were read; try again".to_owned(),
        ));
    }
    Ok(sent)
}

async fn read(root: &Path, agent: &str, experiment: &str) -> Result<TeamFiles, Error> {
    let dir = root.join("agents").join(agent);
    let team = load_team(&root.join("models.yaml"), &root.join("tools.yaml"))?;
    let path = experiment_path(&dir, experiment)?;
    let plan = ExperimentPlan::load(&dir, &team, &path).await?;
    let mut files = BTreeMap::new();
    let mut outside = BTreeSet::new();
    for input in plan.inputs(&team, &[])?.files() {
        let Some(place) = place(root, &input.path) else {
            outside.insert(input.path.display().to_string());
            continue;
        };
        let before = files.insert(place, input.content.clone());
        if before.is_some_and(|b| b != input.content) {
            let path = input.path.display();
            return Err(Error::Setup(format!(
                "{path} changed while it was read; try again"
            )));
        }
    }
    if !outside.is_empty() {
        let list = outside.into_iter().collect::<Vec<_>>().join(", ");
        return Err(Error::Setup(format!(
            "outside the team folder {}, so it cannot be sent: {list}",
            root.display()
        )));
    }
    Ok(TeamFiles {
        files,
        env_names: plan.env_names(&team),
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

fn check_size(files: &BTreeMap<String, Vec<u8>>) -> Result<(), Error> {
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
