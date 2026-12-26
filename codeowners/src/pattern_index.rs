use std::{
    collections::{BTreeSet, HashMap},
    path::is_separator,
};

const WILDCARDS: [char; 3] = ['*', '?', '['];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Case {
    Sensitive,
    AsciiInsensitive,
}

/// Narrows a path to the few glob patterns that could match it.
///
/// Every pattern is filed under text that a matching path must contain: its leading directory, or
/// one of its file or directory names. The candidates still have to be matched, but no other
/// pattern can match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternIndex {
    by_location: HashMap<String, Vec<usize>>,
    by_component: HashMap<String, Vec<usize>>,
    case: Case,
}

enum Key<'a> {
    /// The whole pattern when it has no wildcard, else the directory before its first wildcard
    Location(&'a str),
    /// The last file or directory name without a wildcard, for a pattern that can match anywhere
    Component(&'a str),
}

impl PatternIndex {
    pub fn new<'a>(patterns: impl IntoIterator<Item = &'a str>, case: Case) -> Self {
        let mut index = Self {
            by_location: HashMap::new(),
            by_component: HashMap::new(),
            case,
        };
        for (position, pattern) in patterns.into_iter().enumerate() {
            let normalized = index.normalize(pattern);
            let (positions_by_key, key) = match Key::of(&normalized) {
                Key::Location(key) => (&mut index.by_location, key),
                Key::Component(key) => (&mut index.by_component, key),
            };
            positions_by_key
                .entry(String::from(key))
                .or_default()
                .push(position);
        }
        index
    }

    /// The positions of the patterns that could match any of `paths`, or a directory that holds one
    /// of them, in ascending order.
    pub fn candidates<'a>(&self, paths: impl IntoIterator<Item = &'a str>) -> Vec<usize> {
        let paths: Vec<String> = paths.into_iter().map(|path| self.normalize(path)).collect();
        let mut locations = BTreeSet::from([""]);
        let mut components = BTreeSet::new();
        for path in &paths {
            locations.insert(path);
            for (slash, _) in path.match_indices('/') {
                locations.extend([&path[..slash], &path[..=slash]]);
            }
            components.extend(path.split('/'));
        }

        let mut candidates: Vec<usize> = locations
            .into_iter()
            .filter_map(|location| self.by_location.get(location))
            .chain(
                components
                    .into_iter()
                    .filter_map(|component| self.by_component.get(component)),
            )
            .flatten()
            .copied()
            .collect();
        candidates.sort_unstable();
        candidates
    }

    /// `glob` treats every separator of the platform as equal, and ignores only ASCII case.
    fn normalize(&self, text: &str) -> String {
        text.chars()
            .map(|c| match self.case {
                _ if is_separator(c) => '/',
                Case::Sensitive => c,
                Case::AsciiInsensitive => c.to_ascii_lowercase(),
            })
            .collect()
    }
}

impl<'a> Key<'a> {
    fn of(pattern: &'a str) -> Self {
        let Some(wildcard) = pattern.find(WILDCARDS) else {
            return Key::Location(pattern);
        };
        let directory = &pattern[..pattern[..wildcard].rfind('/').map_or(0, |slash| slash + 1)];
        if !matches!(directory, "" | "/") || pattern.contains('[') {
            // A `/` inside `[...]` does not separate path components
            return Key::Location(directory);
        }
        pattern
            .rsplit('/')
            .find(|component| !component.is_empty() && !component.contains(WILDCARDS))
            .map_or(Key::Location(directory), Key::Component)
    }
}
