//! Why a run ended, for the `trunk` CLI that started it. `trunk flakytests` runs this CLI as a
//! child and reports how the run ended, but the exit code alone can't say whether the tests
//! failed or this CLI did: `test` and `upload --test-process-exit-code` pass the test process's
//! code through, and `cargo test` fails with 101, the same code as a panic here.
//!
//! So when `trunk` sets [`TRUNK_ANALYTICS_CLI_OUTCOME_FILE_ENV`], a run writes
//! `{"cause":"running"}` there as it starts, and its [`Cause`] and exit code as it exits. A run that
//! dies in between leaves `running`, which `trunk` reads as a crash. Without the variable nothing
//! is written, so a run that `trunk` didn't start, or an older `trunk`, is unchanged.
//!
//! The cause names are a contract with trunk2's `cli-core` (`analytics_cli::Cause`), which reads a
//! name it doesn't know as `unknown`; rename one only together with it.

use std::{path::PathBuf, sync::Once};

use constants::TRUNK_ANALYTICS_CLI_OUTCOME_FILE_ENV;
use serde::Serialize;
use serde_json::json;

use crate::{
    error_report::ErrorKind,
    exit_code::ExitCode,
    summary_output::{ErrorSummary, UploadReport, ValidateReport},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    /// Tests passed or every failure was quarantined; also `summary-output-schema`.
    Success,
    /// Tests failed and weren't quarantined, or the test process exited non-zero: the exit code
    /// is the tests', not this CLI's.
    TestsFailed,
    /// `validate` found errors in the test reports.
    ValidationFailed,
    /// `github-annotations` had nothing to print.
    NoAnnotations,
    /// The run got SIGINT or SIGTERM (Ctrl-C on Windows), e.g. because the CI job was canceled.
    Canceled,
    /// The command line was invalid.
    Usage,
    /// Trunk rejected the token or org slug, the repo root isn't a git repository, or the run
    /// stopped early: a problem with the run's setup, not with this CLI.
    ConfigError,
    /// This CLI hit an error and exited 0 rather than fail the CI job.
    FailedOpen,
    /// This CLI panicked.
    Crash,
}

impl Cause {
    pub fn of_upload(report: &UploadReport) -> Self {
        let exit_code = report.cli_exit_code();
        let blocked = report
            .error
            .as_ref()
            .is_some_and(|error| error.kind.blocks_quarantining());
        // `ExitCode`'s `==` compares numbers, and a test process can exit 70 too, so match the
        // variant.
        if matches!(exit_code, ExitCode::Error) || (exit_code.is_success() && blocked) {
            Self::ConfigError
        } else if !exit_code.is_success() {
            Self::TestsFailed
        } else if report.error.is_some() {
            Self::FailedOpen
        } else {
            Self::Success
        }
    }

    pub fn of_validate(report: &ValidateReport) -> Self {
        if report.exit_code.is_success() {
            Self::Success
        } else {
            Self::ValidationFailed
        }
    }

    pub fn of_error(error: &ErrorSummary) -> Self {
        match (error.exit_code, error.kind) {
            (Some(ExitCode::Error), _)
            | (_, ErrorKind::Unauthorized | ErrorKind::GitRepository | ErrorKind::Interrupted) => {
                Self::ConfigError
            }
            _ => Self::FailedOpen,
        }
    }

    pub fn of_github_annotations(exit_code: ExitCode) -> Self {
        if exit_code.is_success() {
            Self::Success
        } else {
            Self::NoAnnotations
        }
    }

    /// A clap error exits 0 for `--help` and `--version`.
    pub fn of_parse_error(exit_code: i32) -> Self {
        if exit_code == 0 {
            Self::Success
        } else {
            Self::Usage
        }
    }
}

fn path() -> Option<PathBuf> {
    std::env::var_os(TRUNK_ANALYTICS_CLI_OUTCOME_FILE_ENV)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

/// Best-effort: a write that fails leaves `trunk` with the previous contents, or none, and never
/// changes this run's exit code.
fn write(body: serde_json::Value) {
    if let Some(path) = path() {
        let _ = std::fs::write(path, body.to_string());
    }
}

/// The first thing a run does: until [`finish`] replaces it, `trunk` reads the run as one that died.
pub fn start() {
    write(json!({ "cause": "running" }));
}

pub fn finish(cause: Cause, exit_code: i32) {
    write(json!({ "cause": cause, "exitCode": exit_code }));
}

/// Writes [`Cause::Crash`] when the run panics, then runs the hook it replaced. Sentry's panic
/// hook, set up later, wraps this one, so its report is unchanged.
pub fn record_panics() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            finish(Cause::Crash, ExitCode::Panic.code());
            previous(info);
        }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cause_names_are_the_contract_with_trunk() {
        let names = [
            (Cause::Success, "success"),
            (Cause::TestsFailed, "tests_failed"),
            (Cause::ValidationFailed, "validation_failed"),
            (Cause::NoAnnotations, "no_annotations"),
            (Cause::Canceled, "canceled"),
            (Cause::Usage, "usage"),
            (Cause::ConfigError, "config_error"),
            (Cause::FailedOpen, "failed_open"),
            (Cause::Crash, "crash"),
        ];
        for (cause, name) in names {
            assert_eq!(serde_json::to_value(cause).unwrap(), json!(name));
        }
    }

    #[test]
    fn a_failed_run_is_a_setup_problem_only_when_it_blocks_quarantining() {
        for kind in [
            ErrorKind::Unauthorized,
            ErrorKind::GitRepository,
            ErrorKind::Interrupted,
        ] {
            assert_eq!(
                Cause::of_error(&error(kind)),
                Cause::ConfigError,
                "{kind:?}"
            );
        }
        for kind in [ErrorKind::ConnectionRefused, ErrorKind::Other] {
            assert_eq!(Cause::of_error(&error(kind)), Cause::FailedOpen, "{kind:?}");
        }
    }

    #[test]
    fn help_and_version_succeed_and_any_other_parse_error_is_usage() {
        assert_eq!(Cause::of_parse_error(0), Cause::Success);
        assert_eq!(Cause::of_parse_error(2), Cause::Usage);
    }

    fn error(kind: ErrorKind) -> ErrorSummary {
        ErrorSummary {
            kind,
            message: None,
            error: String::new(),
            causes: Vec::new(),
            explanation: None,
            settings_url: None,
            exit_code: kind.exit_code(),
        }
    }
}
