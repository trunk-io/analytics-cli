use std::{collections::HashMap, path::is_separator, sync::OnceLock};

use glob::{MatchOptions, Pattern};

const WILDCARDS: [char; 3] = ['*', '?', '['];

/// Finds the last of a section's patterns that matches a path.
///
/// Every pattern is filed under text that a matching path must contain, so a lookup compiles and
/// runs only the globs filed under the path's own directories and file name.
#[derive(Debug, Clone)]
pub struct RuleMatcher {
    by_location: HashMap<String, Vec<usize>>,
    by_file_name: HashMap<String, Vec<usize>>,
    rules: Vec<Rule>,
}

#[derive(Debug, Clone)]
struct Rule {
    pattern: String,
    glob: OnceLock<Option<Pattern>>,
}

enum Key<'a> {
    /// The whole pattern when it has no wildcard, else the directory before its first wildcard
    Location(&'a str),
    FileName(&'a str),
}

impl RuleMatcher {
    pub fn new<'a>(patterns: impl Iterator<Item = &'a String>) -> Self {
        let mut matcher = Self {
            by_location: HashMap::new(),
            by_file_name: HashMap::new(),
            rules: Vec::new(),
        };
        for (index, pattern) in patterns.enumerate() {
            let normalized = normalize_separators(pattern);
            let (rules_by_key, key) = match Key::of(&normalized) {
                Key::Location(key) => (&mut matcher.by_location, key),
                Key::FileName(key) => (&mut matcher.by_file_name, key),
            };
            rules_by_key
                .entry(String::from(key))
                .or_default()
                .push(index);
            matcher.rules.push(Rule {
                pattern: pattern.clone(),
                glob: OnceLock::new(),
            });
        }
        matcher
    }

    pub fn last_match(&self, path: &str) -> Option<usize> {
        let normalized = normalize_separators(path);
        let directories = normalized
            .match_indices('/')
            .map(|(index, _)| &normalized[..=index]);
        let file = (!normalized.ends_with('/')).then_some(normalized.as_str());
        let file_name = normalized.rsplit('/').next().unwrap_or_default();

        let mut candidates: Vec<usize> = directories
            .chain(file)
            .filter_map(|location| self.by_location.get(location))
            .chain(self.by_file_name.get(file_name))
            .flatten()
            .copied()
            .collect();
        candidates.sort_unstable_by(|a, b| b.cmp(a));
        candidates
            .into_iter()
            .find(|index| self.rules[*index].matches(path))
    }
}

impl Rule {
    fn matches(&self, path: &str) -> bool {
        self.glob
            .get_or_init(|| Pattern::new(&self.pattern).ok())
            .as_ref()
            .is_some_and(|glob| {
                glob.matches_with(
                    path,
                    MatchOptions {
                        case_sensitive: true,
                        require_literal_leading_dot: false,
                        require_literal_separator: true,
                    },
                )
            })
    }
}

impl<'a> Key<'a> {
    fn of(pattern: &'a str) -> Self {
        let Some(wildcard) = pattern.find(WILDCARDS) else {
            return Key::Location(pattern);
        };
        let directory = &pattern[..pattern[..wildcard].rfind('/').map_or(0, |slash| slash + 1)];
        let file_name = pattern.rsplit('/').next().unwrap_or_default();
        // A `/` inside `[...]` does not separate path components
        let ends_in_file_name =
            !file_name.is_empty() && !file_name.contains(WILDCARDS) && !pattern.contains('[');
        if directory == "/" && ends_in_file_name {
            Key::FileName(file_name)
        } else {
            Key::Location(directory)
        }
    }
}

/// `glob` treats every separator of the platform as equal.
fn normalize_separators(text: &str) -> String {
    text.chars()
        .map(|c| if is_separator(c) { '/' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use rand::{rngs::StdRng, seq::SliceRandom, Rng, SeedableRng};

    use super::*;

    fn random_text(rng: &mut StdRng, pieces: &[&str]) -> String {
        (0..rng.gen_range(1..=6))
            .filter_map(|_| pieces.choose(rng).copied())
            .collect()
    }

    #[test]
    fn finds_the_same_rule_as_matching_every_glob() {
        const PATTERN_PIECES: &[&str] = &[
            "a", "b", "ab", "/", "/", "*", "**", "/**/", "/**/*", "?", "[ab]", "[!a]", "[a/b]",
            "[", "]", "{", ".", "\\", "é",
        ];
        const PATH_PIECES: &[&str] = &["a", "b", "ab", "/", "/", ".", "[", "]", "{", "\\", "é"];
        let mut rng = StdRng::seed_from_u64(0);
        let mut matched = 0;

        for _ in 0..20_000 {
            let patterns: Vec<String> = (0..6)
                .map(|_| {
                    let root = if rng.gen() { "/" } else { "/**/" };
                    format!("{root}{}", random_text(&mut rng, PATTERN_PIECES))
                })
                .collect();
            let matcher = RuleMatcher::new(patterns.iter());

            for _ in 0..10 {
                let path = format!("/{}", random_text(&mut rng, PATH_PIECES));
                let expected = matcher.rules.iter().rposition(|rule| rule.matches(&path));
                assert_eq!(
                    matcher.last_match(&path),
                    expected,
                    "{path:?} against {patterns:?}"
                );
                matched += usize::from(expected.is_some());
            }
        }

        assert!(matched > 1_000, "only {} paths matched a rule", matched);
    }

    #[test]
    fn compiles_only_the_globs_that_could_match() {
        let patterns = [
            "/packs/a/**/*",
            "/packs/b/**/*",
            "/packs/b/spec.rb",
            "/**/spec.rb",
            "/**/other.rb",
        ]
        .map(String::from);
        let matcher = RuleMatcher::new(patterns.iter());

        assert_eq!(matcher.last_match("/packs/a/x/none.rb"), Some(0));
        assert_eq!(matcher.last_match("/packs/c/spec.rb"), Some(3));

        let compiled: Vec<bool> = matcher
            .rules
            .iter()
            .map(|rule| rule.glob.get().is_some())
            .collect();
        assert_eq!(compiled, [true, false, false, true, false]);
    }
}
