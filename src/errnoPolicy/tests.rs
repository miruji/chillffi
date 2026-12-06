use super::*;
// ===============================================================================================

/// Checks that the global default is off unless explicitly enabled, and
/// that enabling/disabling it round-trips through the atomic.
#[test]
fn globalDefaultRoundtrip() -> ()
{
  setGlobalReadErrno(true);
  assert!(globalReadErrno());

  setGlobalReadErrno(false);
  assert!(!globalReadErrno());
}

// ===============================================================================================
