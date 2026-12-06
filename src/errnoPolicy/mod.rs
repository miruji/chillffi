mod errnoPolicy;
pub(super) use errnoPolicy::*;
pub use errnoPolicy::setGlobalReadErrno;
// =================================================================================================
#[cfg(all(test, feature = "autoInit"))]
mod tests;
// =================================================================================================
