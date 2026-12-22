
// =================================================================================================

/// Handle of a closure registered in the `Zygote clone`'s callback registry.
///
/// The `u64` is the registry ID — passed to C, it acts as a function pointer.
///
/// Hosts that store callbacks as objects clone it on each call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Callback(pub(crate) u64);

impl Callback
{
  /// Registry ID of the `callback` (diagnostics, host-side bookkeeping).
  pub const fn id(&self) -> u64
  {
    self.0
  }
}

// =================================================================================================

// todo It is not clear whether it is worth merging it with the callback branch.
//  In theory, they are related and should be together.
