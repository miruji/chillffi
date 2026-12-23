use crate::ffi::allocatedMemory::AllocatedMemory;
use crate::ffi::errors::FFIError;
use crate::ffi::library::Library;
use crate::ffi::scope::FFIScope;
use crate::ffi::scope::Scope;
use crate::platform::{LibcPath, LibmPath};
// =================================================================================================

/// Verify that a single [`FFIScope`] can be reused across multiple FFI operations.
///
/// All operations use the same `Zygote clone` and scope. The test also verifies that
/// [`AllocatedMemory`] and [`Library`] remains tied to the scope lifetime.
#[test]
fn retention() -> ()
{
  // Direct RAII form: hold the scope ourselves and run several ops through it.
  let (r1, r2): (f64, i32) = (|| -> Result<_, FFIError> {
    let ffiScope: FFIScope = FFIScope::enter()?;
    let scope: Scope<'_> = ffiScope.scope();

    // 1. load `libm`, call `sqrt(9.0)` — shares the same `Zygote clone`.
    let libm: Library = scope.load(LibmPath)?;
    let r1: f64 = libm.call("sqrt").arg::<f64>(9.0).result()?;

    // 2. load `libc`, call `abs(-7)` on the same `Zygote clone`.
    let libc: Library = scope.load(LibcPath)?;
    let _abs: i32 = libc.call("abs").arg::<i32>(-7).result()?;

    // 3. `scope.alloc` + `writeMemory` + `strlen` — `AllocatedMemory<'g>` is
    // bounded by `ffiScope` (via `scope`), proving the 'g lifetime is real.
    let mem: AllocatedMemory = scope.alloc(32)?;
    Scope::writeMemory(mem.address(), c"retained")?;
    let r2: usize = libc.call("strlen").arg(mem.address()).result()?;

    // mem drops here, sends Free, fine.
    Ok((r1, r2 as i32))
  })().expect("FFIScope flow failed");

  //
  assert!((r1 - 3.0).abs() < f64::EPSILON, "sqrt(9) != 3, got {}", r1);
  assert_eq!(r2, 8, "strlen(\"retained\") != 8, got {}", r2);
}

// =================================================================================================
