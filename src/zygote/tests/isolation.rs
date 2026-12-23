use crate::ffi;
use crate::ffi::errors::FFIError;
use crate::platform::{platformExt, LibmPath};
// =================================================================================================

/// The headline guarantee of this crate: a real `SIGSEGV` inside an
/// isolated `Zygote clone` must surface as `Err`, never take down the process
/// running this test. Uses `examples/isolation/crash.c`, built by
/// `build.rs` for every `cargo build`/`cargo test`, not just `cargo run
/// --example isolation`.
#[test]
fn segfault() -> ()
{
  let result: Result<(), FFIError> = ffi!(|scope| {
    scope.addSearchPath("examples/isolation");
    let lib: Library = scope.load(platformExt!("libcrash"))?;
    lib.call("triggerSegfault").void()
  });

  let err: FFIError =
    result.expect_err("a segfaulting `Zygote clone` must not report success");
  assert!(
    matches!(err, FFIError::ZygoteCommunicationFailed(_)),
    "unexpected error: {err:?}"
  );
}

/// Same guarantee for `abort()` (`SIGABRT`) — a different signal, same boundary.
#[test]
fn abort() -> ()
{
  let result: Result<(), FFIError> = ffi!(|scope| {
    scope.addSearchPath("examples/isolation");
    let lib: Library = scope.load(platformExt!("libcrash"))?;
    lib.call("triggerAbort").void()
  });

  let err: FFIError =
    result.expect_err("an aborting `Zygote clone` must not report success");
  assert!(
    matches!(err, FFIError::ZygoteCommunicationFailed(_)),
    "unexpected error: {err:?}"
  );
}

/// A crashed `Zygote clone` must not affect the `Main zygote`: a completely
/// unrelated `ffi!` block right after still succeeds. Each `ffi!` forks
/// its own fresh `Zygote clone` from the always-alive `Main zygote` — a crashed
/// `Zygote clone` never touches the `Main zygote` itself, so this needs no
/// supervisor-restart delay to be meaningful.
#[test]
fn survivesAfterCrash() -> ()
{
  let crashed: Result<(), FFIError> = ffi!(|scope| {
    scope.addSearchPath("examples/isolation");
    let lib: Library = scope.load(platformExt!("libcrash"))?;
    lib.call("triggerAbort").void()
  });
  assert!(crashed.is_err(), "sanity check: the setup call should have crashed");

  let result: f64 = ffi!(|scope| {
    let libm: Library = scope.load(LibmPath)?;
    libm.call("sqrt").arg::<f64>(16.0).result()
  })
  .expect("runtime should survive a crashed `Zygote clone`");

  assert!((result - 4.0).abs() < f64::EPSILON);
}

// =================================================================================================
