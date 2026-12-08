use crate::ffi;
use crate::ffi::allocatedMemory::AllocatedMemory;
use crate::platform::{LibcPath, TimeLibPath, TimeSymbolName};
use bytemuck::{Pod, Zeroable};
// ===============================================================================================

/// Reading memory via [`AllocatedMemory::read`].
#[test]
fn read() -> ()
{
  let bytes: Vec<u8> = ffi!(|scope| {
    let mem: AllocatedMemory = scope.alloc(8)?;

    let libc: Library = scope.load(LibcPath)?;
    // `void *memset(void *s, int c, size_t n)` — fills `8 bytes` with `0xAB`.
    libc.call("memset")
      .arg(mem.asPointer())
      .arg::<i32>(0xAB)
      .arg::<usize>(8)
      .void()?;
    
    mem.read()
  }).expect("alloc/readMemory/free roundtrip failed");

  assert_eq!(bytes, vec![0xABu8; 8]);
}

/// Writing memory via [`AllocatedMemory::write`].
#[test]
fn write() -> ()
{
  let len: usize = ffi!(|scope| {
    let mem: AllocatedMemory = scope.alloc(32)?;

    mem.write(c"hello")?;

    let libc: Library = scope.load(LibcPath)?;
    let result: usize = libc.call("strlen").arg(mem.asPointer()).result()?;

    Ok(result)
  }).expect("AllocatedMemory::write failed");

  assert!(matches!(len, 5));
}

// ===============================================================================================

/// A simple C-like struct for `readStruct`/`writeStruct`.
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable, Debug, PartialEq)]
struct TestStruct
{
  a: i64,
  b: i64
}

/// `readStruct` and `writeStruct` roundtrip.
#[test]
fn readWriteStruct() -> ()
{
  let (original, read): (TestStruct, TestStruct) = ffi!(|scope| {
    let mem: AllocatedMemory = scope.alloc(size_of::<TestStruct>())?;

    let original: TestStruct = TestStruct { a: 42, b: 0x123456789ABCDEF0i64 };

    mem.writeStruct(&original)?;

    let read: TestStruct = mem.readStruct::<TestStruct>()?;

    Ok((original, read))
  }).expect("writeStruct/readStruct roundtrip failed");

  assert_eq!(original, read, "readStruct should return what was written");
}

/// Only `memset`, without a subsequent read.
#[test]
fn memsetOnly() -> ()
{
  ffi!(|scope| {
  let mem: AllocatedMemory = scope.alloc(16)?;
  let libc: Library = scope.load(LibcPath)?;
  libc.call("memset")
    .arg(mem.asPointer())
    .arg::<i32>(0xFF)
    .arg::<usize>(16)
    .void()?;
  Ok(())
}).expect("memset-only failed");
}

/// `readStruct` from a `memset`-filled buffer.
#[test]
fn readStructFromMemset() -> ()
{
  let result: TestStruct = ffi!(|scope| {
    let mem: AllocatedMemory = scope.alloc(size_of::<TestStruct>())?;

    // Use `memset` to fill with a known pattern first
    let libc: Library = scope.load(LibcPath)?;
    libc.call("memset")
      .arg(mem.asPointer())
      .arg::<i32>(0xFF)
      .arg::<usize>(size_of::<TestStruct>())
      .void()?;

    mem.readStruct::<TestStruct>()
  }).expect("readStruct from memset failed");

  assert_eq!(result.a, 0xFFFFFFFFFFFFFFFFu64 as i64, "i64 should be 0xFFFFFFFFFFFFFFFF");
  assert_eq!(result.b, 0xFFFFFFFFFFFFFFFFu64 as i64, "i64 should be 0xFFFFFFFFFFFFFFFF");
}

/// `readStruct` via an FFI call into the OS wall clock: `clock_gettime` on
/// Unix, `GetSystemTimeAsFileTime` on Windows — different layout, same `readStruct`.
#[test]
fn readStructFromFFI() -> ()
{
  #[cfg(unix)]
  #[repr(C)]
  #[derive(Copy, Clone, Pod, Zeroable, Debug)]
  struct Clock { secs: i64, nanos: i64 }

  #[cfg(windows)]
  #[repr(C)]
  #[derive(Copy, Clone, Pod, Zeroable, Debug)]
  struct Clock { ticks: u64 }

  let clock: Clock = ffi!(|scope| {
    let clockLib: Library = scope.load(TimeLibPath)?;
    let mem: AllocatedMemory = scope.alloc(size_of::<Clock>())?;

    #[cfg(unix)]
    clockLib.call(TimeSymbolName)
      .arg::<i32>(0) // CLOCK_REALTIME
      .arg(mem.asPointer())
      .void()?;

    #[cfg(windows)]
    clockLib.call(TimeSymbolName)
      .arg(mem.asPointer())
      .void()?;

    mem.readStruct::<Clock>()
  }).expect("readStruct from the system clock failed");

  #[cfg(unix)]
  {
    assert!(clock.secs > 0, "seconds should be positive, got {}", clock.secs);
    assert!(
      clock.nanos >= 0 && clock.nanos < 1_000_000_000,
      "nanos should be in [0, 1e9), got {}", clock.nanos
    );
  }

  #[cfg(windows)]
  assert!(
    clock.ticks > crate::platform::FileTimeUnixEpoch,
    "FILETIME should be past the Unix epoch, got {}", clock.ticks
  );
}

// ===============================================================================================

/// [`AllocatedMemory::readStruct`] must refuse a buffer smaller than
/// `size_of::<T>()`, not silently read past the allocation.
#[test]
fn readStructBufferTooSmall() -> ()
{
  use crate::ffi::errors::FFIError;

  let err: FFIError = ffi!(|scope| {
    // `TestStruct` is `16 bytes`; this buffer is only 4.
    let mem: AllocatedMemory = scope.alloc(4)?;
    Ok(mem.readStruct::<TestStruct>())
  }).expect("ffi block failed")
    .expect_err("readStruct into an undersized buffer should fail");

  assert!(matches!(err, FFIError::Other(_)), "unexpected error: {err:?}");
}

/// Write-side mirror: [`AllocatedMemory::writeStruct`] must refuse to
/// write a `T` bigger than the buffer it was allocated with.
#[test]
fn writeStructBufferTooSmall() -> ()
{
  use crate::ffi::errors::FFIError;

  let err: FFIError = ffi!(|scope| {
    let mem: AllocatedMemory = scope.alloc(4)?;
    let value: TestStruct = TestStruct { a: 1, b: 2 };
    Ok(mem.writeStruct(&value))
  }).expect("ffi block failed")
    .expect_err("writeStruct into an undersized buffer should fail");

  assert!(matches!(err, FFIError::Other(_)), "unexpected error: {err:?}");
}

// ===============================================================================================
