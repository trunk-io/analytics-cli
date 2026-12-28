use std::sync::OnceLock;

use glob::{MatchOptions, Pattern};

use crate::pattern_index::{Case, PatternIndex};

/// Finds the last of a section's patterns that matches a path, compiling only the globs it tests.
#[derive(Debug, Clone)]
pub struct RuleMatcher {
    index: PatternIndex,
    rules: Vec<Rule>,
}

#[derive(Debug, Clone)]
struct Rule {
    pattern: String,
    glob: OnceLock<Option<Pattern>>,
}

impl RuleMatcher {
    pub fn new<'a>(patterns: impl Iterator<Item = &'a String>) -> Self {
        let rules: Vec<Rule> = patterns
            .map(|pattern| Rule {
                pattern: pattern.clone(),
                glob: OnceLock::new(),
            })
            .collect();
        Self {
            index: PatternIndex::new(
                rules.iter().map(|rule| rule.pattern.as_str()),
                Case::Sensitive,
            ),
            rules,
        }
    }

    pub fn last_match(&self, path: &str) -> Option<usize> {
        self.index
            .candidates([path])
            .into_iter()
            .rev()
            .find(|position| self.rules[*position].matches(path))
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

#[cfg(test)]
mod tests {
    use rand::{Rng, SeedableRng, rngs::StdRng, seq::SliceRandom};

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
                    let root = if rng.gen_bool(0.5) { "/" } else { "/**/" };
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
            "/**/docs/**/*",
            "/**/packs/a/spec/**/*",
            "/**/packs/c/spec/**/*",
        ]
        .map(String::from);
        let matcher = RuleMatcher::new(patterns.iter());

        assert_eq!(matcher.last_match("/packs/a/x/none.rb"), Some(0));
        assert_eq!(matcher.last_match("/packs/c/spec.rb"), Some(3));
        assert_eq!(matcher.last_match("/x/packs/c/spec/y.rb"), Some(7));

        let compiled: Vec<bool> = matcher
            .rules
            .iter()
            .map(|rule| rule.glob.get().is_some())
            .collect();
        assert_eq!(
            compiled,
            [true, false, false, true, false, false, false, true]
        );
    }
}
