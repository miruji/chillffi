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

  //
  runAsZygoteNamed,
  setZygoteCommand,
  initZygote,

  //
  zygoteCommand
};
// =================================================================================================
#[cfg(all(test, feature = "autoInit"))]
mod tests;
// =================================================================================================
