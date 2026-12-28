use std::sync::OnceLock;

use glob::{MatchOptions, Pattern};
use indexmap::IndexMap;

use super::Entry;
use crate::pattern_index::{Case, PatternIndex};

/// A section's entries, keyed by pattern. Finds the last one that matches a path, compiling only
/// the globs it tests.
#[derive(Debug, Clone)]
pub struct SectionRules {
    entries: IndexMap<String, Entry>,
    index: PatternIndex,
    globs: Vec<OnceLock<Option<Pattern>>>,
}

/// The index and the globs follow from the entries.
impl PartialEq for SectionRules {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
    }
}

impl Eq for SectionRules {}

impl SectionRules {
    pub fn new(entries: IndexMap<String, Entry>) -> Self {
        Self {
            index: PatternIndex::new(entries.keys().map(String::as_str), Case::Sensitive),
            globs: vec![OnceLock::new(); entries.len()],
            entries,
        }
    }

    pub fn entries(&self) -> &IndexMap<String, Entry> {
        &self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn is_optional(&self) -> bool {
        self.entries.values().all(|entry| entry.optional)
    }

    /// The last entry whose pattern matches `path`.
    ///
    /// **This is not standard GitLab behavior for a pattern that ends in `/**`.** GitLab matches
    /// with Ruby's `File.fnmatch`, where `/app/**` matches only the files directly in `/app/`.
    /// `glob` also matches everything below it, as GitHub does.
    ///
    /// We keep that only because of our own setup: when the user names no format, this parser reads
    /// the file first, even for a repository on GitHub. It is not a reason to add other GitHub
    /// behavior here.
    // TODO(TRUNK-13783): When we know that a file is in GitLab's format, such as when the user sets
    // `TRUNK_CODEOWNERS_TYPE` to `gitlab`, use GitLab's standard behavior instead
    pub fn last_match(&self, path: &str) -> Option<&Entry> {
        self.index
            .candidates([path])
            .into_iter()
            .rev()
            .filter_map(|position| {
                self.entries
                    .get_index(position)
                    .zip(self.globs.get(position))
            })
            .find(|((pattern, _), glob)| {
                glob.get_or_init(|| Pattern::new(pattern).ok())
                    .as_ref()
                    .is_some_and(|glob| glob.matches_with(path, MATCH_OPTIONS))
            })
            .map(|((_, entry), _)| entry)
    }
}

const MATCH_OPTIONS: MatchOptions = MatchOptions {
    case_sensitive: true,
    require_literal_leading_dot: false,
    require_literal_separator: true,
};

#[cfg(test)]
mod tests {
    use rand::{Rng, SeedableRng, rngs::StdRng, seq::SliceRandom};

    use super::*;

    fn rules(patterns: &[String]) -> SectionRules {
        SectionRules::new(
            patterns
                .iter()
                .map(|pattern| {
                    (
                        pattern.clone(),
                        Entry::new(pattern.clone(), String::new(), None, None, None),
                    )
                })
                .collect(),
        )
    }

    fn matching_pattern(rules: &SectionRules, path: &str) -> Option<String> {
        rules.last_match(path).map(|entry| entry.pattern.clone())
    }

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
                    let root = if rng.gen_bool(0.5) { "/" } else { "/**/" };
                    format!("{root}{}", random_text(&mut rng, PATTERN_PIECES))
                })
                .collect();
            let section = rules(&patterns);

            for _ in 0..10 {
                let path = format!("/{}", random_text(&mut rng, PATH_PIECES));
                let expected = section
                    .entries
                    .keys()
                    .rfind(|pattern| {
                        Pattern::new(pattern)
                            .is_ok_and(|glob| glob.matches_with(&path, MATCH_OPTIONS))
                    })
                    .cloned();
                assert_eq!(
                    matching_pattern(&section, &path),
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
            "/**/docs/**/*",
            "/**/packs/a/spec/**/*",
            "/**/packs/c/spec/**/*",
        ]
        .map(String::from);
        let section = rules(&patterns);
        let matching = |path| matching_pattern(&section, path);

        assert_eq!(
            matching("/packs/a/x/none.rb").as_deref(),
            Some("/packs/a/**/*")
        );
        assert_eq!(matching("/packs/c/spec.rb").as_deref(), Some("/**/spec.rb"));
        assert_eq!(
            matching("/x/packs/c/spec/y.rb").as_deref(),
            Some("/**/packs/c/spec/**/*")
        );

        let compiled: Vec<bool> = section
            .globs
            .iter()
            .map(|glob| glob.get().is_some())
            .collect();
        assert_eq!(
            compiled,
            [true, false, false, true, false, false, false, true]
        );
    }
}
