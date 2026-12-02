//! The outcome file `trunk flakytests` reads (`cli/src/outcome.rs`): the cause a run writes, which
//! tells a failed test run from a failure of this CLI when both exit with the same code.

mod common;

use std::path::Path;

use assert_cmd::{Command, cargo};
use common::{
    command_builder::CommandBuilder,
    utils::{
        generate_mock_git_repo, generate_mock_invalid_junit_xmls,
        generate_mock_valid_junit_xmls_with_failures,
    },
};
use constants::TRUNK_ANALYTICS_CLI_OUTCOME_FILE_ENV;
use pretty_assertions::assert_eq;
use serde_json::{Value, json};
use tempfile::tempdir;
use test_utils::mock_server::MockServerBuilder;

fn outcome(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_tests_are_the_cause_even_when_the_test_process_exits_like_a_panic() {
    let temp_dir = tempdir().unwrap();
    generate_mock_git_repo(&temp_dir);
    generate_mock_valid_junit_xmls_with_failures(&temp_dir);
    let outcome_file = temp_dir.path().join("outcome.json");

    let state = MockServerBuilder::new().spawn_mock_server().await;
    CommandBuilder::upload(temp_dir.path(), state.host.clone())
        .test_process_exit_code(101)
        .command()
        .env(TRUNK_ANALYTICS_CLI_OUTCOME_FILE_ENV, &outcome_file)
        .assert()
        .code(101);

    assert_eq!(
        outcome(&outcome_file),
        json!({ "cause": "tests_failed", "exitCode": 101 })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repo_root_that_is_not_a_git_repository_is_a_config_error() {
    let temp_dir = tempdir().unwrap();
    generate_mock_git_repo(&temp_dir);
    let outcome_file = temp_dir.path().join("outcome.json");

    let state = MockServerBuilder::new().spawn_mock_server().await;
    CommandBuilder::upload(temp_dir.path(), state.host.clone())
        .repo_root("../")
        .command()
        .env(TRUNK_ANALYTICS_CLI_OUTCOME_FILE_ENV, &outcome_file)
        .assert()
        .code(70);

    assert_eq!(
        outcome(&outcome_file),
        json!({ "cause": "config_error", "exitCode": 70 })
    );
}

#[test]
fn invalid_test_reports_fail_validation() {
    let temp_dir = tempdir().unwrap();
    generate_mock_invalid_junit_xmls(&temp_dir);
    let outcome_file = temp_dir.path().join("outcome.json");

    CommandBuilder::validate(temp_dir.path())
        .command()
        .env(TRUNK_ANALYTICS_CLI_OUTCOME_FILE_ENV, &outcome_file)
        .assert()
        .code(1);

    assert_eq!(
        outcome(&outcome_file),
        json!({ "cause": "validation_failed", "exitCode": 1 })
    );
}

#[test]
fn an_invalid_command_line_is_usage_and_help_is_success() {
    let temp_dir = tempdir().unwrap();
    let outcome_file = temp_dir.path().join("outcome.json");
    let run = |args: &[&str]| {
        Command::new(cargo::cargo_bin!())
            .args(args)
            .env(TRUNK_ANALYTICS_CLI_OUTCOME_FILE_ENV, &outcome_file)
            .assert()
    };

    run(&["upload", "--no-such-flag"]).code(2);
    assert_eq!(
        outcome(&outcome_file),
        json!({ "cause": "usage", "exitCode": 2 })
    );

    run(&["--help"]).code(0);
    assert_eq!(
        outcome(&outcome_file),
        json!({ "cause": "success", "exitCode": 0 })
    );
}

#[test]
fn nothing_is_written_when_trunk_did_not_ask() {
    let temp_dir = tempdir().unwrap();
    generate_mock_invalid_junit_xmls(&temp_dir);

    CommandBuilder::validate(temp_dir.path())
        .command()
        .env_remove(TRUNK_ANALYTICS_CLI_OUTCOME_FILE_ENV)
        .assert()
        .code(1);

    assert!(!temp_dir.path().join("outcome.json").exists());
}
