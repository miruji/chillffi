use crate::ffi;
use crate::ffi::scope::Scope;
use crate::platform::{LibcPath, OpenSymbolName};
// =================================================================================================

/// Checks that `Scope::setReadErrno(true)` makes a plain `.result()` call
/// (no `.errno()` on the call itself) surface `errno` via `Scope::lastErrno()`.
#[test]
fn scopeDefaultEnablesErrno() -> ()
{
  let errno: Option<i32> = ffi!(|scope| {
    scope.setReadErrno(true);
    let libc: Library = scope.load(LibcPath)?;
    let fd: i32 =
      libc.call(OpenSymbolName)
        .arg(c"/no/such/chillffi/scope/path")
        .arg::<i32>(0 /* O_RDONLY */)
        .result()?; // relies on the scope default, not `.errno()`.
    assert_eq!(fd, -1);
    Ok(Scope::lastErrno())
  }).expect("scope errno default test failed");

  assert_eq!(errno, Some(libc::ENOENT));
}

// =================================================================================================

/// A per-call `.noErrno()` must beat the scope-level `setReadErrno(true)`
/// default — the opposite priority from `scopeDefaultEnablesErrno` above.
#[test]
fn noErrnoOverridesScopeDefault() -> ()
{
  let errno: Option<i32> = ffi!(|scope| {
    scope.setReadErrno(true); // scope default: capture `errno`.
    let libc: Library = scope.load(LibcPath)?;
    let fd: i32 =
      libc.call(OpenSymbolName)
        .arg(c"/no/such/chillffi/noErrno/path")
        .arg::<i32>(0 /* O_RDONLY */)
        .noErrno() // per-call override should win over the scope default.
        .result()?;
    assert_eq!(fd, -1);
    Ok(Scope::lastErrno())
  }).expect("noErrno override test failed");

  assert_eq!(errno, None, "noErrno() should have suppressed errno capture entirely");
}

// =================================================================================================
