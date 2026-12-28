use std::borrow::Cow;

use glob::Pattern;

/// Rewrites a CODEOWNERS pattern's backslash escapes for `glob`, which has none: `\[` becomes
/// `[[]`.
pub fn translate_escapes(pattern: &str) -> Cow<'_, str> {
    if !pattern.contains('\\') {
        return Cow::Borrowed(pattern);
    }
    let mut translated = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        match (c, chars.clone().next()) {
            ('\\', Some(escaped)) => {
                translated.push_str(&Pattern::escape(escaped.encode_utf8(&mut [0; 4])));
                chars.next();
            }
            _ => translated.push(c),
        }
    }
    Cow::Owned(translated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_only_escaped_characters() {
        for (pattern, expected) in [
            ("/app/*.rb", "/app/*.rb"),
            ("/app/[ab].rb", "/app/[ab].rb"),
            (r"/app/\[id\]/*.rb", "/app/[[]id[]]/*.rb"),
            (r"/app/\*\?", "/app/[*][?]"),
            (r"/app/\é\\b", r"/app/é\b"),
            (r"/app\", r"/app\"),
        ] {
            assert_eq!(translate_escapes(pattern), expected);
        }
    }
}
