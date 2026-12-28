use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub kind: NoticeKind,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NoticeKind {
    /// Part of the Bazel BEP file couldn't be parsed.
    BepParseError,
    /// No CODEOWNERS file is at the requested path, so the default locations were searched.
    CodeownersPathMissing,
}

impl Notice {
    pub fn bep_parse_error<T: Into<String>>(message: T) -> Self {
        Self {
            kind: NoticeKind::BepParseError,
            message: message.into(),
        }
    }

    pub fn codeowners_path_missing<T: Into<String>>(message: T) -> Self {
        Self {
            kind: NoticeKind::CodeownersPathMissing,
            message: message.into(),
        }
    }
}
