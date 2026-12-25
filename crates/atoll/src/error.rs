use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Fault {
    pub code: String,
    pub message: String,
}
pub type Result<T> = std::result::Result<T, Fault>;

impl Fault {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("22023", message)
    }
    pub fn syntax(message: impl Into<String>) -> Self {
        Self::new("42601", message)
    }
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new("0A000", message)
    }
    pub fn forbidden() -> Self {
        Self::new("42501", "this peer cannot serve that placement")
    }
    pub fn unavailable() -> Self {
        Self::new("57P03", "replica quorum unavailable or request expired")
    }
    pub fn overloaded() -> Self {
        Self::new("53300", "replica queue is full")
    }
    pub fn conflict() -> Self {
        Self::new("40001", "concurrent change, retry the transaction")
    }
    pub fn unknown_table() -> Self {
        Self::new("42P01", "unknown table")
    }
    pub fn too_large() -> Self {
        Self::new("54000", "request or result exceeds the configured limit")
    }
    pub fn internal() -> Self {
        Self::new("XX000", "internal database error")
    }
}
impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.code, self.message)
    }
}
impl std::error::Error for Fault {}
