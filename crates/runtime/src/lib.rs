//! Loads, runs, serves and compares gadk agents defined by a folder of files.

pub mod config;
pub mod error;
mod yaml_error;

pub use error::{Error, Problem, Problems};
