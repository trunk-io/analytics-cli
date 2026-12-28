mod codeowners;
mod github;
mod gitlab;
mod pattern_index;
mod traits;

pub use codeowners::{
    BindingsOwners, BindingsOwnersAndId, BindingsOwnersAndSource, CodeOwners, CodeOwnersFile,
    CodeOwnersSearch, Owners, OwnersSource, associate_codeowners,
    associate_codeowners_multithreaded, flatten_code_owners,
};
pub use github::{BindingsGitHubOwners, GitHubOwner, GitHubOwners};
pub use gitlab::{BindingsGitLabOwners, GitLabOwner, GitLabOwners};
pub use traits::{FromPath, FromReader, OwnersOfPath};
