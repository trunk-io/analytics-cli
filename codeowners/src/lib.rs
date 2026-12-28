mod codeowners;
mod escapes;
mod github;
mod gitlab;
mod owners_by_file;
mod pattern_index;
mod traits;

pub use codeowners::{
    BindingsOwners, BindingsOwnersAndId, BindingsOwnersAndSource, CodeOwners, CodeOwnersFile,
    CodeOwnersSearch, Owners, OwnersSource, associate_codeowners,
    associate_codeowners_multithreaded, flatten_code_owners,
};
pub use github::{BindingsGitHubOwners, GitHubOwner, GitHubOwners};
pub use gitlab::{BindingsGitLabOwners, GitLabOwner, GitLabOwners};
pub use owners_by_file::OwnersByFile;
pub use traits::{FromPath, FromReader, OwnersOfPath};
