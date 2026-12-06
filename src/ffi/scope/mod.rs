mod scope;
pub(super) use scope::*;
pub(crate) use scope::internal;
pub use scope::{Scope, FFIScope};
// =================================================================================================
#[cfg(all(test, feature = "autoInit"))]
mod tests;
// =================================================================================================
