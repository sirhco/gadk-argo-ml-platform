//! Errors, split by who can fix them: the author of a file, or the operator.

use std::fmt;
use std::path::{Path, PathBuf};

/// One thing wrong with one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub file: PathBuf,
    pub message: String,
}

impl Problem {
    pub fn new(file: impl AsRef<Path>, message: impl fmt::Display) -> Self {
        Self {
            file: file.as_ref().to_path_buf(),
            message: message.to_string(),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.file.display(), self.message)
    }
}

/// Every problem found, one per line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Problems(pub Vec<Problem>);

impl Problems {
    pub fn push(&mut self, file: impl AsRef<Path>, message: impl fmt::Display) {
        self.0.push(Problem::new(file, message));
    }

    /// The value, or `None` after recording the problem.
    pub fn check<T>(&mut self, result: Result<T, Problem>) -> Option<T> {
        result.map_err(|p| self.0.push(p)).ok()
    }

    pub fn into_result(self) -> Result<(), Error> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Error::Invalid(self))
        }
    }
}

impl fmt::Display for Problems {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, p) in self.0.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }
            write!(f, "{p}")?;
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The files are wrong; exit code 1.
    #[error("{0}")]
    Invalid(Problems),
    /// The setup is wrong or cannot be reached; exit code 1.
    #[error("{0}")]
    Setup(String),
    /// Something else failed; exit code 2.
    #[error("{0}")]
    Runtime(String),
}

impl Error {
    pub fn runtime(e: impl fmt::Display) -> Self {
        Self::Runtime(e.to_string())
    }

    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Invalid(_) | Self::Setup(_) => 1,
            Self::Runtime(_) => 2,
        }
    }
}

impl From<Problem> for Error {
    fn from(p: Problem) -> Self {
        Self::Invalid(Problems(vec![p]))
    }
}
