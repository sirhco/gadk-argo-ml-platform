//! `lab prompt save`.

use std::path::Path;

use gadk_prompts::{FileStore, Label, NewVersion, PromptStore as _, validate_name};
use granit_parser::{Event, Parser};
use runtime::commands::{print_note, print_result};
use runtime::config::{PromptDoc, check_names};
use runtime::{Error, Problem};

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
