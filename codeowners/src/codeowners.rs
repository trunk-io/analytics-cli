use std::{
    fs::File,
    io::{Read, Seek},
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
    github::{GitHubOwner, GitHubOwners},
    gitlab::{GitLabOwner, GitLabOwners},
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
    /// Not at the requested path. `fallback` is the file at a default location, if there is one.
    RequestedMissing {
        requested_path: PathBuf,
        fallback: Option<CodeOwners>,
    },
    /// No path was requested, and no default location has a file
    NotFound,
}

impl CodeOwnersSearch {
    /// What to tell the user when the path they asked for was not used.
    pub fn warning(&self) -> Option<String> {
        let Self::RequestedMissing {
            requested_path,
            fallback,
        } = self
        else {
            return None;
        };
        let requested_path = requested_path.display();
        Some(match fallback {
            Some(CodeOwners { path, .. }) => format!(
                "No CODEOWNERS file found at `{requested_path}`, using `{}`",
                path.display()
            ),
            None => format!(
                "No CODEOWNERS file found at `{requested_path}` or in the default locations"
            ),
        })
    }

    pub fn into_codeowners(self) -> Option<CodeOwners> {
        match self {
            Self::Found(codeowners) => Some(codeowners),
            Self::RequestedMissing { fallback, .. } => fallback,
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

pub fn flatten_code_owners(codeowners: &CodeOwners, file: &String) -> Vec<String> {
    match codeowners.owners.as_ref() {
        Some(Owners::GitHubOwners(owners)) => {
            let owners = owners.of(file).unwrap_or_default();
            return owners
                .iter()
                .map(|github_owner| match github_owner {
                    GitHubOwner::Username(name)
                    | GitHubOwner::Team(name)
                    | GitHubOwner::Email(name) => name.clone(),
                })
                .collect();
        }
        Some(Owners::GitLabOwners(owners)) => {
            let owners = owners.of(file).unwrap_or_default();
            return owners
                .iter()
                .map(|gitlab_owner| match gitlab_owner {
                    GitLabOwner::Name(name) | GitLabOwner::Email(name) => name.clone(),
                })
                .collect();
        }
        None => {
            vec![]
        }
    }
}

impl CodeOwners {
    /// Looks for a CODEOWNERS file at `requested_path`, which names the file or the directory that
    /// holds it, then at the default locations.
    pub fn find_file<T: AsRef<Path>, U: AsRef<Path>>(
        repo_root: T,
        requested_path: &Option<U>,
        owners_source: Option<OwnersSource>,
    ) -> CodeOwnersSearch {
        let repo_root = repo_root.as_ref();
        // CI often sets an environment variable to nothing rather than leaving it unset
        let requested_path = requested_path
            .as_ref()
            .map(AsRef::as_ref)
            .filter(|path| !path.as_os_str().is_empty());

        if let Some(file) = requested_path.and_then(|path| locate_requested(repo_root, path)) {
            return CodeOwnersSearch::Found(Self::from_file(&file, owners_source));
        }
        let at_default_location = CODEOWNERS_LOCATIONS
            .iter()
            .find_map(|location| locate_in_directory(repo_root, location.as_ref()))
            .map(|file| Self::from_file(&file, owners_source));
        match (requested_path, at_default_location) {
            (Some(requested_path), fallback) => CodeOwnersSearch::RequestedMissing {
                requested_path: requested_path.to_path_buf(),
                fallback,
            },
            (None, Some(codeowners)) => CodeOwnersSearch::Found(codeowners),
            (None, None) => CodeOwnersSearch::NotFound,
        }
    }

    fn from_file(path: &Path, owners_source: Option<OwnersSource>) -> Self {
        let owners_result: anyhow::Result<Owners> = File::open(path)
            .map_err(anyhow::Error::from)
            .and_then(|mut file| {
                let parse_github =
                    |r: &mut File| GitHubOwners::from_reader(r.by_ref()).map(Owners::GitHubOwners);
                let parse_gitlab =
                    |r: &mut File| GitLabOwners::from_reader(r.by_ref()).map(Owners::GitLabOwners);
                match owners_source {
                    Some(OwnersSource::GitHub) => parse_github(&mut file),
                    Some(OwnersSource::GitLab) => parse_gitlab(&mut file),
                    _ => parse_gitlab(&mut file).or_else(|_| {
                        file.seek(std::io::SeekFrom::Start(0))?;
                        parse_github(&mut file)
                    }),
                }
            });

        if let Err(ref err) = owners_result {
            tracing::warn!(
                "Found CODEOWNERS file `{}`, but couldn't parse it: {}",
                path.to_string_lossy(),
                err
            );
        }

        Self {
            path: path.canonicalize().unwrap(),
            owners: owners_result.ok(),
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
    use std::fs;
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

        let parsed_gitlab =
            CodeOwners::find_file(&temp_dir, &Some(Path::new(".")), Some(OwnersSource::GitLab))
                .into_codeowners()
                .unwrap();
        let gitlab_owners = flatten_code_owners(&parsed_gitlab, &"README.md".to_string());
        assert_eq!(gitlab_owners, vec!["@gitlab-owner".to_string()]);

        let parsed_github =
            CodeOwners::find_file(&temp_dir, &Some(Path::new(".")), Some(OwnersSource::GitHub))
                .into_codeowners()
                .unwrap();
        let github_owners = flatten_code_owners(&parsed_github, &"README.md".to_string());
        assert!(github_owners.is_empty());

        let parsed_default = CodeOwners::find_file(&temp_dir, &Some(Path::new(".")), None)
            .into_codeowners()
            .unwrap();
        let default_owners = flatten_code_owners(&parsed_default, &"README.md".to_string());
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
        let file = |path: &str| CodeOwners::from_file(&temp_dir.join(path), None);
        let search = |requested: &Path| CodeOwners::find_file(&temp_dir, &Some(requested), None);

        assert_eq!(
            search(Path::new("custom")),
            CodeOwnersSearch::Found(file("custom/CODEOWNERS"))
        );
        assert_eq!(
            search(Path::new("custom/owners.txt")),
            CodeOwnersSearch::Found(file("custom/owners.txt"))
        );
        assert_eq!(
            search(&temp_dir.join("custom/owners.txt")),
            CodeOwnersSearch::Found(file("custom/owners.txt"))
        );
        assert_eq!(
            search(Path::new("")),
            CodeOwnersSearch::Found(file(".github/CODEOWNERS"))
        );
        assert_eq!(
            search(Path::new("missing")),
            CodeOwnersSearch::RequestedMissing {
                requested_path: "missing".into(),
                fallback: Some(file(".github/CODEOWNERS")),
            }
        );

        fs::remove_file(temp_dir.join(".github/CODEOWNERS")).unwrap();
        assert_eq!(
            search(Path::new("missing")),
            CodeOwnersSearch::RequestedMissing {
                requested_path: "missing".into(),
                fallback: None,
            }
        );
        assert_eq!(search(Path::new("")), CodeOwnersSearch::NotFound);

        fs::remove_dir_all(temp_dir).ok();
    }

    #[test]
    fn test_search_warns_only_when_the_requested_path_is_missing() {
        let codeowners = CodeOwners {
            path: "/repo/CODEOWNERS".into(),
            owners: None,
        };
        let missing = |fallback| CodeOwnersSearch::RequestedMissing {
            requested_path: "missing".into(),
            fallback,
        };

        assert_eq!(CodeOwnersSearch::Found(codeowners.clone()).warning(), None);
        assert_eq!(CodeOwnersSearch::NotFound.warning(), None);
        assert_eq!(
            missing(Some(codeowners)).warning().unwrap(),
            "No CODEOWNERS file found at `missing`, using `/repo/CODEOWNERS`"
        );
        assert_eq!(
            missing(None).warning().unwrap(),
            "No CODEOWNERS file found at `missing` or in the default locations"
        );
    }
}
