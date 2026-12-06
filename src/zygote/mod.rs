mod zygote;
pub use zygote::
{
  //
  FFIRequest,
  FFIResponse,

  //
  ClonedZygote,
  ZygoteGuard,
  ZygoteStack,
  ZygoteState,

  //
  runAsZygoteNamed,
  setZygoteCommand,

  //
  zygoteCommand
};
// =================================================================================================
#[cfg(all(test, feature = "autoInit"))]
mod tests;
// =================================================================================================
