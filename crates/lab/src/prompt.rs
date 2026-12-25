//! `lab prompt save`, `lab prompt use`, and the prompts of a deploy.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use gadk_prompts::{FileStore, Label, NewVersion, PromptStore as _, PromptVersion, validate_name};
use granit_parser::{Event, Parser};
use runtime::commands::{print_note, print_result, there_are};
use runtime::config::{PromptDoc, check_names, parse_yaml};
use runtime::{Error, Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::deploy;
use crate::env::Environment;
use crate::files::from_inside;
use crate::render::{Files, PROMPTS};
use crate::stage::{Staged, put_in_place, read_folder};

/// Adds the text in `file` as a version of `prompt` in the agent's folder `dir`.
pub async fn save(
    dir: &Path,
    agent: &str,
    prompt: &str,
    file: &Path,
    label: Option<&str>,
) -> Result<(), Error> {
    let setup = |e: &dyn std::fmt::Display| Error::Setup(e.to_string());
    validate_name(prompt).map_err(|e| setup(&e))?;
    // To gadk a '/' is a folder.
    if prompt.contains('/') {
        return Err(Error::Setup(format!(
            "prompt name {prompt:?} must not contain '/'"
        )));
    }
    let label = label.map(Label::new).transpose().map_err(|e| setup(&e))?;
    let template = std::fs::read_to_string(file).map_err(|e| Problem::new(file, e))?;
    if template.trim().is_empty() {
        return Err(Problem::new(file, "is empty").into());
    }
    check_names(dir)?;
    let prompts = dir.join("prompts");
    let path = prompts.join(format!("{prompt}.yaml"));
    let is_new = !path.exists();
    if !is_new {
        PromptDoc::load(&path, prompt)?;
        refuse_comments(&path)?;
    }

    let names = placeholders(&template);
    let store = FileStore::new(prompts);
    let (saved, created) = store
        .create_version_reporting(NewVersion {
            name: prompt.to_owned(),
            template,
            config: None,
            author: String::new(),
            message: String::new(),
        })
        .await
        .map_err(|e| setup(&e))?;
    let state = match (created, is_new) {
        (true, true) => "saved (new prompt)",
        (true, false) => "saved",
        (false, _) => "unchanged",
    };
    let version = saved.version;
    print_result(format_args!("{prompt} version {version} {state}"))?;
    if !names.is_empty() {
        print_note(format_args!(
            "warning: a run fails unless its session state has a value for: {}",
            names.join(", ")
        ));
    }
    if let Some(label) = &label {
        store
            .set_label(prompt, label, version, None)
            .await
            .map_err(Error::runtime)?;
        print_result(format_args!("{label} is now version {version}"))?;
    }
    if label != Some(Label::production()) {
        let labels = PromptDoc::load(&path, prompt)?.labels;
        let live = match labels.get("production") {
            Some(v) if *v == version => {
                print_result(format_args!("production is version {v}"))?;
                return Ok(());
            }
            Some(v) => format!("production is still version {v}"),
            None => "no version is in production, so agents cannot use this prompt yet".to_owned(),
        };
        print_result(format_args!(
            "{live}; to use version {version}: lab prompt save {agent} {prompt} --file {} --label production",
            shell_word(&file.display().to_string())
        ))?;
    }
    Ok(())
}

/// A prompt file in an environment, in the form in which gadk writes it. It has no `rollouts`:
/// until a later version of the platform handles them, an environment must not have any.
#[derive(Clone, Serialize, Deserialize)]
struct PromptFile {
    name: String,
    #[serde(default)]
    labels: BTreeMap<String, u32>,
    #[serde(default)]
    versions: Vec<PromptVersion>,
}

impl PromptFile {
    /// `path` names the file in a message.
    fn parse(path: &Path, content: &[u8]) -> Result<Self, Problem> {
        let bad = |e: &dyn std::fmt::Display| Problem::new(path, e);
        let text = std::str::from_utf8(content).map_err(|e| bad(&e))?;
        parse_yaml(text).map_err(|e| bad(&e))
    }

    fn to_yaml(&self) -> Result<Vec<u8>, Error> {
        let text = serde_saphyr::to_string(self).map_err(Error::runtime)?;
        Ok(text.into_bytes())
    }

    fn newest(&self) -> Option<u32> {
        self.versions.last().map(|v| v.version)
    }
}

/// Refuses `rollouts` in a prompt file of an environment.
pub fn refuse_rollouts(path: &Path, content: &[u8]) -> Result<(), Problem> {
    let text = String::from_utf8_lossy(content);
    let doc: PromptDoc = parse_yaml(&text).map_err(|e| Problem::new(path, e))?;
    if doc.rollouts.is_empty() {
        return Ok(());
    }
    let why = "rollouts: an environment cannot have any yet; remove the key";
    Err(Problem::new(path, why))
}

/// The prompts of a deploy, and what to tell about them.
pub struct Merged {
    pub files: Files,
    pub notes: Vec<String>,
}

/// Adds the versions in `source` to the prompt files that the environment has in `current`, whose
/// labels stay. Both are by the place in `files/`, and come with the agent folder they are in, for
/// messages.
pub fn merge(
    (source_dir, source): (&Path, &Files),
    (current_dir, current): (&Path, &Files),
) -> Result<Merged, Error> {
    let mut out = Merged {
        files: Files::new(),
        notes: Vec::new(),
    };
    let mut problems = Problems::default();
    for place in source.keys().chain(current.keys()).collect::<BTreeSet<_>>() {
        let new = source.get(place);
        let old = current.get(place);
        let below = place.strip_prefix("agent/").unwrap_or(place);
        let (new_path, old_path) = (source_dir.join(below), current_dir.join(below));
        let new = new.map(|c| PromptFile::parse(&new_path, c)).transpose()?;
        let old = match old {
            Some(content) => {
                refuse_rollouts(&old_path, content)?;
                Some(PromptFile::parse(&old_path, content)?)
            }
            None => None,
        };
        let name = place.strip_prefix(PROMPTS).unwrap_or(place);
        let name = name.trim_end_matches(".yaml");
        let merged = match (new, old) {
            (Some(new), None) => new,
            (Some(new), Some(old)) => {
                let mut changed = Vec::new();
                let merged = merge_one(new, old, &mut changed);
                for version in changed {
                    let why = format!(
                        "version {version} differs from the one in the environment, and versions never change; save the text as a new version"
                    );
                    problems.push(&new_path, why);
                }
                merged
            }
            (None, Some(old)) => {
                out.notes.push(format!(
                    "prompt {name} stays in the environment, although the agent no longer has it"
                ));
                old
            }
            (None, None) => continue,
        };
        if let (Some(live), Some(newest)) = (merged.labels.get("production"), merged.newest())
            && *live != newest
        {
            out.notes.push(format!(
                "prompt {name}: production is version {live}, the newest is {newest}"
            ));
        }
        out.files.insert(place.clone(), merged.to_yaml()?);
    }
    problems.into_result()?;
    Ok(out)
}

/// `old` with the versions and labels that only `new` has. Puts the versions with another text or
/// config into `changed`.
fn merge_one(new: PromptFile, old: PromptFile, changed: &mut Vec<u32>) -> PromptFile {
    let mut versions: BTreeMap<u32, PromptVersion> =
        old.versions.into_iter().map(|v| (v.version, v)).collect();
    for version in new.versions {
        match versions.get(&version.version) {
            Some(v) if v.template != version.template || v.config != version.config => {
                changed.push(version.version);
            }
            Some(_) => {}
            None => {
                versions.insert(version.version, version);
            }
        }
    }
    let mut labels = new.labels;
    labels.extend(old.labels);
    PromptFile {
        name: old.name,
        labels,
        versions: versions.into_values().collect(),
    }
}

/// `lab prompt use`: points the `production` label of a prompt in an environment at `version`.
pub fn use_version(
    env: &Environment,
    agent: &str,
    prompt: &str,
    version: u32,
) -> Result<(), Error> {
    let dir = env.agent_files(agent)?;
    let mut files = from_inside(&dir, read_folder(&dir)?)?;
    deploy::check_sums(&dir, &files).into_result()?;
    let place = format!("{PROMPTS}{prompt}.yaml");
    let Some(content) = files.get(&place) else {
        let names = files.keys().filter_map(|p| {
            let name = p.strip_prefix(PROMPTS)?;
            name.strip_suffix(".yaml").map(str::to_owned)
        });
        return Err(Error::Setup(format!(
            "no prompt {prompt:?} in {}; {}",
            dir.display(),
            there_are(names.collect())
        )));
    };
    let path = dir.join(&place);
    refuse_rollouts(&path, content)?;
    let mut file = PromptFile::parse(&path, content)?;
    if !file.versions.iter().any(|v| v.version == version) {
        let have: Vec<_> = file
            .versions
            .iter()
            .map(|v| v.version.to_string())
            .collect();
        let have = have.join(", ");
        let why = format!("no version {version}; there are: {have}");
        return Err(Problem::new(&path, why).into());
    }
    let before = file.labels.insert("production".to_owned(), version);
    if before == Some(version) {
        print_result(format_args!("{prompt}: production is version {version}"))?;
        return Ok(());
    }
    let content = file.to_yaml()?;
    deploy::set_sum(&dir, &mut files, &place, &content)?;
    files.insert(place, content);
    put_in_place(vec![Staged::write(&dir, &files)?])?;
    let was = before.map_or("no version".to_owned(), |v| format!("version {v}"));
    print_result(format_args!(
        "{prompt}: production is now version {version} in {}, before {was}",
        env.name
    ))?;
    Ok(())
}

/// `s` as one word of a shell command.
fn shell_word(s: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_./".contains(&b);
    if s.bytes().all(plain) {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// gadk writes the whole file anew when it saves a version, without its comments.
fn refuse_comments(path: &Path) -> Result<(), Problem> {
    let text = std::fs::read_to_string(path).map_err(|e| Problem::new(path, e))?;
    for event in Parser::new_from_str(&text) {
        let (event, span) = event.map_err(|_| Problem::new(path, "not valid YAML"))?;
        if matches!(event, Event::Comment(..)) {
            return Err(Problem::new(
                path,
                format!(
                    "line {}: saving rewrites the file, which would remove this comment; move it into a version's `message`, or delete it",
                    span.start.line()
                ),
            ));
        }
    }
    Ok(())
}

/// The placeholders in `text` that need a value from the session state, or an artifact, each once.
/// This is the rule of gadk's `inject_session_state`, which does not say which names it found.
fn placeholders(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    let mut before = None;
    while let Some(start) = rest.find('{') {
        before = rest[..start].chars().next_back().or(before);
        let opened = rest[start..].trim_start_matches('{');
        let Some(end) = opened.find(['{', '}']) else {
            break;
        };
        let name = &opened[..end];
        let after = &opened[end..];
        rest = after.trim_start_matches('}');
        if rest.len() == after.len() {
            // Another '{' comes first, so this is text.
            before = name.chars().next_back();
            continue;
        }
        let literal = matches!(before, Some('$' | '\\'));
        before = Some('}');
        let name = name.trim();
        let (name, optional) = match name.strip_suffix('?') {
            Some(name) => (name, true),
            None => (name, false),
        };
        // Agents have no artifacts here, so even an optional one fails.
        let needed = name.starts_with("artifact.") || (!optional && is_state_name(name));
        let shown = format!("{{{name}}}");
        if needed && !literal && !out.contains(&shown) {
            out.push(shown);
        }
    }
    out
}

fn is_state_name(name: &str) -> bool {
    let name = ["app:", "user:", "temp:"]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
        .unwrap_or(name);
    name.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_alphabetic() || c.is_numeric() || c == '_')
}
