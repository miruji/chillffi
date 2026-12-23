use crate::callback;
use crate::ffi;
use crate::ffi::allocatedMemory::AllocatedMemory;
use crate::ffi::errors::FFIError;
use crate::ffi::library::Library;
use crate::ffi::scope::Scope;
use crate::ffi::types::primitive::{Arg, Callback, Pointer};
use crate::platform::{LibcPath, SignalNumber};
// =================================================================================================

/// Helper for the `callPointer` tests: installs a `signal()` handler, calls it
/// through the given address, and returns the value the handler wrote.
fn callThroughSignalHandler<F: FnOnce(Pointer) -> Result<(), FFIError>>(
  scope: &Scope<'_>,
  call: F
) -> Result<i32, FFIError>
{
  let libc: Library = scope.load(LibcPath)?;
  let mem: AllocatedMemory = scope.alloc(4)?;
  let addr: usize = mem.address();

  // A `void (*)(int)` handler — the exact shape `signal()` installs and
  // returns, so its address can be recovered without ever calling `dlsym`.
  let handler: Callback = callback!(*scope, |signum: i32| -> () {
    unsafe{ *(addr as *mut i32) = signum; }
  });

  libc.call("signal").arg::<i32>(SignalNumber).arg(handler).void()?;
  let old: Pointer = libc.call("signal").arg::<i32>(SignalNumber).arg(Pointer(0)).result()?;

  call(old)?;

  //
  let read: i32 = i32::from_ne_bytes(mem.read()?.try_into().unwrap());
  Ok(read)
}

// =================================================================================================

/// Checks that `callPointer` calls the handler — `signal()` both takes and
/// returns a `void (*)(int)` handler, which is the only practical way to get a
/// real, known-good raw pointer without exposing `dlsym` on the public API.
#[test]
fn callPointerRoundtrip() -> ()
{
  let firstRead: i32 = ffi!(|scope| {
    let firstRead: i32 = callThroughSignalHandler(&scope, |old: Pointer| {
      // `callPointer`: call the raw address directly.
      let _: () = scope.callPointer(old, vec![Arg::from(11i32)])?;
      Ok(())
    })?;
    assert_eq!(firstRead, 11);

    Ok(firstRead)
  }).expect("`callPointer` roundtrip failed");

  //
  assert_eq!(firstRead, 11);
}

// =================================================================================================

/// Checks that `callvPointer` calls the handler — `signal()` both takes and
/// returns a `void (*)(int)` handler, which is the only practical way to get a
/// real, known-good raw pointer without exposing `dlsym` on the public API.
#[test]
fn callvPointerRoundtrip() -> ()
{
  let firstRead: i32 = ffi!(|scope| {
    let firstRead: i32 = callThroughSignalHandler(&scope, |old: Pointer| {
      // `callvPointer`: call the raw address directly.
      scope.callvPointer(old, vec![Arg::from(11i32)])?;
      Ok(())
    })?;
    assert_eq!(firstRead, 11);

    Ok(firstRead)
  }).expect("`callvPointer` roundtrip failed");

  //
  assert_eq!(firstRead, 11);
}

// =================================================================================================

/// Checks that `callPointerErrno` calls the handler — `signal()` both takes and
/// returns a `void (*)(int)` handler, which is the only practical way to get a
/// real, known-good raw pointer without exposing `dlsym` on the public API.
#[test]
fn callPointerErrnoRoundtrip() -> ()
{
  let secondRead: i32 = ffi!(|scope| {
    let secondRead: i32 = callThroughSignalHandler(&scope, |old: Pointer| {
      // `callPointerErrno`: same address, forcing `errno` capture even though
      // this particular handler never touches `errno` — proves the flag
      // alone doesn't break an otherwise-normal call.
      let _: () = scope.callPointerErrno(old, vec![Arg::from(22i32)])?;
      Ok(())
    })?;
    assert_eq!(secondRead, 22);

    Ok(secondRead)
  }).expect("`callPointerErrno` roundtrip failed");

  //
  assert_eq!(secondRead, 22);
}

// =================================================================================================
