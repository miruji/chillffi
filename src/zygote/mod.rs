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
#[cfg(test)]
mod tests;
// =================================================================================================
