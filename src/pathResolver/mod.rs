mod pathResolver;
pub(super) use pathResolver::*;
pub use pathResolver::{PathResolver, addGlobalSearchPath};
// =================================================================================================
#[cfg(all(test, feature = "autoInit"))]
mod tests;
// =================================================================================================
