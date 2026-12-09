mod zygote;
pub use zygote::
{
  //
  ClonedZygote,
  ZygoteGuard,
  ZygoteStack,

  //
  init,

  //
  zygoteCommand
};

pub use zygote::dropZygoteMarker;
// =================================================================================================
#[cfg(all(test, feature = "autoInit"))]
mod tests;
// =================================================================================================
