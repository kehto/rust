//! In-memory object stores for NAP-GIT and NAP-HASHTREE.

mod refs;

pub use refs::*;
mod git;
pub use git::*;
