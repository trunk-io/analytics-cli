use std::{borrow::Borrow, collections::HashMap};

use crate::codeowners::{CodeOwners, flatten_code_owners};

/// Finds the owners of files, matching each distinct file against the rules once.
///
/// Tests often share a file, and matching a path against a large CODEOWNERS file is slow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnersByFile<C> {
    codeowners: C,
    owners: HashMap<String, Vec<String>>,
}

impl<C: Borrow<CodeOwners>> OwnersByFile<C> {
    pub fn new(codeowners: C) -> Self {
        Self {
            codeowners,
            owners: HashMap::new(),
        }
    }

    pub fn of(&mut self, file: &str) -> &[String] {
        if !self.owners.contains_key(file) {
            let owners = flatten_code_owners(self.codeowners.borrow(), file);
            self.owners.insert(String::from(file), owners);
        }
        &self.owners[file]
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::OwnersSource;

    /// Counts how often the rules are read
    struct CountedCodeOwners<'a> {
        codeowners: CodeOwners,
        reads: &'a Cell<usize>,
    }

    impl Borrow<CodeOwners> for CountedCodeOwners<'_> {
        fn borrow(&self) -> &CodeOwners {
            self.reads.set(self.reads.get() + 1);
            &self.codeowners
        }
    }

    #[test]
    fn matches_each_file_once() {
        let reads = Cell::new(0);
        let mut owners = OwnersByFile::new(CountedCodeOwners {
            codeowners: CodeOwners::parse(b"a.rb @a\nb.rb @b @c".to_vec(), &OwnersSource::GitLab),
            reads: &reads,
        });

        for _ in 0..2 {
            assert_eq!(owners.of("a.rb"), ["@a"]);
            assert_eq!(owners.of("b.rb"), ["@b", "@c"]);
            assert!(owners.of("unowned.rb").is_empty());
        }

        assert_eq!(reads.get(), 3);
    }
}
