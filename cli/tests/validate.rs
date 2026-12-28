mod common;

use std::{fs, io::Write, path::PathBuf};

use common::{
    command_builder::CommandBuilder,
    utils::{
        generate_mock_bazel_bep, generate_mock_codeowners, generate_mock_invalid_junit_xmls,
        generate_mock_missing_filepath_suboptimal_junit_xmls, generate_mock_suboptimal_junit_xmls,
        generate_mock_valid_junit_xmls, write_junit_xml_to_dir,
    },
};
use predicates::prelude::*;
use superconsole::{
    Line, Span,
    style::{Color, Stylize, style},
};
use tempfile::{TempDir, tempdir};

#[test]
fn validate_success() {
    let temp_dir = tempdir().unwrap();
    generate_mock_valid_junit_xmls(&temp_dir);
    generate_mock_codeowners(&temp_dir);

    let assert = CommandBuilder::validate(temp_dir.path())
        .command()
        .assert()
        .success()
        .stdout(predicate::str::contains(
            Line::from_iter([
                Span::new_styled(style(String::from("0")).with(Color::Red)).unwrap(),
                Span::new_unstyled(String::from(" errors")).unwrap(),
            ])
            .render(),
        ))
        .stdout(predicate::str::contains(
            Line::from_iter([
                Span::new_styled(style(String::from("0")).with(Color::Green)).unwrap(),
                Span::new_unstyled(String::from(" valid files, ")).unwrap(),
                Span::new_styled(style(String::from("1")).with(Color::Yellow)).unwrap(),
                Span::new_unstyled(String::from(" file with warnings, and ")).unwrap(),
                Span::new_styled(style(String::from("0")).with(Color::Red)).unwrap(),
                Span::new_unstyled(String::from(" files with errors, with 1 file total")).unwrap(),
            ])
            .render(),
        ))
        .stdout(predicate::str::contains("Checking for codeowners file..."))
        .stdout(predicate::str::contains("Found codeowners path:"));

    println!("{assert}");
}

#[test]
fn validate_junit_and_bep() {
    let temp_dir = tempdir().unwrap();

    let assert = CommandBuilder::validate(temp_dir.path())
        .bazel_bep_path("bep.json")
        .command()
        .arg("--junit-paths")
        .arg("./*")
        .assert()
        .failure()
        .stderr(predicate::str::contains("the argument '--bazel-bep-path <BAZEL_BEP_PATH>' cannot be used with '--junit-paths <JUNIT_PATHS>'"));

    println!("{assert}");
}

#[test]
fn validate_no_junits() {
    let temp_dir = tempdir().unwrap();

    let assert = CommandBuilder::validate(temp_dir.path())
        .command()
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "No test output files found to validate",
        ));

    println!("{assert}");
}

#[test]
fn validate_empty_junit_paths() {
    let temp_dir = tempdir().unwrap();

    let assert = CommandBuilder::validate(temp_dir.path())
        .junit_paths("")
        .command()
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "error: a value is required for '--junit-paths <JUNIT_PATHS>' but none was supplied",
        ));

    println!("{assert}");
}

#[test]
fn validate_invalid_junits_no_codeowners() {
    let temp_dir = tempdir().unwrap();
    generate_mock_invalid_junit_xmls(&temp_dir);

    let assert = CommandBuilder::validate(temp_dir.path())
        .command()
        .assert()
        .failure()
        .stdout(predicate::str::contains(
            Line::from_iter([
                Span::new_styled(style(String::from("0")).with(Color::Yellow)).unwrap(),
                Span::new_unstyled(String::from(" warnings, and ")).unwrap(),
                Span::new_styled(style(String::from("1")).with(Color::Red)).unwrap(),
                Span::new_unstyled(String::from(" error")).unwrap(),
            ])
            .render(),
        ))
        .stdout(predicate::str::contains("test suite names are missing"))
        .stdout(predicate::str::contains("Checking for codeowners file..."))
        .stdout(predicate::str::contains("No codeowners file found"));

    println!("{assert}");
}

#[test]
fn validate_empty_xml() {
    let temp_dir = tempdir().unwrap();
    let empty_xml = "";
    write_junit_xml_to_dir(empty_xml, &temp_dir);

    let assert = CommandBuilder::validate(temp_dir.path())
        .command()
        .assert()
        .success()
        .stdout(predicate::str::contains(
            Line::from_iter([
                Span::new_styled(style(String::from("1")).with(Color::Yellow)).unwrap(),
                Span::new_unstyled(String::from(" warning, and ")).unwrap(),
                Span::new_styled(style(String::from("0")).with(Color::Red)).unwrap(),
                Span::new_unstyled(String::from(" errors")).unwrap(),
            ])
            .render(),
        ))
        .stdout(predicate::str::contains("no reports found"));

    println!("{assert}");
}

#[test]
fn validate_invalid_xml() {
    let temp_dir = tempdir().unwrap();
    let invalid_xml = "<bad<attrs<><><";
    write_junit_xml_to_dir(invalid_xml, &temp_dir);

    let assert = CommandBuilder::validate(temp_dir.path())
        .command()
        .assert()
        .failure()
        .stdout(predicate::str::contains(
            Line::from_iter([
                Span::new_styled(style(String::from("0")).with(Color::Yellow)).unwrap(),
                Span::new_unstyled(String::from(" warnings, and ")).unwrap(),
                Span::new_styled(style(String::from("1")).with(Color::Red)).unwrap(),
                Span::new_unstyled(String::from(" error")).unwrap(),
            ])
            .render(),
        ))
        .stdout(predicate::str::contains("syntax error: tag not closed"));

    println!("{assert}");
}

#[test]
fn validate_suboptimal_junits() {
    let temp_dir = tempdir().unwrap();
    generate_mock_suboptimal_junit_xmls(&temp_dir);

    let assert = CommandBuilder::validate(temp_dir.path())
        .command()
        .assert()
        .success()
        .stdout(predicate::str::contains(
            Line::from_iter([
                Span::new_styled(style(String::from("1")).with(Color::Yellow)).unwrap(),
                Span::new_unstyled(String::from(" warning, and ")).unwrap(),
                Span::new_styled(style(String::from("0")).with(Color::Red)).unwrap(),
                Span::new_unstyled(String::from(" errors")).unwrap(),
            ])
            .render(),
        ))
        .stdout(predicate::str::contains(
            "report has stale (> 1 hour(s)) timestamps",
        ));

    println!("{assert}");
}

#[test]
fn validate_missing_filepath_suboptimal_junits() {
    let temp_dir = tempdir().unwrap();
    generate_mock_missing_filepath_suboptimal_junit_xmls(&temp_dir);
    generate_mock_codeowners(&temp_dir);

    let assert = CommandBuilder::validate(temp_dir.path())
        .command()
        .assert()
        .success()
        .stdout(predicate::str::contains(
            Line::from_iter([
                Span::new_styled(style(String::from("2")).with(Color::Yellow)).unwrap(),
                Span::new_unstyled(String::from(" warnings, and ")).unwrap(),
                Span::new_styled(style(String::from("0")).with(Color::Red)).unwrap(),
                Span::new_unstyled(String::from(" errors")).unwrap(),
            ]).render(),
        ))
        .stdout(predicate::str::contains(
            "report has test cases with missing file or filepath",
        ))
        .stdout(predicate::str::contains(
            "CODEOWNERS found but test cases are missing filepaths. We will not be able to correlate flaky tests with owners.",
        ));

    println!("{assert}");
}

/// A BEP ending in a truncated event, which the run reports as a notice.
fn generate_mock_bazel_bep_with_parse_error(directory: &TempDir) -> PathBuf {
    let bep_path = generate_mock_bazel_bep(directory);
    let mut bep = fs::OpenOptions::new().append(true).open(&bep_path).unwrap();
    bep.write_all(b"\n{\"id\":{\"testResult\":").unwrap();
    bep_path
}

#[test]
fn validate_writes_summary_to_stdout_and_notices_to_stderr() {
    let temp_dir = tempdir().unwrap();
    let bep_path = generate_mock_bazel_bep_with_parse_error(&temp_dir);

    let assert = CommandBuilder::validate(temp_dir.path())
        .bazel_bep_path(bep_path.to_str().unwrap())
        .command()
        .assert()
        .success()
        .stdout(predicate::str::contains("Checking for codeowners file..."))
        .stderr(predicate::str::contains("Checking for codeowners file...").not())
        .stderr(predicate::str::contains("BEP file had a parse error"))
        .stdout(predicate::str::contains("BEP file had a parse error").not());

    println!("{assert}");
}

#[test]
fn validate_prints_only_the_json_summary_on_stdout() {
    let temp_dir = tempdir().unwrap();
    let bep_path = generate_mock_bazel_bep_with_parse_error(&temp_dir);
    generate_mock_codeowners(&temp_dir);

    let assert = CommandBuilder::validate(temp_dir.path())
        .bazel_bep_path(bep_path.to_str().unwrap())
        .command()
        .args(["--output-format", "json", "--verbose"])
        .assert()
        .success()
        .stderr(predicate::str::contains("Starting trunk-analytics-cli"))
        .stderr(predicate::str::contains("⚠️  BEP file had a parse error"));

    let summary: serde_json::Value = serde_json::from_slice(&assert.get_output().stdout).unwrap();
    assert_eq!(summary["schemaVersion"], 2);
    assert_eq!(summary["type"], "VALIDATE");
    assert_eq!(summary["counts"]["files"], 1);
    assert_eq!(summary["exitCode"], 0);
    assert_eq!(summary["notices"][0]["kind"], "BEP_PARSE_ERROR");
}

#[test]
fn validate_warns_when_the_codeowners_path_variable_names_no_file() {
    let temp_dir = tempdir().unwrap();
    generate_mock_valid_junit_xmls(&temp_dir);
    generate_mock_codeowners(&temp_dir);

    let assert = CommandBuilder::validate(temp_dir.path())
        .command()
        .env("TRUNK_CODEOWNERS_PATH", "missing")
        .args(["--output-format", "json"])
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "⚠️  No CODEOWNERS file found at `missing`, using `",
        ));

    let summary: serde_json::Value = serde_json::from_slice(&assert.get_output().stdout).unwrap();
    assert_eq!(summary["notices"][0]["kind"], "CODEOWNERS_WARNING");
}

#[test]
fn validate_warns_when_the_codeowners_file_cannot_be_parsed() {
    let temp_dir = tempdir().unwrap();
    generate_mock_valid_junit_xmls(&temp_dir);
    fs::write(temp_dir.path().join("CODEOWNERS"), "* @a\nfoo**bar @b").unwrap();

    CommandBuilder::validate(temp_dir.path())
        .command()
        .args(["--codeowners-type", "github"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Found codeowners path:"))
        .stderr(predicate::str::contains(
            "⚠️  Could not parse the CODEOWNERS file `",
        ))
        .stderr(predicate::str::contains("line 2: Pattern syntax error"));
}

/// analytics-cli 1.0.0 removed `--hide-banner`; clap rejects it rather than ignoring it.
#[test]
fn validate_rejects_hide_banner() {
    let temp_dir = tempdir().unwrap();
    for flag in ["--hide-banner", "--hide-banner=true"] {
        CommandBuilder::validate(temp_dir.path())
            .command()
            .arg(flag)
            .assert()
            .code(2)
            .stderr(predicate::str::contains(
                "unexpected argument '--hide-banner' found",
            ));
    }
}

#[test]
fn validate_prints_json_with_the_same_exit_code() {
    let temp_dir = tempdir().unwrap();
    generate_mock_invalid_junit_xmls(&temp_dir);

    let assert = CommandBuilder::validate(temp_dir.path())
        .command()
        .args(["--output-format", "json"])
        .assert()
        .code(1);

    let summary: serde_json::Value = serde_json::from_slice(&assert.get_output().stdout).unwrap();
    assert_eq!(summary["type"], "VALIDATE");
    assert_eq!(summary["counts"]["errors"], 1);
    assert_eq!(summary["exitCode"], 1);
}
