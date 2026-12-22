use crate::ffi;
use crate::ffi::allocatedMemory::AllocatedMemory;
use crate::ffi::library::getRegistry;
use crate::ffi::scope::Scope;
use crate::platform::{platformExt, LibcPath, LibmPath, OpenSymbolName, SprintfLibPath, SprintfSymbolName};
// ===============================================================================================

/// Checks that `.errno()` makes a failed call's `errno` observable via
/// `Scope::lastErrno()` — `open()` on a path that can't exist sets `ENOENT`.
#[test]
fn errnoCapturedWhenRequested() -> ()
{
  let errno: Option<i32> = ffi!(|scope| {
    let libc: Library = scope.load(LibcPath)?;
    let fd: i32 =
      libc.call(OpenSymbolName)
        .arg(c"/no/such/chillffi/test/path")
        .arg::<i32>(0 /* O_RDONLY */)
        .errno()
        .result()?;
    assert_eq!(fd, -1, "open() on a nonexistent path should fail");
    Ok(Scope::lastErrno())
  }).expect("errno capture test failed");

  assert_eq!(errno, Some(libc::ENOENT));
}

/// Checks that without `.errno()` (and no scope/global override), `errno` is
/// not captured — `Scope::lastErrno()` stays `None` even after a call that
/// itself set `errno`.
#[test]
fn errnoNoneWhenNotRequested() -> ()
{
  let errno: Option<i32> = ffi!(|scope| {
    let libc: Library = scope.load(LibcPath)?;
    let fd: i32 =
      libc.call(OpenSymbolName)
        .arg(c"/no/such/chillffi/test/path2")
        .arg::<i32>(0)
        .result()?; // no `.errno()`.
    assert_eq!(fd, -1);
    Ok(Scope::lastErrno())
  }).expect("errno-off test failed");

  assert_eq!(errno, None);
}

// ===============================================================================================

/// Checks that `.errno()` captures the OS error via `Scope::lastOsError()`.
#[cfg(windows)]
#[test]
fn osErrorCapturedWhenRequested() -> ()
{
  const ErrorAccessDenied: u32 = 5;

  let osError: Option<u32> = ffi!(|scope| {
    scope.addSearchPath("examples/errno");
    let lib: Library = scope.load(platformExt!("liberrno"))?;
    let result: i32 =
      lib.call("failWithOsError")
        .arg::<u32>(ErrorAccessDenied)
        .errno()
        .result()?;
    assert_eq!(result, -1);
    Ok(Scope::lastOsError())
  }).expect("osError capture test failed");

  assert_eq!(osError, Some(ErrorAccessDenied));
}

/// Checks that without `.errno()`, `Scope::lastOsError()` stays `None`.
#[cfg(windows)]
#[test]
fn osErrorNoneWhenNotRequested() -> ()
{
  let osError: Option<u32> = ffi!(|scope| {
    scope.addSearchPath("examples/errno");
    let lib: Library = scope.load(platformExt!("liberrno"))?;
    let result: i32 =
      lib.call("failWithOsError")
        .arg::<u32>(5)
        .result()?; // no `.errno()`.
    assert_eq!(result, -1);
    Ok(Scope::lastOsError())
  }).expect("osError-off test failed");

  assert_eq!(osError, None);
}

// ===============================================================================================

/// Checks that library is removed from registry when explicitly dropped.
#[test]
fn libraryDrop() -> ()
{
  let id: usize = ffi!(|scope| {
    let libm: Library = scope.load(LibmPath)?;
    let id: usize = libm.id();
    drop(libm);
    Ok(id)
  }).expect("ffi block failed");

  assert!(!getRegistry().read().contains_key(&id));
}

/// Checks that library is removed from registry 
/// when automatically dropped on scope exit.
#[test]
fn libraryAutoDrop() -> ()
{
  let id: usize = ffi!(|scope| {
    let libm: Library = scope.load(LibmPath)?;
    let id: usize = libm.id();
    Ok(id)
  }).expect("ffi block failed");

  assert!(!getRegistry().read().contains_key(&id));
}

/// Checks that library is removed from registry 
/// when unloaded via [`unload()`].
#[test]
fn libraryUnload() -> ()
{
  let id: usize = ffi!(|scope| {
    let libm: Library = scope.load(LibmPath)?;
    let id: usize = libm.id();
    libm.unload()?;
    Ok(id)
  }).expect("ffi block failed");

  assert!(!getRegistry().read().contains_key(&id));
}

/// Checks that [`Library::path`] reports the resolved path a library was
/// loaded through — with no scope/global search path registered, a bare
/// name resolves to itself.
#[test]
fn path() -> ()
{
  let path: String = ffi!(|scope| {
    let libm: Library = scope.load(LibmPath)?;
    Ok(libm.path().to_string())
  }).expect("ffi block failed");

  assert_eq!(path, LibmPath);
}

// ===============================================================================================

/// `scope.load` never touches the filesystem — resolution is lazy, and
/// `dlopen` only happens inside the `Zygote clone` on the first real call. Checks
/// that a bad path is reported there, as [`FFIError::LibraryLoadFailed`].
#[test]
fn libraryLoadFailed() -> ()
{
  use crate::ffi::errors::FFIError;

  let err: FFIError = ffi!(|scope| {
    let bogus: Library = scope.load(platformExt!("libChillffiDoesNotExist9000"))?;
    bogus.call("whatever").void()
  }).expect_err("loading a nonexistent library should fail");

  assert!(matches!(err, FFIError::LibraryLoadFailed{ .. }), "unexpected error: {err:?}");
}

/// The library itself loads fine — it's the symbol lookup inside it that
/// fails, reported as [`FFIError::SymbolNotFound`].
#[test]
fn symbolNotFound() -> ()
{
  use crate::ffi::errors::FFIError;

  let err: FFIError = ffi!(|scope| {
    let libm: Library = scope.load(LibmPath)?;
    libm.call("thisSymbolDoesNotExistAnywhere").void()
  }).expect_err("calling a missing symbol should fail");

  assert!(matches!(err, FFIError::SymbolNotFound{ .. }), "unexpected error: {err:?}");
}

// ===============================================================================================

/// Checks calling the sqrt function from the libm library.
#[test]
fn sqrt() -> ()
{
  let result: f64 = ffi!(|scope| {
    let libm: Library = scope.load(LibmPath)?;
    libm.call("sqrt").arg::<f64>(4.0).result()
  }).expect("FFI call failed");

  assert!((result - 2.0).abs() < f64::EPSILON);
}

/// Checks calling the abs function from the libm library.
#[test]
fn abs() -> ()
{
  let result: i32 = ffi!(|scope| {
    let libm: Library = scope.load(LibmPath)?;
    libm.call("abs").arg::<i32>(-5).result()
  }).expect("FFI call failed");

  assert_eq!(result, 5);
}

// ===============================================================================================

/// End-to-end variadic call: `sprintf(char *str, const char *format, ...)`
/// — two fixed arguments followed by variadic ones, with the formatted
/// string read back out of the `Zygote clone` memory.
#[test]
fn variadicSprintf() -> ()
{
  let text: String = ffi!(|scope| {
    let libc: Library = scope.load(SprintfLibPath)?;
    let mem: AllocatedMemory = scope.alloc(64)?;

    let written: i32 = libc.call(SprintfSymbolName)
      .arg(mem.asPointer()) // char *str       — fixed 1
      .arg(c"Hello %s %d!") // const char *fmt — fixed 2
      .variadic()           // ← everything after this is variadic
      .arg(c"world")        // %s
      .arg::<i32>(42)       // %d
      .result()?;

    assert_eq!(written, 15, "sprintf should report 15 written chars");

    // `mem.read()` returns the whole allocation (`64 bytes`), including
    // uninitialized junk after the trailing `NUL`. Use `sprintf`'s return
    // value as the exact length of the formatted C string.
    let bytes: Vec<u8> = mem.read()?;
    let text: String = String::from_utf8(bytes[..written as usize].to_vec())
      .expect("sprintf output must be valid UTF-8");

    Ok(text)
  }).expect("variadic sprintf failed");

  assert_eq!(text, "Hello world 42!");
}

/// `.variadic()` before any fixed argument is rejected: `libffi`'s
/// `ffi_prep_cif_var` requires at least one fixed argument
/// (`nfixedargs >= 1`).
#[test]
fn variadicWithoutFixedArgsFails() -> ()
{
  use crate::ffi::errors::FFIError;

  let err: FFIError = ffi!(|scope| {
    let libc: Library = scope.load(SprintfLibPath)?;
    libc.call(SprintfSymbolName)
      .variadic() // no fixed arguments before this
      .arg(c"hello")
      .result::<i32>()
  }).expect_err("a variadic call without fixed arguments should fail");

  assert!(matches!(err, FFIError::BadArgument(_)), "unexpected error: {err:?}");
}

// ===============================================================================================

/// Checks repeated calls inside a single [`ffi!`] - uses cached `dlopen`.
#[test]
fn multipleCallsInSingleLibrary() -> ()
{
  let results: Vec<f64> = ffi!(|scope| {
    let mut outputs: Vec<f64> = Vec::with_capacity(10);
    let libm: Library = scope.load(LibmPath)?;

    // 10 consecutive calls with a single loaded library
    for i in 1..=10 
    {
      let input: f64 = (i * i) as f64;
      let res: f64 = libm.call("sqrt").arg(input).result()?;
      outputs.push(res);
    }

    Ok(outputs)
  }).expect("Batch FFI call failed");

  assert_eq!(results.len(), 10);

  for (i, val) in results.into_iter().enumerate()
  {
    let expected: f64 = (i + 1) as f64;
    assert!((val - expected).abs() < f64::EPSILON, "Expected {}, got {}", expected, val);
  }
}

// ===============================================================================================
