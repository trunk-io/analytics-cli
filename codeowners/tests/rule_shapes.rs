//! Rule shapes that large CODEOWNERS files use, with a path each one owns and a path it does not.

use codeowners::{CodeOwners, OwnersSource, flatten_code_owners};

fn owners_of(rules: &str, source: OwnersSource, path: &str) -> Vec<String> {
    let codeowners = CodeOwners::parse(rules.as_bytes().to_vec(), &source);
    assert!(codeowners.owners.is_some(), "{rules:?} does not parse");
    flatten_code_owners(&codeowners, path)
}

#[test]
fn both_formats_agree_on_common_rule_shapes() {
    #[rustfmt::skip]
    const CASES: &[(&str, &[&str], &[&str])] = &[
        // Every file
        ("*", &["a.rb", "a/b/c.rb"], &[]),
        ("*.rb", &["a.rb", "a/b/c.rb"], &["a.rbi", "a.rb.txt"]),
        ("**/*.rb", &["a.rb", "a/b/c.rb"], &["a.txt"]),
        ("*user*", &["user.rb", "a/new_users.rb"], &["a/b.rb"]),
        // The root only
        ("/*", &["README.md", ".env"], &["docs/a.md", "a/b/c.rb"]),
        ("/*.md", &["README.md"], &["docs/a.md", "README.txt"]),
        ("/jest*.js", &["jest.js", "jest.config.js"], &["jest/a/b.js", "a/jest.js"]),
        // One directory
        ("/docs/*", &["docs/a.md"], &["docs/a/b.md", "a/docs/b.md"]),
        ("/docs/*.md", &["docs/a.md"], &["docs/a/b.md", "docs/a.txt"]),
        ("/app/user*.rb", &["app/user.rb", "app/users.rb"], &["app/user/a.rb", "app/a.rb"]),
        // A directory and everything below it
        ("/app/", &["app/a.rb", "app/a/b/c.rb"], &["app.rb", "lib/app/a.rb"]),
        ("/app/**/", &["app/a.rb", "app/a/b/c.rb"], &["lib/a.rb"]),
        ("/app/**/*", &["app/a.rb", "app/a/b/c.rb"], &["lib/a.rb"]),
        ("/app/**/**", &["app/a.rb", "app/a/b/c.rb"], &["lib/a.rb"]),
        ("docs/", &["docs/a.md", "a/docs/b/c.md"], &["a/docs.md"]),
        ("spec/models/user/", &["spec/models/user/a.rb", "packs/a/spec/models/user/b.rb"], &["spec/models/a.rb"]),
        // Wildcards between names
        ("/packs/*/config", &["packs/a/config"], &["packs/config", "packs/a/b/config"]),
        ("/packs/*/app/**/*", &["packs/a/app/b/c.rb"], &["packs/a/b/app/c.rb"]),
        ("/packs/**/user.rb", &["packs/user.rb", "packs/a/b/user.rb"], &["user.rb"]),
        ("/packs/**/*user*", &["packs/a/new_users.rb"], &["packs/a/b.rb"]),
        ("/packs/**/*user*/**/*", &["packs/a/users/b/c.rb"], &["packs/a/b/c.rb"]),
        ("/packs/user*/**/*", &["packs/users/a/b.rb"], &["packs/a/users/b.rb"]),
        // Characters that are not wildcards in CODEOWNERS
        ("/web/(core)/page.tsx", &["web/(core)/page.tsx"], &["web/core/page.tsx"]),
        ("/web/(core)/", &["web/(core)/(layout)/page.tsx"], &["web/page.tsx"]),
        ("/web/{id}/page.tsx", &["web/{id}/page.tsx"], &["web/id/page.tsx"]),
        ("/web/@modal/a,b.tsx", &["web/@modal/a,b.tsx"], &["web/modal/a,b.tsx"]),
        // Escaped characters
        (r"/web/\[id\]/page.tsx", &["web/[id]/page.tsx"], &["web/i/page.tsx", "web/page.tsx"]),
        (r"/web/\[id\]/", &["web/[id]/a/page.tsx"], &["web/i/page.tsx", "web/id/page.tsx"]),
        (r"/web/\[id\]/**/*.tsx", &["web/[id]/a/page.tsx"], &["web/[id]/a/page.ts"]),
        (r"/web/\[org\]/\[...slug\]/**/**", &["web/[org]/[...slug]/page.tsx"], &["web/[org]/page.tsx"]),
        (r"web/\[id\]/", &["web/[id]/a.tsx", "packs/a/web/[id]/b/c.tsx"], &["web/id/a.tsx"]),
        (r"/web/\*.md", &["web/*.md"], &["web/a.md"]),
        (r"/web/\?.md", &["web/?.md"], &["web/a.md"]),
        (r"/web/\\.md", &[r"web/\.md"], &["web/a.md"]),
        (r"/web/\!a.md", &["web/!a.md"], &["web/a.md"]),
        (r"/web/\#a.md", &["web/#a.md"], &["web/a.md"]),
        (r"/release\ notes/", &["release notes/a.md", "release notes/a/b.md"], &["release/a.md", "notes/a.md"]),
        (r"/docs/user\ guide*.md", &["docs/user guide 1.md"], &["docs/user.md", "docs/guide.md"]),
        (r"user\ guide.md", &["user guide.md", "docs/user guide.md"], &["guide.md"]),
    ];

    for source in [OwnersSource::GitHub, OwnersSource::GitLab] {
        for (pattern, owned, not_owned) in CASES {
            for separator in [" ", "\t"] {
                let rule = format!("{pattern}{separator}@org/team");
                for path in *owned {
                    assert_eq!(
                        owners_of(&rule, source, path),
                        ["@org/team"],
                        "{source:?}: {rule:?} must own {path}"
                    );
                }
                for path in *not_owned {
                    assert!(
                        owners_of(&rule, source, path).is_empty(),
                        "{source:?}: {rule:?} must not own {path}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_later_rule_without_owners_removes_them() {
    let rules = "/app/ @org/app\n/app/generated/\n/app/generated/kept.rb @org/kept\n";
    for source in [OwnersSource::GitHub, OwnersSource::GitLab] {
        assert_eq!(owners_of(rules, source, "app/a.rb"), ["@org/app"]);
        assert!(owners_of(rules, source, "app/generated/a.rb").is_empty());
        assert_eq!(
            owners_of(rules, source, "app/generated/kept.rb"),
            ["@org/kept"]
        );
    }
}

#[test]
fn a_repeated_pattern_counts_from_its_last_rule() {
    let rules = "/app/ @org/first\n/app/a.rb @org/file\n/app/ @org/last\n";
    for source in [OwnersSource::GitHub, OwnersSource::GitLab] {
        assert_eq!(owners_of(rules, source, "app/a.rb"), ["@org/last"]);
        assert_eq!(owners_of(rules, source, "app/b.rb"), ["@org/last"]);
    }
}

/// Ruby's `fnmatch`, which GitLab uses, reads a `**` that no `/` follows as `*`.
#[test]
fn a_double_star_at_the_end_crosses_directories_only_on_github() {
    for (pattern, direct, nested) in [
        ("/app/**", "app/a.rb", "app/a/b.rb"),
        ("/packs/*/app/**", "packs/a/app/b.rb", "packs/a/app/b/c.rb"),
        (r"/web/\[id\]/**", "web/[id]/a.tsx", "web/[id]/a/b.tsx"),
    ] {
        let rule = format!("{pattern} @org/team");
        for source in [OwnersSource::GitHub, OwnersSource::GitLab] {
            assert_eq!(owners_of(&rule, source, direct), ["@org/team"], "{rule}");
        }
        assert_eq!(
            owners_of(&rule, OwnersSource::GitHub, nested),
            ["@org/team"]
        );
        assert!(owners_of(&rule, OwnersSource::GitLab, nested).is_empty());
    }
}

/// GitHub documents that this escape does not work there.
#[test]
fn an_escaped_pound_sign_starts_a_pattern_only_on_gitlab() {
    let rules = "* @org/all\n\\#a.md @org/team";
    assert_eq!(
        owners_of(rules, OwnersSource::GitLab, "#a.md"),
        ["@org/team"]
    );
    assert_eq!(
        owners_of(rules, OwnersSource::GitHub, "#a.md"),
        ["@org/all"]
    );
}

/// GitLab needs the trailing slash to own what a directory holds. GitHub does not.
#[test]
fn a_directory_without_a_trailing_slash_owns_its_files_only_on_github() {
    let rule = "/packs/user @org/team";
    assert_eq!(
        owners_of(rule, OwnersSource::GitHub, "packs/user/a.rb"),
        ["@org/team"]
    );
    assert!(owners_of(rule, OwnersSource::GitLab, "packs/user/a.rb").is_empty());
}
