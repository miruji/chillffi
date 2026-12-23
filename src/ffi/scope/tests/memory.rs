use crate::ffi;
use crate::ffi::allocatedMemory::AllocatedMemory;
use crate::ffi::errors::FFIError;
use crate::ffi::scope::Scope;
use crate::ffi::types::primitive::Pointer;
use crate::platform::LibcPath;
// =================================================================================================

/// Checks explicit memory release via [`Scope::free`].
#[test]
fn free() -> ()
{
  ffi!(|scope| {
    let libc: Library = scope.load(LibcPath)?;
    let ptr: Pointer = libc.call("malloc").arg::<usize>(16).result()?;

    Scope::free(ptr)?;
    Ok(())
  }).expect("Scope::free failed");
}

/// Checks reading memory allocated by C via [`Scope::readMemory`].
#[test]
fn readMemory() -> ()
{
  let bytes: Vec<u8> = ffi!(|scope| {
    let libc: Library = scope.load(LibcPath)?;
    let ptr: Pointer = libc.call("malloc").arg::<usize>(8).result()?;

    libc.call("memset")
      .arg(ptr)
      .arg::<i32>(0xAB)
      .arg::<usize>(8)
      .void()?;

    let readBytes: Vec<u8> = Scope::readMemory(ptr, 8)?;

    Scope::free(ptr)?;
    Ok(readBytes)
  }).expect("Scope::readMemory failed");

  assert_eq!(bytes, vec![0xABu8; 8]);
}

/// Checks writing memory via [`Scope::writeMemory`] and reading it back through C.
#[test]
fn writeMemory() -> ()
{
  let len: usize = ffi!(|scope| {
    let libc: Library = scope.load(LibcPath)?;
    let ptr: Pointer = libc.call("malloc").arg::<usize>(32).result()?;

    Scope::writeMemory(ptr, c"hello")?;

    let result: usize = libc.call("strlen").arg(ptr).result()?;

    Scope::free(ptr)?;
    Ok(result)
  }).expect("Scope::writeMemory failed");

  assert!(matches!(len, 5));
}

// =================================================================================================

/// Checks that [`Scope::allocAligned`] allocates memory with the requested alignment.
#[test]
fn allocAligned() -> ()
{
  ffi!(|scope| {
    // `16-byte` alignment (typical for `SSE`).
    let mem16: AllocatedMemory = scope.allocAligned(64, 16)?;
    assert_eq!(mem16.address() % 16, 0, "16-byte alignment not met");

    // `32-byte` alignment (typical for `AVX`).
    let mem32: AllocatedMemory = scope.allocAligned(64, 32)?;
    assert_eq!(mem32.address() % 32, 0, "32-byte alignment not met");

    // `64-byte` alignment (typical for cache lines or `AVX-512`).
    let mem64: AllocatedMemory = scope.allocAligned(64, 64)?;
    assert_eq!(mem64.address() % 64, 0, "64-byte alignment not met");

    Ok(())
  }).expect("allocAligned failed");
}

// =================================================================================================

/// Below `sizeof(void*)` (`8` on `x86_64`), an odd alignment is silently
/// bumped up to the minimum rather than rejected — so this must pick an
/// alignment above that floor to actually exercise the `not a power of 2`
/// rejection in `AllocAligned`'s handler.
#[test]
fn allocAlignedRejectsNonPowerOfTwoAlignment() -> ()
{
  let err: FFIError = ffi!(|scope| {
    let _mem: AllocatedMemory = scope.allocAligned(64, 24 /* >= 8, not a power of 2 */)?;
    Ok(())
  }).expect_err("a non-power-of-2 alignment above the minimum should be rejected");

  assert!(matches!(err, FFIError::Other(_)), "unexpected error: {err:?}");
}

// =================================================================================================
