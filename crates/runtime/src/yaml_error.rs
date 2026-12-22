//! Describes a YAML error without quoting the file. serde-saphyr's own messages repeat values and
//! source lines, so each message here is built only from text that cannot come from the file.

use serde_saphyr::{Error, Location};

/// The place, the field when it is known, and what is wrong.
pub fn describe(error: &Error, text: &str) -> String {
    let what = message(error);
    let Some(at) = error.location() else {
        return what;
    };
    let place = format!("line {} column {}", at.line(), at.column());
    match key_before(text, at) {
        Some(key) => format!("{place}: `{key}`: {what}"),
        None => format!("{place}: {what}"),
    }
}

fn message(error: &Error) -> String {
    match error {
        Error::WithSnippet { error, .. } | Error::AliasError { error, .. } => message(error),
        // The `expected` texts come from the types in `config`, never from the file.
        Error::SerdeInvalidType { expected, .. }
        | Error::SerdeInvalidValue { expected, .. }
        | Error::SerdeInvalidLength { expected, .. } => format!("expected {expected}"),
        // serde-saphyr says "mapping start" and "sequence start".
        Error::Unexpected { expected, .. } => {
            format!("expected {}", expected.trim_end_matches(" start"))
        }
        Error::InvalidScalar { ty, .. } => format!("expected {ty}"),
        Error::SerdeUnknownVariant { expected, .. } => format!("expected {}", one_of(expected)),
        Error::SerdeUnknownField {
            field, expected, ..
        } => {
            let name = quoted(Some(field));
            format!("unknown key{name}, expected {}", one_of(expected))
        }
        Error::SerdeMissingField { field, .. } => format!("missing key `{field}`"),
        Error::DuplicateMappingKey { key, .. } => {
            format!("duplicate key{}", quoted(key.as_deref()))
        }
        Error::Eof { .. } => "the file ends too early".to_owned(),
        Error::MultipleDocuments { .. } => "the file must hold one YAML document".to_owned(),
        Error::ExternalMessage { .. } => "not valid YAML".to_owned(),
        Error::UnknownAnchor { .. } => "unknown YAML anchor".to_owned(),
        _ => "this value is not valid here".to_owned(),
    }
}

fn one_of(names: &[&str]) -> String {
    match names {
        [] => "no keys".to_owned(),
        [name] => format!("`{name}`"),
        _ => format!("one of `{}`", names.join("`, `")),
    }
}

fn quoted(key: Option<&str>) -> String {
    match key {
        Some(key) if looks_like_a_key(key) => format!(" `{key}`"),
        _ => String::new(),
    }
}

/// Whether a key may be shown. Every key of ours has this form; a value in a key's place, such as
/// a token, hardly ever does.
fn looks_like_a_key(key: &str) -> bool {
    (1..=32).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

/// The key whose value starts at `at`; serde-saphyr reports only the place.
fn key_before(text: &str, at: Location) -> Option<&str> {
    let (line, column) = (at.line() as usize, at.column() as usize);
    let start: usize = text
        .split_inclusive('\n')
        .take(line.checked_sub(1)?)
        .map(str::len)
        .sum();
    let in_line: usize = text[start..]
        .chars()
        .take(column.checked_sub(1)?)
        .map(char::len_utf8)
        .sum();
    let before = text[..start + in_line].trim_end().strip_suffix(':')?;
    let last_line = before.rsplit('\n').next()?;
    let key = last_line.rsplit(['{', ',', ' ']).next()?;
    // Only at the start of an entry, so that text in a comment or a value is never taken.
    let lead = last_line.strip_suffix(key)?.trim_end();
    (looks_like_a_key(key) && (lead.is_empty() || lead.ends_with(['{', ',', '-']))).then_some(key)
}
