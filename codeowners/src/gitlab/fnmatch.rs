use crate::escapes::translate_escapes;

/// Rewrites a pattern for `glob` so that it matches as GitLab does, with Ruby's `File.fnmatch` and
/// `FNM_PATHNAME`.
///
/// There, `**` crosses directories only as a whole name before a `/`. Anywhere else, such as at the
/// end of `/app/**`, any number of `*` is the same as one.
pub fn glob_from_fnmatch(pattern: &str) -> String {
    let mut glob = String::with_capacity(pattern.len());
    let mut rest = pattern;
    while let Some(c) = rest.chars().next() {
        let token = match c {
            '\\' => rest.chars().take(2).map(char::len_utf8).sum(),
            '*' => rest.len() - rest.trim_start_matches('*').len(),
            '[' if rest.starts_with("[^") => 2,
            _ => c.len_utf8(),
        };
        let (token, after) = rest.split_at(token);
        let starts_a_name = glob.is_empty() || glob.ends_with('/');
        glob.push_str(match token {
            "**" if starts_a_name && after.starts_with('/') => "**",
            "[^" => "[!",
            _ if c == '*' => "*",
            _ => token,
        });
        rest = after;
    }
    translate_escapes(&glob).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_a_double_star_only_as_a_directory() {
        for (pattern, expected) in [
            ("/app/**/*.rb", "/app/**/*.rb"),
            ("/**/app/**/**", "/**/app/**/*"),
            ("/app/**", "/app/*"),
            ("/app/***/a", "/app/*/a"),
            ("/app/a**/b", "/app/a*/b"),
            ("/app/**a/***", "/app/*a/*"),
            ("/app/[^a]", "/app/[!a]"),
            (r"/app/\[^a\]/\**", "/app/[[]^a[]]/[*]*"),
        ] {
            assert_eq!(glob_from_fnmatch(pattern), expected);
        }
    }
}
