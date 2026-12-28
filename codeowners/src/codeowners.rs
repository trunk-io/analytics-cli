use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Result;
use constants::CODEOWNERS_LOCATIONS;
#[cfg(feature = "pyo3")]
use pyo3::prelude::*;
#[cfg(feature = "pyo3")]
use pyo3_stub_gen::derive::{gen_stub_pyclass, gen_stub_pymethods};
use serde::{Deserialize, Serialize};
use tokio::task;
#[cfg(feature = "wasm")]
use tsify_next::Tsify;
#[cfg(feature = "wasm")]
use wasm_bindgen::prelude::*;

#[cfg(feature = "pyo3")]
use crate::{github::BindingsGitHubOwners, gitlab::BindingsGitLabOwners};
use crate::{
    github::GitHubOwners,
    gitlab::GitLabOwners,
    traits::{FromReader, OwnersOfPath},
};

// TODO(TRUNK-13628): Implement serializing and deserializing for CodeOwners
#[derive(Default, Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "pyo3", gen_stub_pyclass, pyclass)]
#[cfg_attr(feature = "wasm", derive(Tsify))]
pub struct CodeOwners {
    pub path: PathBuf,
    #[serde(skip_serializing, skip_deserializing)]
    pub owners: Option<Owners>,
}

/// How the search for a CODEOWNERS file ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeOwnersSearch {
    /// At the requested path, or at a default location when no path was requested
    Found(CodeOwners),
    /// A file is there, but its rules can't be read, so `codeowners` has no owners
    Unparseable {
        codeowners: CodeOwners,
        error: String,
    },
    /// Nothing is at the requested path. `fallback` is how the search of the default locations
    /// ended.
    RequestedMissing {
        requested_path: PathBuf,
        fallback: Box<CodeOwnersSearch>,
    },
    /// No path was requested, and no default location has a file
    NotFound,
}

impl CodeOwnersSearch {
    /// What to tell the user when the path they asked for, or the file found, could not be used.
    pub fn warning(&self) -> Option<String> {
        match self {
            Self::Found(_) | Self::NotFound => None,
            Self::Unparseable {
                codeowners: CodeOwners { path, .. },
                error,
            } => Some(format!(
                "Could not parse the CODEOWNERS file `{}`, so tests will have no owners: {error}",
                path.display()
            )),
            Self::RequestedMissing {
                requested_path,
                fallback,
            } => {
                let missing = format!("No CODEOWNERS file found at `{}`", requested_path.display());
                Some(match fallback.as_ref() {
                    Self::Found(CodeOwners { path, .. }) => {
                        format!("{missing}, using `{}`", path.display())
                    }
                    Self::NotFound => format!("{missing} or in the default locations"),
                    unusable => [missing]
                        .into_iter()
                        .chain(unusable.warning())
                        .collect::<Vec<_>>()
                        .join(". "),
                })
            }
        }
    }

    pub fn into_codeowners(self) -> Option<CodeOwners> {
        match self {
            Self::Found(codeowners) | Self::Unparseable { codeowners, .. } => Some(codeowners),
            Self::RequestedMissing { fallback, .. } => fallback.into_codeowners(),
            Self::NotFound => None,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "pyo3", pyclass(eq, eq_int))]
#[cfg_attr(feature = "wasm", derive(Tsify))]
pub enum OwnersSource {
    Unknown,
    GitHub,
    GitLab,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "pyo3", gen_stub_pyclass, pyclass)]
pub struct CodeOwnersFile {
    pub bytes: Vec<u8>,
    pub owners_source: OwnersSource,
}

pub fn flatten_code_owners(codeowners: &CodeOwners, file: &str) -> Vec<String> {
    codeowners
        .owners
        .as_ref()
        .map(|owners| associate_codeowners(owners, file))
        .unwrap_or_default()
}

impl CodeOwners {
    /// Looks for a CODEOWNERS file at `requested_path`, which names the file or the directory that
    /// holds it, then at the default locations.
    ///
    /// Without an `owners_source`, `repo_host` decides which format to try first.
    pub fn find_file<T: AsRef<Path>>(
        repo_root: T,
        requested_path: Option<&Path>,
        owners_source: Option<OwnersSource>,
        repo_host: Option<&str>,
    ) -> CodeOwnersSearch {
        let repo_root = repo_root.as_ref();
        let format = Format::new(owners_source, repo_host);
        // CI often sets an environment variable to nothing rather than leaving it unset
        let requested_path = requested_path.filter(|path| !path.as_os_str().is_empty());
        let Some(requested_path) = requested_path else {
            return Self::find_default(repo_root, format);
        };
        match locate_requested(repo_root, requested_path) {
            Some(file) => Self::from_file(&file, format),
            None => CodeOwnersSearch::RequestedMissing {
                requested_path: requested_path.to_path_buf(),
                fallback: Box::new(Self::find_default(repo_root, format)),
            },
        }
    }

    fn find_default(repo_root: &Path, format: Format) -> CodeOwnersSearch {
        CODEOWNERS_LOCATIONS
            .iter()
            .find_map(|location| locate_in_directory(repo_root, location.as_ref()))
            .map_or(CodeOwnersSearch::NotFound, |file| {
                Self::from_file(&file, format)
            })
    }

    fn from_file(path: &Path, format: Format) -> CodeOwnersSearch {
        let codeowners = |owners| Self {
            path: path.canonicalize().unwrap_or_else(|_| path.to_path_buf()),
            owners,
        };
        match read_owners(path, format) {
            Ok(owners) => CodeOwnersSearch::Found(codeowners(Some(owners))),
            Err(error) => CodeOwnersSearch::Unparseable {
                codeowners: codeowners(None),
                error: error.to_string(),
            },
        }
    }

    // TODO(TRUNK-13783): take in origin path and parse CODEOWNERS based on location
    // which informs which parser to use (GitHub or GitLab)
    // used by etl
    pub fn parse(codeowners: Vec<u8>, owners_source: &OwnersSource) -> Self {
        let owners_result = match owners_source {
            OwnersSource::GitHub => {
                GitHubOwners::from_reader(codeowners.as_slice()).map(Owners::GitHubOwners)
            }
            OwnersSource::GitLab => {
                GitLabOwners::from_reader(codeowners.as_slice()).map(Owners::GitLabOwners)
            }
            OwnersSource::Unknown => GitLabOwners::from_reader(codeowners.as_slice())
                .map(Owners::GitLabOwners)
                .or_else(|_| {
                    GitHubOwners::from_reader(codeowners.as_slice()).map(Owners::GitHubOwners)
                }),
        };
        Self {
            path: PathBuf::new(),
            owners: owners_result.ok(),
        }
    }

    pub async fn parse_many_multithreaded(to_parse: Vec<CodeOwnersFile>) -> Result<Vec<Self>> {
        let tasks = to_parse
            .into_iter()
            .enumerate()
            .map(
                |(
                    i,
                    CodeOwnersFile {
                        bytes,
                        owners_source,
                    },
                )| {
                    task::spawn(async move { (i, Self::parse(bytes, &owners_source)) })
                },
            )
            .collect::<Vec<_>>();

        let mut results = vec![None; tasks.len()];
        for task in tasks {
            let (i, result) = task.await?;
            results[i] = Some(result);
        }

        Ok(results.into_iter().flatten().collect())
    }

    pub async fn parse_many_multithreaded_with_source(
        to_parse: Vec<CodeOwnersFile>,
    ) -> Result<Vec<(Self, Vec<u8>)>> {
        let tasks = to_parse
            .into_iter()
            .enumerate()
            .map(
                |(
                    i,
                    CodeOwnersFile {
                        bytes,
                        owners_source,
                    },
                )| {
                    task::spawn(
                        async move { (i, Self::parse(bytes.clone(), &owners_source), bytes) },
                    )
                },
            )
            .collect::<Vec<_>>();

        let mut results = vec![None; tasks.len()];
        for task in tasks {
            let (i, result, bytes) = task.await?;
            results[i] = Some((result, bytes));
        }

        Ok(results.into_iter().flatten().collect())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owners {
    GitHubOwners(GitHubOwners),
    GitLabOwners(GitLabOwners),
}

// TODO(TRUNK-13784): Make this smarter and return only an object with a .of method
// instead of forcing the ETL to try GitHub or GitLab
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "pyo3", gen_stub_pyclass, pyclass)]
pub struct BindingsOwners(pub Owners);

#[cfg(feature = "pyo3")]
#[gen_stub_pymethods]
#[pymethods]
impl BindingsOwners {
    pub fn get_github_owners(&self) -> Option<BindingsGitHubOwners> {
        match &self.0 {
            Owners::GitHubOwners(owners) => Some(BindingsGitHubOwners(owners.clone())),
            _ => None,
        }
    }
    pub fn get_gitlab_owners(&self) -> Option<BindingsGitLabOwners> {
        match &self.0 {
            Owners::GitLabOwners(owners) => Some(BindingsGitLabOwners(owners.clone())),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "pyo3", gen_stub_pyclass, pyclass)]
pub struct BindingsOwnersAndSource {
    pub owners: BindingsOwners,
    pub source: Vec<u8>,
}

#[cfg(feature = "pyo3")]
#[gen_stub_pymethods]
#[pymethods]
impl BindingsOwnersAndSource {
    pub fn get_owners(&self) -> BindingsOwners {
        self.owners.clone()
    }

    pub fn get_source(&self) -> Vec<u8> {
        self.source.clone()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "pyo3", gen_stub_pyclass, pyclass)]
pub struct BindingsOwnersAndId {
    pub owners: BindingsOwners,
    pub id: String,
}

#[cfg(feature = "pyo3")]
#[gen_stub_pymethods]
#[pymethods]
impl BindingsOwnersAndId {
    pub fn get_owners(&self) -> BindingsOwners {
        self.owners.clone()
    }

    pub fn get_id(&self) -> String {
        self.id.clone()
    }
}

pub fn associate_codeowners<T: AsRef<Path>>(owners: &Owners, file: T) -> Vec<String> {
    match owners {
        Owners::GitHubOwners(gho) => gho
            .of(file)
            .unwrap_or_default()
            .iter()
            .map(ToString::to_string)
            .collect(),
        Owners::GitLabOwners(glo) => glo
            .of(file)
            .unwrap_or_default()
            .iter()
            .map(ToString::to_string)
            .collect(),
    }
}

pub async fn associate_codeowners_multithreaded<T: AsRef<Path> + Send + Sync + 'static>(
    to_associate: Vec<(Arc<Owners>, T)>,
) -> Result<Vec<Vec<String>>> {
    let tasks = to_associate
        .into_iter()
        .enumerate()
        .map(|(i, (owners, file))| {
            task::spawn(async move { (i, associate_codeowners(owners.as_ref(), file)) })
        })
        .collect::<Vec<_>>();

    let mut results = vec![None; tasks.len()];
    for task in tasks {
        let (i, result) = task.await?;
        results[i] = Some(result);
    }

    Ok(results.into_iter().flatten().collect())
}

const CODEOWNERS: &str = "CODEOWNERS";

/// Which format to read a CODEOWNERS file as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    GitHub,
    GitLab,
    /// The user named no format, so the other one is tried when this one can't read the file
    GitHubFirst,
    GitLabFirst,
}

impl Format {
    fn new(requested: Option<OwnersSource>, repo_host: Option<&str>) -> Self {
        match requested {
            Some(OwnersSource::GitHub) => Self::GitHub,
            Some(OwnersSource::GitLab) => Self::GitLab,
            Some(OwnersSource::Unknown) | None => {
                if repo_host.is_some_and(is_github) {
                    Self::GitHubFirst
                } else {
                    Self::GitLabFirst
                }
            }
        }
    }
}

/// GitHub Enterprise is on a company's own domain or on `ghe.com`.
fn is_github(host: &str) -> bool {
    host.to_ascii_lowercase()
        .split(['.', '-'])
        .any(|label| matches!(label, "github" | "ghe"))
}

fn read_owners(path: &Path, format: Format) -> Result<Owners> {
    let bytes = fs::read(path)?;
    let github = || GitHubOwners::from_reader(bytes.as_slice()).map(Owners::GitHubOwners);
    let gitlab = || GitLabOwners::from_reader(bytes.as_slice()).map(Owners::GitLabOwners);
    match format {
        Format::GitHub => github(),
        Format::GitLab => gitlab(),
        Format::GitHubFirst => github().or_else(|error| gitlab().map_err(|_| error)),
        Format::GitLabFirst => gitlab().or_else(|_| github()),
    }
}

/// `requested_path` names the file itself or the directory that holds it.
fn locate_requested(repo_root: &Path, requested_path: &Path) -> Option<PathBuf> {
    let file = repo_root.join(requested_path);
    if file.is_file() {
        Some(file)
    } else {
        locate_in_directory(repo_root, requested_path)
    }
}

fn locate_in_directory(repo_root: &Path, directory: &Path) -> Option<PathBuf> {
    let file = repo_root.join(directory).join(CODEOWNERS);
    file.is_file().then_some(file)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn make_codeowners_bytes(i: usize, owners_source: Option<OwnersSource>) -> CodeOwnersFile {
        CodeOwnersFile {
            bytes: format!("{i}.txt @user{i}").into_bytes(),
            owners_source: owners_source.unwrap_or(OwnersSource::Unknown),
        }
    }

    #[tokio::test]
    pub async fn test_multithreaded_parsing_and_association_default() {
        let num_codeowners_files = 100;
        let num_files_to_associate_owners = 1000;

        let codeowners_files: Vec<CodeOwnersFile> = (0..num_codeowners_files)
            .map(|i| make_codeowners_bytes(i, None))
            .collect();

        let codeowners_matchers = CodeOwners::parse_many_multithreaded(codeowners_files)
            .await
            .unwrap();

        let to_associate: Vec<(Arc<Owners>, String)> = (0..num_files_to_associate_owners)
            .map(|i| {
                let mut file = "unassociated".to_string();
                if i % 2 == 0 {
                    let file_prefix = i % num_codeowners_files;
                    file = format!("{file_prefix}.txt");
                }
                (
                    Arc::new(
                        codeowners_matchers[i % num_codeowners_files]
                            .owners
                            .clone()
                            .unwrap(),
                    ),
                    file,
                )
            })
            .collect();

        let owners = crate::associate_codeowners_multithreaded(to_associate)
            .await
            .unwrap();

        assert_eq!(owners.len(), num_files_to_associate_owners);
        for (i, owners) in owners.iter().enumerate() {
            if i % 2 == 0 {
                assert_eq!(owners.len(), 1);
                let user_id = i % num_codeowners_files;
                assert_eq!(owners[0], format!("@user{user_id}"));
            } else {
                assert_eq!(owners.len(), 0);
            }
        }
    }

    #[tokio::test]
    pub async fn test_multithreaded_parsing_and_association_specified() {
        let num_codeowners_files = 100;
        let num_files_to_associate_owners = 1000;

        let codeowners_files = (0..num_codeowners_files)
            .map(|i| {
                // use syntax specific to each codeowners file type
                if i % 2 == 0 {
                    CodeOwnersFile {
                        bytes: format!("{i}.txt** @user{i}").into_bytes(),
                        owners_source: OwnersSource::GitHub,
                    }
                } else {
                    CodeOwnersFile {
                        bytes: format!("^[User{i}] @user{i}\n{i}.txt").into_bytes(),
                        owners_source: OwnersSource::GitLab,
                    }
                }
            })
            .collect();

        let codeowners_matchers = CodeOwners::parse_many_multithreaded(codeowners_files)
            .await
            .unwrap();

        let to_associate: Vec<(Arc<Owners>, String)> = (0..num_files_to_associate_owners)
            .map(|i| {
                let file_prefix = i % num_codeowners_files;
                let file = format!("{file_prefix}.txt");
                (
                    Arc::new(
                        codeowners_matchers[i % num_codeowners_files]
                            .owners
                            .clone()
                            .unwrap(),
                    ),
                    file,
                )
            })
            .collect();

        let owners = crate::associate_codeowners_multithreaded(to_associate)
            .await
            .unwrap();

        assert_eq!(owners.len(), num_files_to_associate_owners);
        for (i, owners) in owners.iter().enumerate() {
            assert_eq!(owners.len(), 1);
            let user_id = i % num_codeowners_files;
            assert_eq!(owners[0], format!("@user{user_id}"));
        }
    }

    #[test]
    fn test_find_file_with_explicit_owners_source() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!("codeowners-source-test-{unique}"));
        fs::create_dir_all(&temp_dir).unwrap();
        let codeowners_file = temp_dir.join("CODEOWNERS");
        fs::write(
            &codeowners_file,
            "[DefaultOwners] @gitlab-owner\nREADME.md\n",
        )
        .unwrap();

        let parsed_gitlab = CodeOwners::find_file(
            &temp_dir,
            Some(Path::new(".")),
            Some(OwnersSource::GitLab),
            None,
        )
        .into_codeowners()
        .unwrap();
        let gitlab_owners = flatten_code_owners(&parsed_gitlab, "README.md");
        assert_eq!(gitlab_owners, vec!["@gitlab-owner".to_string()]);

        let parsed_github = CodeOwners::find_file(
            &temp_dir,
            Some(Path::new(".")),
            Some(OwnersSource::GitHub),
            None,
        )
        .into_codeowners()
        .unwrap();
        let github_owners = flatten_code_owners(&parsed_github, "README.md");
        assert!(github_owners.is_empty());

        let parsed_default = CodeOwners::find_file(&temp_dir, Some(Path::new(".")), None, None)
            .into_codeowners()
            .unwrap();
        let default_owners = flatten_code_owners(&parsed_default, "README.md");
        assert_eq!(default_owners, vec!["@gitlab-owner".to_string()]);

        fs::remove_dir_all(temp_dir).ok();
    }

    #[test]
    fn test_find_file_with_requested_path() {
        let temp_dir =
            std::env::temp_dir().join(format!("codeowners-path-test-{}", std::process::id()));
        fs::create_dir_all(temp_dir.join(".github")).unwrap();
        fs::create_dir_all(temp_dir.join("custom")).unwrap();
        fs::write(temp_dir.join(".github/CODEOWNERS"), "* @default").unwrap();
        fs::write(temp_dir.join("custom/CODEOWNERS"), "* @directory").unwrap();
        fs::write(temp_dir.join("custom/owners.txt"), "* @file").unwrap();
        let found = |path: &str, owners: &str| {
            CodeOwnersSearch::Found(CodeOwners {
                path: temp_dir.join(path).canonicalize().unwrap(),
                ..CodeOwners::parse(owners.into(), &OwnersSource::GitLab)
            })
        };
        let search =
            |requested: &Path| CodeOwners::find_file(&temp_dir, Some(requested), None, None);
        let missing = |fallback| CodeOwnersSearch::RequestedMissing {
            requested_path: "missing".into(),
            fallback: Box::new(fallback),
        };

        assert_eq!(
            search(Path::new("custom")),
            found("custom/CODEOWNERS", "* @directory")
        );
        assert_eq!(
            search(Path::new("custom/owners.txt")),
            found("custom/owners.txt", "* @file")
        );
        assert_eq!(
            search(&temp_dir.join("custom/owners.txt")),
            found("custom/owners.txt", "* @file")
        );
        assert_eq!(
            search(Path::new("")),
            found(".github/CODEOWNERS", "* @default")
        );
        assert_eq!(
            search(Path::new("missing")),
            missing(found(".github/CODEOWNERS", "* @default"))
        );

        fs::remove_file(temp_dir.join(".github/CODEOWNERS")).unwrap();
        assert_eq!(
            search(Path::new("missing")),
            missing(CodeOwnersSearch::NotFound)
        );
        assert_eq!(search(Path::new("")), CodeOwnersSearch::NotFound);

        fs::remove_dir_all(temp_dir).ok();
    }

    #[test]
    fn test_find_file_reads_the_format_of_the_repo_host() {
        let temp_dir =
            std::env::temp_dir().join(format!("codeowners-host-test-{}", std::process::id()));
        fs::create_dir_all(&temp_dir).unwrap();
        let owners = |rules: &str, source, host| {
            fs::write(temp_dir.join("CODEOWNERS"), rules).unwrap();
            let codeowners = CodeOwners::find_file(&temp_dir, None, source, host)
                .into_codeowners()
                .unwrap();
            flatten_code_owners(&codeowners, "app/a/b.rb")
        };

        // Only GitHub's `**` matches below the first level here
        let rules = "/app/** @org/app";
        for host in [
            "github.com",
            "GitHub.com",
            "github.example.com",
            "example.ghe.com",
        ] {
            assert_eq!(owners(rules, None, Some(host)), ["@org/app"], "{host}");
        }
        for host in ["gitlab.com", "git.example.com", "notgithub.com"] {
            assert!(owners(rules, None, Some(host)).is_empty(), "{host}");
        }
        assert!(owners(rules, None, None).is_empty());

        // A requested type wins over the host
        let gitlab = Some(OwnersSource::GitLab);
        assert!(owners(rules, gitlab, Some("github.com")).is_empty());

        // The GitHub parser refuses this file, and the GitLab one reads it
        let rules = "/app/ @org/app\n/a**b @org/b";
        assert_eq!(owners(rules, None, Some("github.com")), ["@org/app"]);

        fs::remove_dir_all(temp_dir).ok();
    }

    #[test]
    fn test_find_file_reports_an_unparseable_file() {
        let temp_dir =
            std::env::temp_dir().join(format!("codeowners-parse-test-{}", std::process::id()));
        fs::create_dir_all(&temp_dir).unwrap();
        fs::write(temp_dir.join("CODEOWNERS"), "* @a\nfoo**bar @b").unwrap();
        fs::write(temp_dir.join("sections"), "* @a\n\n[] @b").unwrap();
        let unparseable = |path: &str, error: &str| CodeOwnersSearch::Unparseable {
            codeowners: CodeOwners {
                path: temp_dir.join(path).canonicalize().unwrap(),
                owners: None,
            },
            error: error.into(),
        };

        assert_eq!(
            CodeOwners::find_file(&temp_dir, None, Some(OwnersSource::GitHub), None),
            unparseable(
                "CODEOWNERS",
                "line 2: Pattern syntax error near position 5: recursive wildcards must form a \
                 single path component"
            )
        );
        assert_eq!(
            CodeOwners::find_file(
                &temp_dir,
                Some(Path::new("sections")),
                Some(OwnersSource::GitLab),
                None
            ),
            unparseable("sections", "line 3: missing section name")
        );

        fs::remove_dir_all(temp_dir).ok();
    }

    #[test]
    fn test_search_warns_when_it_cannot_use_what_was_asked_for() {
        let codeowners = CodeOwners {
            path: "/repo/CODEOWNERS".into(),
            owners: None,
        };
        let found = CodeOwnersSearch::Found(codeowners.clone());
        let unparseable = CodeOwnersSearch::Unparseable {
            codeowners,
            error: "line 2: bad".into(),
        };
        let missing = |fallback| CodeOwnersSearch::RequestedMissing {
            requested_path: "missing".into(),
            fallback: Box::new(fallback),
        };

        assert_eq!(found.warning(), None);
        assert_eq!(CodeOwnersSearch::NotFound.warning(), None);
        assert_eq!(
            unparseable.warning().unwrap(),
            "Could not parse the CODEOWNERS file `/repo/CODEOWNERS`, so tests will have no owners: \
             line 2: bad"
        );
        assert_eq!(
            missing(found).warning().unwrap(),
            "No CODEOWNERS file found at `missing`, using `/repo/CODEOWNERS`"
        );
        assert_eq!(
            missing(unparseable).warning().unwrap(),
            "No CODEOWNERS file found at `missing`. Could not parse the CODEOWNERS file \
             `/repo/CODEOWNERS`, so tests will have no owners: line 2: bad"
        );
        assert_eq!(
            missing(CodeOwnersSearch::NotFound).warning().unwrap(),
            "No CODEOWNERS file found at `missing` or in the default locations"
        );
    }
}
