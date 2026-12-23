use crate::ffi;
use crate::ffi::allocatedMemory::AllocatedMemory;
use crate::ffi::errors::FFIError;
use crate::ffi::scope::Scope;
use crate::ffi::types::primitive::{Arg, DynamicList};
use crate::ffi::types::Type;
// =================================================================================================

/// Checks that [`Scope::allocStruct`] resolves the correct ABI-aware byte
/// size for a shape mixing a `4-byte` field with an `8-byte` pointer field —
/// on `x86_64` that's `16 bytes` (4 + 4 padding + 8), not the naively summed `12`.
#[test]
fn allocStructResolvesLayoutSize() -> ()
{
  let length: usize = ffi!(|scope| {
    let mem: AllocatedMemory = scope.allocStruct(&[Type::I32, Type::Pointer])?;
    Ok(mem.length())
  }).expect("Scope::allocStruct failed");

  assert_eq!(length, 16);
}

/// Round-trips a struct entirely on the Rust side — [`Scope::allocStruct`]
/// sizes it, [`Scope::writeDynamicStruct`] fills it in from plain Rust
/// values (via `Arg`, never naming the crate-private `Value`), and
/// [`Scope::readDynamicStruct`] reads it back.
#[test]
fn writeThenReadDynamicStruct() -> ()
{
  let shape: Vec<Type> = vec![Type::I32, Type::I64];

  let (a, b): (i32, i64) = ffi!(|scope| {
    let mem: AllocatedMemory = scope.allocStruct(&shape)?;

    Scope::writeDynamicStruct(mem.address(), &shape, vec![
      Arg::from(7i32),
      Arg::from(9_000_000_000i64),
    ])?;

    let fields: DynamicList = Scope::readDynamicStruct(mem.address(), &shape)?;
    Ok((fields.get(0)?, fields.get(1)?))
  }).expect("writeDynamicStruct/readDynamicStruct roundtrip failed");

  assert_eq!((a, b), (7, 9_000_000_000));
}

// =================================================================================================

/// Reading past the number of fields a shape actually describes must
/// fail, not read adjacent memory or panic.
#[test]
fn dynamicListGetOutOfBoundsErrs() -> ()
{
  let err: FFIError = ffi!(|scope| {
    let mem: AllocatedMemory = scope.allocStruct(&[Type::I32])?;
    let fields: DynamicList = Scope::readDynamicStruct(mem.address(), &[Type::I32])?;
    Ok(fields.get::<i64>(5)) // only field `0` exists.
  }).expect("ffi block failed")
    .expect_err("reading an out-of-bounds field index should fail");

  assert!(matches!(err, FFIError::Other(_)), "unexpected error: {err:?}");
}

// =================================================================================================
