use crate::ffi::errors::FFIError;
use crate::ffi::library::sendRawRequest;
use crate::ffi::types::primitive::{FfiArg, Pointer};
use crate::ffi::types::Value;
use crate::platform::ipc::FFIRequest;
use bytemuck::{Pod, Zeroable};
use std::marker::PhantomData;
// =================================================================================================

/// `AllocatedMemory` itself is needed when allocating memory on the Rust side;
/// It is an RAII wrapper over memory allocated on the heap of the `Zygote clone`
/// via [`Scope::alloc`](crate::ffi::scope::Scope::alloc); Automatically sends
/// a `Free` request when going out of scope (`Drop`).
///
/// Important: [`Scope`](crate::ffi::scope::Scope) has its own functions for working with memory -
/// they are also needed, but only when the memory region was not created by us.
///
/// To work with raw addresses allocated by the C side (for example, `strdup`),
/// use [`Scope::free`](crate::ffi::scope::Scope::free),
/// [`Scope::readMemory`](crate::ffi::scope::Scope::readMemory) and
/// [`Scope::writeMemory`](crate::ffi::scope::Scope::writeMemory) directly.
///
/// `'g` is the lifetime of the [`crate::ffi!`] block in which it was created.
/// Until it is `'static` — the value physically cannot be returned from [`crate::ffi!`] outside.
pub struct AllocatedMemory<'g>
{
  /// Raw address of the allocated memory block in the `Zygote clone` heap.
  address: usize,

  /// Size of the allocated memory block in bytes.
  length: usize,

  /// Phantom lifetime marker tying the allocation to the [`crate::ffi!`] scope.
  _scope: PhantomData<&'g ()>
}

impl<'g> AllocatedMemory<'g>
{
  /// Creates a new wrapper for a raw `Zygote clone` allocation.
  pub(in crate::ffi) const fn new(address: usize, length: usize) -> Self
  {
    Self {
      address,
      length,
      _scope: PhantomData
    }
  }

  /// Returns the raw memory address of the allocation.
  pub const fn address(&self) -> usize
  {
    self.address
  }
  /// Returns the size of the allocated memory block in bytes.
  pub const fn length(&self) -> usize
  {
    self.length
  }

  /// Wraps the address into a [`Pointer`] for FFI calls.
  pub const fn asPointer(&self) -> Pointer
  {
    Pointer(self.address)
  }

  /// Reads the entire allocated memory block from the `Zygote clone` as raw bytes.
  pub fn read(&self) -> Result<Vec<u8>, FFIError>
  {
    let val: Value = sendRawRequest(
      FFIRequest::ReadMemory {
        pointer: self.address,
        length: self.length
      }
    )?;
    val.try_into()
  }

  /// Writes a value into the allocated memory block in the `Zygote clone`.
  pub fn write(&self, value: impl FfiArg) -> Result<(), FFIError>
  {
    sendRawRequest(
      FFIRequest::WriteMemory {
        pointer: self.address,
        value: value.intoFfiValue().0
      }
    )?;
    Ok(())
  }

  // =================================================================================================

  /// Reads the allocated memory as a statically-typed C struct `T`.
  ///
  /// `T` must be `#[repr(C)]` and implement [`Pod`] (plain old data) from `bytemuck`.
  /// The `Pod` bound is checked at compile time — if `T` has padding or non-POD fields,
  /// the code will simply refuse to compile instead of silently reading garbage.
  ///
  /// This eliminates all manual byte parsing: the struct's size and field layout are
  /// guaranteed correct by the type system rather than by manually calculated offsets.
  pub fn readStruct<T: Pod + Zeroable>(&self) -> Result<T, FFIError>
  {
    let expectedSize: usize = size_of::<T>();
    if self.length < expectedSize {
      return Err(FFIError::Other(format!(
        "readStruct: buffer is {} bytes, but T is {} bytes",
        self.length, expectedSize
      )));
    }

    // Read only the bytes `T` needs from the `Zygote clone` memory — not the whole block,
    // which may be much larger than `T`.
    let bytes: Vec<u8> = sendRawRequest(
      FFIRequest::ReadMemory {
        pointer: self.address,
        length: expectedSize
      }
    )?.try_into()?;
    if bytes.len() < expectedSize {
      return Err(FFIError::Other(format!(
        "readStruct: received {} bytes, expected at least {}",
        bytes.len(), expectedSize
      )));
    }

    // `pod_read_unaligned` reads `T` by value from raw bytes.
    //
    // Safety is enforced at compile time by `T`:
    //
    // `Pod` (which guarantees no padding, no uninit, no `Drop`, no invalid bit patterns).
    //
    // If `T` has padding, `derive(Pod)` would fail and this wouldn't compile.
    //
    Ok(bytemuck::pod_read_unaligned::<T>(&bytes[..expectedSize]))
  }

  /// Writes a statically-typed C struct `T` into the allocated memory buffer.
  ///
  /// `T` must be `#[repr(C)]` and implement [`Pod`] from `bytemuck`.
  ///
  /// The entire struct is serialized to bytes and written to the `Zygote clone`'s memory.
  pub fn writeStruct<T: Pod + Zeroable>(&self, value: &T) -> Result<(), FFIError>
  {
    let expectedSize: usize = size_of::<T>();
    if self.length < expectedSize {
      return Err(FFIError::Other(format!(
        "writeStruct: buffer is {} bytes, but T is {} bytes",
        self.length, expectedSize
      )));
    }

    // Convert struct to bytes using `bytemuck`.
    let bytes: &[u8] = bytemuck::bytes_of(value);

    sendRawRequest(FFIRequest::WriteMemory {
      pointer: self.address,
      value: Value::RawString(bytes.to_vec())
    })?;
    Ok(())
  }
}

impl<'g> Drop for AllocatedMemory<'g>
{
  /// Automatically frees the allocated memory in the `Zygote clone` on scope exit.
  fn drop(&mut self) -> ()
  {
    if self.address != 0 {
      let _ = sendRawRequest(FFIRequest::Free { pointer: self.address });
    }
  }
}

// =================================================================================================
