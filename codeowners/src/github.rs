use std::{
    fmt,
    fs::File,
    io::{BufRead, BufReader, Read},
    path::Path,
    str::FromStr,
};

use glob::{MatchOptions, Pattern};
use lazy_static::lazy_static;
use once_cell::sync::Lazy;
#[cfg(feature = "pyo3")]
use pyo3::prelude::*;
#[cfg(feature = "pyo3")]
use pyo3_stub_gen::derive::{gen_stub_pyclass, gen_stub_pymethods};
use regex::Regex;

use crate::{
    FromPath, FromReader, OwnersOfPath,
    escapes::translate_escapes,
    pattern_index::{Case, PatternIndex},
};

/// Various types of owners
///
/// GitHubOwner supports parsing from strings as well as displaying as strings
///
/// # Examples
///
/// ```rust
/// let raw = "@org/team";
/// assert_eq!(
///   raw.parse::<codeowners::GitHubOwner>().unwrap().to_string(),
///   raw
/// );
/// ```
#[derive(Debug, PartialEq, Clone, Eq)]
pub enum GitHubOwner {
    /// Owner in the form @username
    Username(String),
    /// Owner in the form @org/Team
    Team(String),
    /// Owner in the form user@domain.com
    Email(String),
}

impl fmt::Display for GitHubOwner {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let inner = match *self {
            GitHubOwner::Username(ref u) => u,
            GitHubOwner::Team(ref t) => t,
            GitHubOwner::Email(ref e) => e,
        };
        f.write_str(inner.as_str())
    }
}

impl FromStr for GitHubOwner {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        lazy_static! {
            static ref TEAM: Regex = Regex::new(r"^@\S+/\S+").unwrap();
            static ref USERNAME: Regex = Regex::new(r"^@\S+").unwrap();
            static ref EMAIL: Regex = Regex::new(r"^\S+@\S+").unwrap();
        }
        if TEAM.is_match(s) {
            Ok(GitHubOwner::Team(s.into()))
        } else if USERNAME.is_match(s) {
            Ok(GitHubOwner::Username(s.into()))
        } else if EMAIL.is_match(s) {
            Ok(GitHubOwner::Email(s.into()))
        } else {
            Err(String::from("not an owner"))
        }
    }
}

/// Mappings of GitHub owners to path patterns
#[derive(Debug, PartialEq, Clone, Eq)]
pub struct GitHubOwners {
    paths: Vec<(PatternWithFallback, Vec<GitHubOwner>)>,
    index: PatternIndex,
}

impl GitHubOwners {
    fn new(paths: Vec<(PatternWithFallback, Vec<GitHubOwner>)>) -> Self {
        // a fallback matches only paths inside a directory that its base matches
        let index = PatternIndex::new(
            paths.iter().map(|(pattern, _)| pattern.base.as_str()),
            Case::AsciiInsensitive,
        );
        Self { paths, index }
    }
}

impl OwnersOfPath for GitHubOwners {
    type Owner = GitHubOwner;

    fn of<P>(&self, path: P) -> Option<Vec<GitHubOwner>>
    where
        P: AsRef<Path>,
    {
        let path = path.as_ref();
        let path_str = path.to_string_lossy();
        let relative_path = without_leading_dot(path).map(Path::to_string_lossy);

        self.index
            .candidates(
                std::iter::once(&path_str)
                    .chain(&relative_path)
                    .map(AsRef::as_ref),
            )
            .into_iter()
            .map(|position| &self.paths[position])
            .find(|(pattern, _)| owns_path(pattern, path, &path_str))
            .map(|(_, owners)| owners.clone())
    }
}

const MATCH_OPTIONS: MatchOptions = MatchOptions {
    case_sensitive: false,
    require_literal_separator: true,
    require_literal_leading_dot: false,
};

fn owns_path(pattern: &PatternWithFallback, path: &Path, path_str: &str) -> bool {
    if pattern.matches_path(path)
        || without_leading_dot(path).is_some_and(|path| pattern.matches_path(path))
    {
        return true;
    }
    // case of implied owned children
    // foo/bar @owner should indicate that foo/bar/baz.rs is
    // owned by @owner, and that the directory foo/bar/ is too
    !pattern.is_direct_children()
        && owning_directories(path, path_str).any(|directory| pattern.matches_path(directory))
}

// NOTE: if the path is relative, we need to strip the leading dot
// to match the pattern. We are doing this as a workaround for
// cases where the provided path is relative, like `./foo/bar/baz.rs`
fn without_leading_dot(path: &Path) -> Option<&Path> {
    path.strip_prefix("./").ok()
}

/// The directories that hold `path`, starting with `path` itself when it names a directory.
fn owning_directories<'a>(path: &'a Path, path_str: &'a str) -> impl Iterator<Item = &'a Path> {
    let innermost = match path_str.strip_suffix('/') {
        Some(directory) => Some(Path::new(directory)),
        None => path.parent(),
    };
    std::iter::successors(innermost, |directory| directory.parent())
}

impl FromPath for GitHubOwners {
    fn from_path<P>(path: P) -> anyhow::Result<GitHubOwners>
    where
        P: AsRef<Path>,
    {
        Self::from_reader(File::open(path)?)
    }
}

impl FromReader for GitHubOwners {
    /// Parse a CODEOWNERS file from some readable source
    /// This format is defined in
    /// [Github's documentation](https://help.github.com/articles/about-codeowners/)
    /// The syntax is uses gitgnore
    /// [patterns](https://www.kernel.org/pub/software/scm/git/docs/gitignore.html#_pattern_format)
    /// followed by an identifier for an owner. More information can be found
    /// [here](https://help.github.com/articles/about-codeowners/#codeowners-syntax)
    fn from_reader<R>(read: R) -> anyhow::Result<GitHubOwners>
    where
        R: Read,
    {
        let mut paths = BufReader::new(read)
            .lines()
            /* trunk-ignore(clippy/lines_filter_map_ok) */
            .enumerate()
            .filter_map(|(index, line)| Some((index + 1, line.ok()?)))
            // GitHub documents that `\#` does not escape a pattern that starts with `#`
            .filter(|(_, line)| !line.starts_with('#') && !line.starts_with(r"\#"))
            .try_fold(
                Vec::new(),
                |mut paths, (line_number, line)| -> anyhow::Result<_> {
                    let (path, owners) = split_rule(&line);
                    if !path.is_empty() {
                        let owners =
                            owners
                                .split_whitespace()
                                .fold(Vec::new(), |mut result, owner| {
                                    if let Ok(owner) = owner.parse() {
                                        result.push(owner)
                                    }
                                    result
                                });
                        let pattern = pattern(path)
                            .map_err(|error| anyhow::anyhow!("line {line_number}: {error}"))?;
                        paths.push((pattern, owners))
                    }
                    Ok(paths)
                },
            )?;
        // last match takes precedence
        paths.reverse();
        Ok(GitHubOwners::new(paths))
    }
}

#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(feature = "pyo3", gen_stub_pyclass, pyclass)]
pub struct BindingsGitHubOwners(pub GitHubOwners);

#[cfg(feature = "pyo3")]
#[gen_stub_pymethods]
#[pymethods]
impl BindingsGitHubOwners {
    fn of(&self, path: String) -> Option<Vec<String>> {
        let owners = self.0.of(Path::new(&path));
        owners.map(|owners| owners.iter().map(ToString::to_string).collect())
    }
}

#[derive(Debug, PartialEq, Clone, Eq)]
pub struct PatternWithFallback {
    base: Pattern,
    fallback: Option<Pattern>,
}

impl PatternWithFallback {
    pub fn new(base: &str) -> anyhow::Result<Self> {
        let result = if base.ends_with("**") && !base.ends_with("/**") && base.len() > 2 {
            let un_wildcarded = base.strip_suffix("**").unwrap_or(base);
            let base_pattern =
                Pattern::new(format!("{}*", un_wildcarded).as_str()).map_err(anyhow::Error::msg)?;
            let fallback_pattern = Pattern::new(format!("{}*/**", un_wildcarded).as_str())
                .map_err(anyhow::Error::msg)?;

            Self {
                base: base_pattern,
                fallback: Some(fallback_pattern),
            }
        } else {
            // Matches anything that ends with neither a slash nor a period nor an asterisk,
            // see test pattern_with_fallback for cases
            static FALLBACK_NEEDED_REGEX: Lazy<Regex> =
                Lazy::new(|| Regex::new(r"^\/?(.*\/)*((\.?)[^\/\.\*]+)$").unwrap());

            let base_pattern = Pattern::new(base).map_err(anyhow::Error::msg)?;
            let mut fallback_pattern = None;
            if FALLBACK_NEEDED_REGEX.is_match(base) {
                let mut subdir_match = base.to_string();
                subdir_match.push_str("/**");
                fallback_pattern = Pattern::new(&subdir_match).ok();
            }

            Self {
                base: base_pattern,
                fallback: fallback_pattern,
            }
        };

        Ok(result)
    }

    fn matches_path(&self, path: &Path) -> bool {
        self.base.matches_path_with(path, MATCH_OPTIONS)
            || self
                .fallback
                .as_ref()
                .is_some_and(|fallback| fallback.matches_path_with(path, MATCH_OPTIONS))
    }

    /// `docs/*` and `/*` own the files in one directory, but not in the directories below it.
    pub fn is_direct_children(&self) -> bool {
        let base = self.base.as_str();
        self.fallback.is_none() && (base == "*" || base.ends_with("/*"))
    }
}

/// Splits a rule into its path and its owners. A backslash keeps the space after it in the path.
fn split_rule(line: &str) -> (&str, &str) {
    let line = line.trim_start();
    let mut escaped = false;
    let path_end = line.find(|c: char| {
        let ends_path = c.is_whitespace() && !escaped;
        escaped = c == '\\' && !escaped;
        ends_path
    });
    line.split_at(path_end.unwrap_or(line.len()))
}

fn pattern(path: &str) -> anyhow::Result<PatternWithFallback> {
    let path = translate_escapes(path);
    // a pattern matches at any depth, unless it starts with an anchor or
    // names its leading directories with a wildcard
    let prefixed = if path.starts_with('/') || (path.starts_with('*') && path.contains('/')) {
        path.into_owned()
    } else {
        format!("**/{}", path)
    };
    // if pattern starts with anchor it should only match paths
    // relative to root
    let mut normalized = prefixed.trim_start_matches('/').to_string();
    // if pattern ends with /, it should match children of that directory
    if normalized.ends_with('/') {
        normalized.push_str("**");
    }
    PatternWithFallback::new(&normalized).map_err(anyhow::Error::msg)
}

#[cfg(test)]
mod tests {
    use rand::{Rng, SeedableRng, rngs::StdRng, seq::SliceRandom};

    use super::*;
    const EXAMPLE: &[u8] = include_bytes!("../test_fixtures/github/codeowners_example");

    #[test]
    fn pattern_with_fallback() {
        assert_eq!(
            PatternWithFallback::new("*").unwrap(),
            PatternWithFallback {
                base: Pattern::new("*").unwrap(),
                fallback: None,
            },
        );

        assert_eq!(
            PatternWithFallback::new("*.js").unwrap(),
            PatternWithFallback {
                base: Pattern::new("*.js").unwrap(),
                fallback: None,
            },
        );

        assert_eq!(
            PatternWithFallback::new("abc/**").unwrap(),
            PatternWithFallback {
                base: Pattern::new("abc/**").unwrap(),
                fallback: None,
            },
        );

        assert_eq!(
            PatternWithFallback::new(".xyz").unwrap(),
            PatternWithFallback {
                base: Pattern::new(".xyz").unwrap(),
                fallback: Some(Pattern::new(".xyz/**").unwrap()),
            },
        );
        assert_eq!(
            PatternWithFallback::new(".xyz/").unwrap(),
            PatternWithFallback {
                base: Pattern::new(".xyz/").unwrap(),
                fallback: None,
            },
        );
        assert_eq!(
            PatternWithFallback::new(".xyz.js").unwrap(),
            PatternWithFallback {
                base: Pattern::new(".xyz.js").unwrap(),
                fallback: None,
            },
        );

        assert_eq!(
            PatternWithFallback::new("/.abc/xyz").unwrap(),
            PatternWithFallback {
                base: Pattern::new("/.abc/xyz").unwrap(),
                fallback: Some(Pattern::new("/.abc/xyz/**").unwrap()),
            },
        );
        assert_eq!(
            PatternWithFallback::new("/.abc/xyz/").unwrap(),
            PatternWithFallback {
                base: Pattern::new("/.abc/xyz/").unwrap(),
                fallback: None,
            },
        );
        assert_eq!(
            PatternWithFallback::new("/.abc/xyz.js").unwrap(),
            PatternWithFallback {
                base: Pattern::new("/.abc/xyz.js").unwrap(),
                fallback: None,
            },
        );

        assert_eq!(
            PatternWithFallback::new(".xyz").unwrap(),
            PatternWithFallback {
                base: Pattern::new(".xyz").unwrap(),
                fallback: Some(Pattern::new(".xyz/**").unwrap()),
            },
        );
        assert_eq!(
            PatternWithFallback::new(".xyz/").unwrap(),
            PatternWithFallback {
                base: Pattern::new(".xyz/").unwrap(),
                fallback: None,
            },
        );
        assert_eq!(
            PatternWithFallback::new(".xyz.js").unwrap(),
            PatternWithFallback {
                base: Pattern::new(".xyz.js").unwrap(),
                fallback: None,
            },
        );

        assert_eq!(
            PatternWithFallback::new("/abc/.xyz").unwrap(),
            PatternWithFallback {
                base: Pattern::new("/abc/.xyz").unwrap(),
                fallback: Some(Pattern::new("/abc/.xyz/**").unwrap()),
            },
        );
        assert_eq!(
            PatternWithFallback::new("/abc/.xyz/").unwrap(),
            PatternWithFallback {
                base: Pattern::new("/abc/.xyz/").unwrap(),
                fallback: None,
            },
        );
        assert_eq!(
            PatternWithFallback::new("/abc/.xyz.js").unwrap(),
            PatternWithFallback {
                base: Pattern::new("/abc/.xyz.js").unwrap(),
                fallback: None,
            },
        );

        assert_eq!(
            PatternWithFallback::new("abc/**/xyz").unwrap(),
            PatternWithFallback {
                base: Pattern::new("abc/**/xyz").unwrap(),
                fallback: Some(Pattern::new("abc/**/xyz/**").unwrap()),
            },
        );
        assert_eq!(
            PatternWithFallback::new("abc/**/xyz/").unwrap(),
            PatternWithFallback {
                base: Pattern::new("abc/**/xyz/").unwrap(),
                fallback: None,
            },
        );
        assert_eq!(
            PatternWithFallback::new("abc/**/xyz.js").unwrap(),
            PatternWithFallback {
                base: Pattern::new("abc/**/xyz.js").unwrap(),
                fallback: None,
            },
        );

        assert_eq!(
            PatternWithFallback::new("/abc/xyz").unwrap(),
            PatternWithFallback {
                base: Pattern::new("/abc/xyz").unwrap(),
                fallback: Some(Pattern::new("/abc/xyz/**").unwrap()),
            },
        );
        assert_eq!(
            PatternWithFallback::new("/abc/xyz/").unwrap(),
            PatternWithFallback {
                base: Pattern::new("/abc/xyz/").unwrap(),
                fallback: None,
            },
        );
        assert_eq!(
            PatternWithFallback::new("/abc/xyz.js").unwrap(),
            PatternWithFallback {
                base: Pattern::new("/abc/xyz.js").unwrap(),
                fallback: None,
            },
        );

        assert_eq!(
            PatternWithFallback::new("xyz").unwrap(),
            PatternWithFallback {
                base: Pattern::new("xyz").unwrap(),
                fallback: Some(Pattern::new("xyz/**").unwrap()),
            },
        );
        assert_eq!(
            PatternWithFallback::new("xyz/").unwrap(),
            PatternWithFallback {
                base: Pattern::new("xyz/").unwrap(),
                fallback: None,
            },
        );
        assert_eq!(
            PatternWithFallback::new("xyz.js").unwrap(),
            PatternWithFallback {
                base: Pattern::new("xyz.js").unwrap(),
                fallback: None,
            },
        );

        assert_eq!(
            PatternWithFallback::new("abc/xyz").unwrap(),
            PatternWithFallback {
                base: Pattern::new("abc/xyz").unwrap(),
                fallback: Some(Pattern::new("abc/xyz/**").unwrap()),
            },
        );
        assert_eq!(
            PatternWithFallback::new("abc/xyz/").unwrap(),
            PatternWithFallback {
                base: Pattern::new("abc/xyz/").unwrap(),
                fallback: None,
            },
        );
        assert_eq!(
            PatternWithFallback::new("abc/xyz.js").unwrap(),
            PatternWithFallback {
                base: Pattern::new("abc/xyz.js").unwrap(),
                fallback: None,
            },
        );

        assert_eq!(
            PatternWithFallback::new("/a bc/xyz").unwrap(),
            PatternWithFallback {
                base: Pattern::new("/a bc/xyz").unwrap(),
                fallback: Some(Pattern::new("/a bc/xyz/**").unwrap()),
            },
        );
        assert_eq!(
            PatternWithFallback::new("/a bc/xyz/").unwrap(),
            PatternWithFallback {
                base: Pattern::new("/a bc/xyz/").unwrap(),
                fallback: None,
            },
        );
        assert_eq!(
            PatternWithFallback::new("/a bc/xyz.js").unwrap(),
            PatternWithFallback {
                base: Pattern::new("/a bc/xyz.js").unwrap(),
                fallback: None,
            },
        );

        assert_eq!(
            PatternWithFallback::new("/abc/x yz").unwrap(),
            PatternWithFallback {
                base: Pattern::new("/abc/x yz").unwrap(),
                fallback: Some(Pattern::new("/abc/x yz/**").unwrap()),
            },
        );
        assert_eq!(
            PatternWithFallback::new("/abc/x yz/").unwrap(),
            PatternWithFallback {
                base: Pattern::new("/abc/x yz/").unwrap(),
                fallback: None,
            },
        );
        assert_eq!(
            PatternWithFallback::new("/abc/x yz.js").unwrap(),
            PatternWithFallback {
                base: Pattern::new("/abc/x yz.js").unwrap(),
                fallback: None,
            },
        );

        assert_eq!(
            PatternWithFallback::new("/abc**").unwrap(),
            PatternWithFallback {
                base: Pattern::new("/abc*").unwrap(),
                fallback: Some(Pattern::new("/abc*/**").unwrap()),
            },
        );

        assert_eq!(
            PatternWithFallback::new("/**").unwrap(),
            PatternWithFallback {
                base: Pattern::new("/**").unwrap(),
                fallback: None,
            },
        );

        assert_eq!(
            PatternWithFallback::new("**").unwrap(),
            PatternWithFallback {
                base: Pattern::new("**").unwrap(),
                fallback: None,
            },
        );
    }

    #[test]
    fn owner_parses() {
        assert!("@user".parse() == Ok(GitHubOwner::Username("@user".into())));
        assert!("@org/team".parse() == Ok(GitHubOwner::Team("@org/team".into())));
        assert!("user@domain.com".parse() == Ok(GitHubOwner::Email("user@domain.com".into())));
        assert!("bogus".parse::<GitHubOwner>() == Err("not an owner".into()));
    }

    #[test]
    fn owner_displays() {
        assert!(GitHubOwner::Username("@user".into()).to_string() == "@user");
        assert!(GitHubOwner::Team("@org/team".into()).to_string() == "@org/team");
        assert!(GitHubOwner::Email("user@domain.com".into()).to_string() == "user@domain.com");
    }

    #[test]
    fn from_reader_parses() {
        let owners = GitHubOwners::from_reader(EXAMPLE).unwrap();
        assert_eq!(
            owners,
            GitHubOwners::new(vec![
                (
                    PatternWithFallback {
                        base: Pattern::new("**/another").unwrap(),
                        fallback: Some(Pattern::new("**/another/**").unwrap()),
                    },
                    vec![GitHubOwner::Username("@bctocat".into())]
                ),
                (
                    PatternWithFallback {
                        base: Pattern::new("**/etc/**").unwrap(),
                        fallback: None,
                    },
                    vec![GitHubOwner::Username("@actocat".into())]
                ),
                (
                    PatternWithFallback {
                        base: Pattern::new("docs/**").unwrap(),
                        fallback: None,
                    },
                    vec![GitHubOwner::Username("@doctocat".into())]
                ),
                (
                    PatternWithFallback {
                        base: Pattern::new("**/apps/**").unwrap(),
                        fallback: None,
                    },
                    vec![GitHubOwner::Username("@octocat".into())]
                ),
                (
                    PatternWithFallback {
                        base: Pattern::new("**/docs/*").unwrap(),
                        fallback: None,
                    },
                    vec![GitHubOwner::Email("docs@example.com".into())]
                ),
                (
                    PatternWithFallback {
                        base: Pattern::new("build/logs/**").unwrap(),
                        fallback: None,
                    },
                    vec![GitHubOwner::Username("@doctocat".into())]
                ),
                (
                    PatternWithFallback {
                        base: Pattern::new("**/*.go").unwrap(),
                        fallback: None,
                    },
                    vec![GitHubOwner::Email("docs@example.com".into())]
                ),
                (
                    PatternWithFallback {
                        base: Pattern::new("**/*.js").unwrap(),
                        fallback: None,
                    },
                    vec![GitHubOwner::Username("@js-owner".into())]
                ),
                (
                    PatternWithFallback {
                        base: Pattern::new("**/*").unwrap(),
                        fallback: None,
                    },
                    vec![
                        GitHubOwner::Username("@global-owner1".into()),
                        GitHubOwner::Username("@global-owner2".into()),
                    ]
                ),
            ])
        )
    }

    #[test]
    fn owners_owns_wildcard() {
        let owners = GitHubOwners::from_reader(EXAMPLE).unwrap();
        assert_eq!(
            owners.of("foo.txt"),
            Some(vec![
                GitHubOwner::Username("@global-owner1".into()),
                GitHubOwner::Username("@global-owner2".into()),
            ])
        );
        assert_eq!(
            owners.of("foo/bar.txt"),
            Some(vec![
                GitHubOwner::Username("@global-owner1".into()),
                GitHubOwner::Username("@global-owner2".into()),
            ])
        )
    }

    #[test]
    fn owners_owns_js_extention() {
        let owners = GitHubOwners::from_reader(EXAMPLE).unwrap();
        assert_eq!(
            owners.of("foo.js"),
            Some(vec![GitHubOwner::Username("@js-owner".into())])
        );
        assert_eq!(
            owners.of("foo/bar.js"),
            Some(vec![GitHubOwner::Username("@js-owner".into())])
        )
    }

    #[test]
    fn owners_owns_go_extention() {
        let owners = GitHubOwners::from_reader(EXAMPLE).unwrap();
        assert_eq!(
            owners.of("foo.go"),
            Some(vec![GitHubOwner::Email("docs@example.com".into())])
        );
        assert_eq!(
            owners.of("foo/bar.go"),
            Some(vec![GitHubOwner::Email("docs@example.com".into())])
        )
    }

    #[test]
    fn owners_owns_anchored_build_logs() {
        let owners = GitHubOwners::from_reader(EXAMPLE).unwrap();
        // relative to root
        assert_eq!(
            owners.of("build/logs/foo.go"),
            Some(vec![GitHubOwner::Username("@doctocat".into())])
        );
        assert_eq!(
            owners.of("build/logs/foo/bar.go"),
            Some(vec![GitHubOwner::Username("@doctocat".into())])
        );
        // not relative to root
        assert_eq!(
            owners.of("foo/build/logs/foo.go"),
            Some(vec![GitHubOwner::Email("docs@example.com".into())])
        )
    }

    #[test]
    fn owners_owns_unanchored_docs() {
        let owners = GitHubOwners::from_reader(EXAMPLE).unwrap();
        // docs anywhere
        assert_eq!(
            owners.of("foo/docs/foo.js"),
            Some(vec![GitHubOwner::Email("docs@example.com".into())])
        );
        assert_eq!(
            owners.of("foo/bar/docs/foo.js"),
            Some(vec![GitHubOwner::Email("docs@example.com".into())])
        );
        // but not nested
        assert_eq!(
            owners.of("foo/bar/docs/foo/foo.js"),
            Some(vec![GitHubOwner::Username("@js-owner".into())])
        )
    }

    #[test]
    fn owners_owns_unanchored_apps() {
        let owners = GitHubOwners::from_reader(EXAMPLE).unwrap();
        assert_eq!(
            owners.of("foo/apps/foo.js"),
            Some(vec![GitHubOwner::Username("@octocat".into())])
        );
        assert_eq!(
            owners.of("./foo/apps/foo.js"),
            Some(vec![GitHubOwner::Username("@octocat".into())])
        )
    }

    #[test]
    fn owners_owns_anchored_docs() {
        let owners = GitHubOwners::from_reader(EXAMPLE).unwrap();
        // relative to root
        assert_eq!(
            owners.of("docs/foo.js"),
            Some(vec![GitHubOwner::Username("@doctocat".into())])
        );
        assert_eq!(
            owners.of("./docs/foo.js"),
            Some(vec![GitHubOwner::Username("@doctocat".into())])
        )
    }

    #[test]
    fn implied_children_owners() {
        let owners = GitHubOwners::from_reader("foo/bar @doug".as_bytes()).unwrap();
        assert_eq!(
            owners.of("foo/bar/baz.rs"),
            Some(vec![GitHubOwner::Username("@doug".into())])
        );
    }

    #[test]
    fn directory_path_owners() {
        let owners = GitHubOwners::from_reader(
            r#"
* @default
/a/b/c/ @dir-with-slash
/a/b/d @dir-without-slash
/a/*/e* @dir-glob
/a/b/f/* @dir-children
/a/b/* @parent-children
/a/b/g/*.py @python-files
/a/b/g/BUILD.bazel @build-file
/b.c? @dotted-single-char
"#
            .as_bytes(),
        )
        .unwrap();
        let owner = |path: &str| owners.of(path).map(|o| o[0].to_string());

        assert_eq!(owner("a/b/c/"), Some("@dir-with-slash".into()));
        assert_eq!(owner("b.c/"), Some("@default".into()));
        assert_eq!(owner("b.cd"), Some("@dotted-single-char".into()));
        assert_eq!(owner("a/b/c/sub/"), Some("@dir-with-slash".into()));
        assert_eq!(owner("a/b/d/"), Some("@dir-without-slash".into()));
        assert_eq!(owner("a/x/e/"), Some("@dir-glob".into()));
        assert_eq!(owner("a/b/f/"), Some("@dir-children".into()));
        assert_eq!(owner("a/b/g/"), Some("@default".into()));
        assert_eq!(owner("z/"), Some("@default".into()));

        // a path without a trailing slash is still a file
        assert_eq!(owner("a/b/g/x.py"), Some("@python-files".into()));
        assert_eq!(owner("a/b/g/BUILD.bazel"), Some("@build-file".into()));
        assert_eq!(owner("a/b/x.txt"), Some("@parent-children".into()));
    }

    #[test]
    fn relative_path_owners() {
        let owners = GitHubOwners::from_reader("foo/bar @doug".as_bytes()).unwrap();
        assert_eq!(
            owners.of("./foo/bar/baz.rs"),
            Some(vec![GitHubOwner::Username("@doug".into())])
        );
        assert_eq!(owners.of(".foo/bar/baz.rs"), None);
        assert_eq!(owners.of("./"), None);
        assert_eq!(
            owners.of("./foo/bar/baz.rs"),
            Some(vec![GitHubOwner::Username("@doug".into())])
        )
    }

    #[test]
    fn anchored_directory_matches_deeply_nested_files() {
        let codeowners = r#"
/src @owner1
/src/components @owner2
"#;
        let owners = GitHubOwners::from_reader(codeowners.as_bytes()).unwrap();

        // Deeply nested file should match /src/components (the more specific pattern)
        assert_eq!(
            owners.of("src/components/ui/buttons/primary_button.rs"),
            Some(vec![GitHubOwner::Username("@owner2".into())])
        );

        // Less deeply nested should also work
        assert_eq!(
            owners.of("src/components/foo.rs"),
            Some(vec![GitHubOwner::Username("@owner2".into())])
        );

        // Direct child should work
        assert_eq!(
            owners.of("src/components/file.rs"),
            Some(vec![GitHubOwner::Username("@owner2".into())])
        );

        // src/ alone should match owner1
        assert_eq!(
            owners.of("src/other/file.rs"),
            Some(vec![GitHubOwner::Username("@owner1".into())])
        );
    }

    #[test]
    fn pattern_fallback_for_anchored_directory() {
        // /src/components should create base "src/components" with fallback "src/components/**"
        let pat = pattern("/src/components").unwrap();
        assert_eq!(pat.base.as_str(), "src/components");
        assert!(pat.fallback.is_some());
        assert_eq!(pat.fallback.as_ref().unwrap().as_str(), "src/components/**");

        // Verify the fallback pattern actually matches nested paths
        let nested_path = Path::new("src/components/ui/buttons/primary_button.rs");

        // Base should NOT match (it's just "src/components")
        assert!(!pat.base.matches_path_with(nested_path, MATCH_OPTIONS));

        // Fallback SHOULD match
        assert!(
            pat.fallback
                .as_ref()
                .unwrap()
                .matches_path_with(nested_path, MATCH_OPTIONS),
            "Fallback pattern 'src/components/**' should match deeply nested path"
        );

        // Combined matches_path should work
        assert!(pat.matches_path(nested_path));
    }

    #[test]
    fn parent_walking_matches_intermediate_paths() {
        let pat = pattern("/src/components").unwrap();

        // The base pattern should match the exact directory path
        assert!(
            pat.base
                .matches_path_with(Path::new("src/components"), MATCH_OPTIONS),
            "Base pattern 'src/components' should match exact path 'src/components'"
        );

        // The fallback should match intermediate paths under the directory
        assert!(
            pat.fallback
                .as_ref()
                .unwrap()
                .matches_path_with(Path::new("src/components/ui"), MATCH_OPTIONS),
            "Fallback 'src/components/**' should match 'src/components/ui'"
        );
    }

    #[test]
    fn specific_pattern_wins_over_general_for_nested_files() {
        let codeowners = r#"
* @fallback-owner
/src @general-owner @extra-owner
/src/components @specific-owner
/src/components/special @very-specific-owner
"#;
        let owners = GitHubOwners::from_reader(codeowners.as_bytes()).unwrap();

        // Deeply nested file should match /src/components, not /src or *
        let file_path = "src/components/nested/deeply/file.rs";
        let result = owners.of(file_path);

        assert!(result.is_some(), "File should have owners");
        let result_owners = result.unwrap();

        // Should get exactly 1 owner from /src/components
        assert_eq!(
            result_owners.len(),
            1,
            "Should have 1 owner from /src/components, got: {result_owners:?}",
        );

        let owner_strings: Vec<String> = result_owners.iter().map(|o| o.to_string()).collect();

        // Should NOT contain @extra-owner (that's from /src)
        assert!(
            !owner_strings.iter().any(|o| o.contains("extra-owner")),
            "Should NOT contain @extra-owner (that's from /src). Got: {:?}",
            owner_strings
        );

        // Should NOT contain @fallback-owner (that's from *)
        assert!(
            !owner_strings.iter().any(|o| o.contains("fallback-owner")),
            "Should NOT contain @fallback-owner (that's from *). Got: {:?}",
            owner_strings
        );

        // Should contain the specific owner
        assert!(owner_strings.contains(&"@specific-owner".to_string()));
    }

    #[test]
    fn finds_the_same_owners_as_matching_every_pattern() {
        const PATTERN_PIECES: &[&str] = &[
            "a", "B", "ab", "/", "/", "*", "**", "/**/", "/*", "?", "[ab]", "[a/b]", "]", "{", ".",
            "\\", "é", "É",
        ];
        const PATH_PIECES: &[&str] = &[
            "a", "b", "A", "ab", "/", "/", "./", ".", "]", "{", "\\", "é",
        ];
        let mut rng = StdRng::seed_from_u64(0);
        let mut random_text = |pieces: &[&str], max: usize| -> String {
            (0..rng.gen_range(1..=max))
                .filter_map(|_| pieces.choose(&mut rng).copied())
                .collect()
        };
        let mut matched = 0;

        for _ in 0..20_000 {
            let file: String = (0..6)
                .map(|i| format!("{} @owner{i}\n", random_text(PATTERN_PIECES, 5)))
                .collect();
            let Ok(owners) = GitHubOwners::from_reader(file.as_bytes()) else {
                continue;
            };

            for _ in 0..10 {
                let path = random_text(PATH_PIECES, 7);
                let expected = owners
                    .paths
                    .iter()
                    .find(|(pattern, _)| owns_path(pattern, Path::new(&path), &path))
                    .map(|(_, owners)| owners.clone());
                matched += usize::from(expected.is_some());
                assert_eq!(owners.of(&path), expected, "{path:?} against {file}");
            }
        }

        assert!(matched > 1_000, "only {} paths matched a rule", matched);
    }
}
