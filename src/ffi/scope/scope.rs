use self::internal::ScopeGuard;
use crate::errnoPolicy::globalReadErrno;
use crate::ffi::allocatedMemory::AllocatedMemory;
use crate::ffi::errors::FFIError;
use crate::ffi::library::{nextLibraryId, registerLibrary, sendRawRequest, Library};
use crate::ffi::types::primitive::Callback;
use crate::ffi::types::primitive::DynamicList;
use crate::ffi::types::primitive::{Arg, FfiArg, FfiPrimitive};
use crate::ffi::types::{Type, Value};
use crate::pathResolver::{resolveGlobal, PathResolver};
use crate::platform::ipc::FFIRequest;
use crate::zygote::{ClonedZygote, ZygoteGuard};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
// =================================================================================================

/// Heavy stack or arena for temporary allocations within an [`crate::ffi!`] `scope`.
pub struct HeavyStack
{
  /// Local path resolver for the current `scope`.
  pathResolver: Option<PathResolver>,
  
  /// `Scope`-level override for `errno` capture — see [`Scope::setReadErrno`].
  /// `None` means no `scope` override, fall through to the global default.
  readErrno: Option<bool>
}

// =================================================================================================

/// Internal machinery of the `scope` — not part of the public API.
pub mod internal
{
  use super::HeavyStack;
  use std::cell::UnsafeCell;

  /// Owner of [`HeavyStack`]. Created by the [`crate::ffi!`] macro once per block (only if
  /// the user requested `Scope`), lives and dies strictly with this block.
  ///
  /// Is not published directly — access only through [`Scope<'g>`](super::Scope).
  #[doc(hidden)]
  pub struct ScopeGuard
  {
    /// Lazily initialized internal state of the scope.
    pub(crate) inner: UnsafeCell< Option<HeavyStack> >
  }

  impl ScopeGuard
  {
    #[doc(hidden)]
    #[inline(always)]
    pub const fn new() -> Self
    {
      Self {
        inner: UnsafeCell::new(None)
      }
    }

    /// Creates a [`Scope`](super::Scope) handle that borrows this guard.
    #[doc(hidden)]
    #[inline(always)]
    pub fn scope(&self) -> super::Scope<'_>
    {
      super::Scope::new(self)
    }
  }
}

thread_local!{
  /// Thread-local stack tracking active `ScopeGuard` pointers for the current thread.
  static ScopeStack: RefCell<Vec<*const ScopeGuard>> = const { RefCell::new(Vec::new()) };
}

/// Reads the innermost active `scope`'s `errno`-capture override, if any was set
/// via [`Scope::setReadErrno`]. `None` if there's no active `scope`, or none
/// was set — same peek the `thread-local` stack shape as `resolveGlobal`,
/// just scoped instead of global, and without needing a live `Scope<'g>` handle
/// (used by [`crate::ffi::library::resolveReadErrno`] from `CallBuilder`, which
/// only has a `Library<'g>`, not the `Scope<'g>` that created it).
pub(in crate::ffi) fn currentScopeReadErrno() -> Option<bool>
{
  ScopeStack.with(|stack| {
    let guardPtr: *const ScopeGuard = *stack.borrow().last()?;
    // Safety: a pointer is only ever on `ScopeStack` while its `ScopeGuard` is
    // alive — pushed in `Scope::new`, popped in `Scope::drop` before the guard
    // itself can go out of scope.
    let slot: &Option<HeavyStack> = unsafe{ &*(*guardPtr).inner.get() };
    slot.as_ref()?.readErrno
  })
}

// =================================================================================================

/// A handle to the internal `ScopeGuard` of the current [`crate::ffi!`]-block — borrows it for 'g.
///
/// That is precisely why [`AllocatedMemory<'g>`] and [`Library<'g>`] cannot leave
/// the block: the internal `ScopeGuard`, which they borrow, is dropped at the boundary of the
/// block, and this is checked by the compiler.
pub struct Scope<'g>
{
  guard: &'g ScopeGuard
}

impl<'g> Scope<'g>
{
  // ===============================================================================================

  /// Internal constructor: `Scope` is obtained via [`FFIScope::scope`]
  /// or [`crate::ffi!`] macro.
  #[inline(always)]
  pub(crate) fn new(guard: &'g ScopeGuard) -> Self
  {
    ScopeStack.with(|s| s.borrow_mut().push(guard as *const ScopeGuard));
    Self { guard }
  }

  // ===============================================================================================

  /// Adds a directory to the local search path of the scope.
  pub fn addSearchPath(&self, path: impl Into<PathBuf>) -> ()
  {
    let slot: &mut Option<HeavyStack> = unsafe{ &mut *self.guard.inner.get() };
    slot.get_or_insert_with(|| HeavyStack{ pathResolver: None, readErrno: None })
      .pathResolver.get_or_insert_with(PathResolver::default)
      .addPath(path);
  }

  // ===============================================================================================

  /// Overrides `errno` capture for every call made through this `scope`.
  ///
  /// When enabled, the `errno` left by the call is read inside the `Zygote clone` right
  /// after it returns, and becomes available via [`Scope::lastErrno`].
  /// On Windows the same capture also records `GetLastError`
  /// (`Scope::lastOsError` — that method is not part of the Unix build).
  /// Calls that did not ask for capture —
  /// and non-call operations — leave it as `None`.
  ///
  /// A per-call override (`.errno()`/`.noErrno()`) still takes priority over
  /// this; this in turn takes priority over the global default set via
  /// [`crate::errnoPolicy::setGlobalReadErrno`].
  pub fn setReadErrno(&self, enabled: bool) -> ()
  {
    let slot: &mut Option<HeavyStack> = unsafe{ &mut *self.guard.inner.get() };
    slot.get_or_insert_with(|| HeavyStack{ pathResolver: None, readErrno: None })
      .readErrno = Some(enabled);
  }

  // ===============================================================================================

  /// Loads a dynamic library and binds the handle to this scope — the same
  /// model as [`Scope::alloc`] / [`AllocatedMemory<'g>`].
  ///
  /// Resolution order: this `scope`'s local search path, then the global search path, 
  /// then the raw path as given.
  pub fn load(&self, libraryPath: &str) -> Result<Library<'g>, FFIError>
  {
    let slot: &Option<HeavyStack> = unsafe{ &*self.guard.inner.get() };
    let resolved: String = slot.as_ref()
      .and_then(|s| s.pathResolver.as_ref())
      .and_then(|r| r.resolve(libraryPath))
      .or_else(|| resolveGlobal(libraryPath))
      .unwrap_or_else(|| libraryPath.to_string());

    let libraryId: usize = nextLibraryId();
    registerLibrary(libraryId, &resolved);
    Ok(Library::new(libraryId, resolved))
  }

  // ===============================================================================================

  /// Allocates `length` bytes in the `Zygote clone`'s heap.
  pub fn alloc(&self, length: usize) -> Result<AllocatedMemory<'g>, FFIError>
  {
    let stack: &mut Option<HeavyStack> = unsafe{ &mut *self.guard.inner.get() };

    // Initialization of the heavy stack happens only on the first call to `alloc()`.
    if stack.is_none() {
      *stack = Some(HeavyStack{
        pathResolver: None,
        readErrno: None
      });
    }

    // Memory allocation through `zygot`.
    match sendRawRequest(FFIRequest::Alloc { length })? {
      Value::Pointer(address) => Ok(AllocatedMemory::new(address, length)),
      _ => Err(FFIError::Other("Alloc did not return a pointer".to_string()))
    }
  }

  /// Allocates enough `Zygote clone` heap memory to hold a dynamically-shaped C
  /// struct with the given field layout. 
  ///
  /// Unlike [`Scope::alloc`], the byte size isn't supplied by the caller 
  /// — there's no Rust type to run `size_of` on for a shape that only
  /// exists as C source, so guessing it by hand is exactly how 
  /// `malloc(sizeof(struct ...))` bugs happen on a new target.
  ///
  /// It's resolved on the `Zygote clone` side instead, by the same
  /// ABI-aware layout math [`Scope::readDynamicStruct`]/
  /// [`Scope::writeDynamicStruct`] already use.
  pub fn allocStruct(&self, fields: &[Type]) -> Result<AllocatedMemory<'g>, FFIError>
  {
    let stack: &mut Option<HeavyStack> = unsafe{ &mut *self.guard.inner.get() };

    if stack.is_none() {
      *stack = Some(HeavyStack{
        pathResolver: None,
        readErrno: None
      });
    }

    match sendRawRequest(FFIRequest::AllocDynamicStruct { fields: fields.to_vec() })? {
      Value::Struct(parts) if parts.len() == 2 => match (&parts[0], &parts[1]) {
        (Value::Pointer(address), Value::Usize(size)) => Ok(AllocatedMemory::new(*address, *size)),
        _ => Err(FFIError::Other("AllocDynamicStruct returned an unexpected shape".to_string()))
      },
      _ => Err(FFIError::Other("AllocDynamicStruct did not return a pointer+size pair".to_string()))
    }
  }

  /// Allocates `length` bytes in the `Zygote clone`'s heap with the specified `alignment`.
  ///
  /// Uses `posix_memalign` under the hood, so `alignment` must be a power of 2
  /// and at least the size of a `void*` (typically `8 bytes` on `64-bit` systems).
  ///
  /// This is essential for SIMD types like `__m128` that require `16/32/64-byte` alignment,
  /// which regular `malloc` (and therefore `alloc`) does not guarantee.
  pub fn allocAligned(&self, length: usize, alignment: usize) -> Result<AllocatedMemory<'g>, FFIError>
  {
    let stack: &mut Option<HeavyStack> = unsafe{ &mut *self.guard.inner.get() };

    // Initialization of the heavy stack happens only on the first call to `alloc()`.
    if stack.is_none() {
      *stack = Some(HeavyStack{
        pathResolver: None,
        readErrno: None
      });
    }

    // Memory allocation through the `Zygote clone` with alignment.
    match sendRawRequest(FFIRequest::AllocAligned { length, alignment })? {
      Value::Pointer(address) => Ok(AllocatedMemory::new(address, length)),
      _ => Err(FFIError::Other("AllocAligned did not return a pointer".to_string()))
    }
  }

  /// Frees memory previously obtained via `alloc` (or a C-side allocator).
  #[inline]
  pub fn free(pointer: impl Into<usize>) -> Result<(), FFIError>
  {
    sendRawRequest(FFIRequest::Free {
      pointer: pointer.into()
    })?;
    Ok(())
  }

  /// Reads `length` bytes at `pointer` from the `Zygote clone`'s memory.
  #[inline]
  pub fn readMemory(pointer: impl Into<usize>, length: usize) -> Result<Vec<u8>, FFIError>
  {
    let value: Value = sendRawRequest(FFIRequest::ReadMemory {
      pointer: pointer.into(),
      length
    })?;
    value.try_into()
  }

  /// Writes data from [`FfiArg`] into the `Zygote clone`'s memory at `pointer`.
  pub fn writeMemory(pointer: impl Into<usize>, value: impl FfiArg) -> Result<(), FFIError>
  {
    sendRawRequest(FFIRequest::WriteMemory {
      pointer: pointer.into(),
      value: value.intoFfiValue().0
    })?;
    Ok(())
  }

  // ===============================================================================================

  /// Reads a dynamically typed C structure from the pointer 
  /// and returns it as a [`DynamicList`].
  pub fn readDynamicStruct(
    pointer: impl Into<usize>,
    fields: &[Type]
  ) -> Result<DynamicList, FFIError>
  {
    match sendRawRequest(FFIRequest::ReadDynamicStruct {
      pointer: pointer.into(),
      fields: fields.to_vec()
    })? {
      Value::Struct(values) => Ok(DynamicList::fromValues(values)),
      other => Err(FFIError::Other(format!(
        "ReadDynamicStruct: expected Value::Struct, got {:?}",
        other
      )))
    }
  }

  /// Writes `values` into a dynamically-typed C struct at `pointer`.
  pub fn writeDynamicStruct(
    pointer: impl Into<usize>,
    fields: &[Type],
    values: Vec<Arg>
  ) -> Result<(), FFIError>
  {
    let values: Vec<Value> = values.into_iter().map(|a: Arg| a.0).collect();
    sendRawRequest(FFIRequest::WriteDynamicStruct {
      pointer: pointer.into(), 
      fields: fields.to_vec(), 
      values
    })?;
    Ok(())
  }

  // ===============================================================================================

  /// Calls a raw function pointer directly — no `dlopen`/`dlsym`, the address
  /// is already known. Typical source: a pointer returned by a previous
  /// call (C ABI functions returning function pointers exist — e.g. `libc`'s
  /// `signal()` both takes and returns one), or read out of a dispatch table
  /// via `readMemory`.
  pub fn callPointer<T: FfiPrimitive>(
    &self,
    pointer: impl Into<usize>,
    args: Vec<Arg>
  ) -> Result<T, FFIError>
  {
    self.callPointerImpl(pointer, args, None)
  }

  /// Fire-and-forget variant of `callPointer` — mirrors
  /// [`CallBuilder::void`](crate::ffi::library::CallBuilder::void).
  #[inline]
  pub fn callvPointer(
    &self,
    pointer: impl Into<usize>,
    args: Vec<Arg>
  ) -> Result<(), FFIError>
  {
    self.callPointer::<()>(pointer, args)
  }

  /// Same as `callPointer`, but forces `errno` capture for this specific call —
  /// no builder to chain `.errno()` onto, since `callPointer` skips `CallBuilder`
  /// entirely. Read it back via [`Scope::lastErrno`].
  #[inline]
  pub fn callPointerErrno<T: FfiPrimitive>(
    &self,
    pointer: impl Into<usize>,
    args: Vec<Arg>
  ) -> Result<T, FFIError>
  {
    self.callPointerImpl(pointer, args, Some(true))
  }

  /// Shared implementation: resolves the effective `readErrno` flag (explicit
  /// override, else `scope`, else global — same order as `CallBuilder::result`)
  /// and sends the request.
  fn callPointerImpl<T: FfiPrimitive>(
    &self,
    pointer: impl Into<usize>,
    args: Vec<Arg>,
    readErrno: Option<bool>
  ) -> Result<T, FFIError>
  {
    let readErrno: bool = readErrno.unwrap_or_else(
      || currentScopeReadErrno().unwrap_or_else(globalReadErrno)
    );
    let args: Vec<Value> = args.into_iter().map(|a: Arg| a.0).collect();
    let raw: Value = sendRawRequest(FFIRequest::CallPointer {
      pointer: pointer.into(),
      args,
      resultType: T::TypeTag,
      readErrno
    })?;
    T::fromFfiValue(Arg(raw))
  }

  /// Returns the `errno` captured by the most recent call on this thread, if
  /// that call's effective policy asked for it (see `setReadErrno`,
  /// `CallBuilder::errno`, [`crate::errnoPolicy::setGlobalReadErrno`]) —
  /// `None` otherwise, including right after any non-call operation.
  #[inline]
  pub fn lastErrno() -> Option<i32>
  {
    crate::ffi::library::lastErrno()
  }

  /// OS error captured alongside [`Scope::lastErrno`], under the same
  /// `readErrno` flag. Windows only: `GetLastError()`, the channel most
  /// `Win32` functions report failure through. Not compiled on Unix.
  #[cfg(windows)]
  #[inline]
  pub fn lastOsError() -> Option<u32>
  {
    crate::ffi::library::lastOsError()
  }

  // ===============================================================================================

  /// Registers a closure built with [`crate::callback!`] as an FFI-callable function
  /// (e.g. a `qsort` comparator). Capture is automatic at the macro call site,
  /// this method only ships the already-built closure to the `Zygote clone`:
  pub fn callback(
    &self,
    f: crate::ffi::callback::sendable::Sendable
  ) -> Callback
  {
    static nextID: AtomicU64 = AtomicU64::new(1);
    let id: u64 = nextID.fetch_add(1, Ordering::SeqCst);

    sendRawRequest(FFIRequest::RegisterCallback {
      id,
      bytes: f.encode().expect("encode callback"),
      argTypes: f.argTypes,
      returnType: f.returnType
    }).expect("register callback failed");

    Callback(id)
  }

  // ===============================================================================================
}

impl<'g> Drop for Scope<'g>
{
  /// Pops this `scope` from the `thread-local` `ScopeStack`.
  fn drop(&mut self) -> ()
  {
    ScopeStack.with(|s| { s.borrow_mut().pop() });
  }
}

// =================================================================================================

/// RAII owner of an isolated FFI execution context.
///
/// Created by [`FFIScope::enter`]. Holds:
/// - a `Zygote clone` process and its `IPC` socket — any FFI operation sent
///   through this thread's stack lands in this `Zygote clone`,
/// - an internal `ScopeGuard` that anchors the `'g` lifetime of [`Scope`],
///   [`AllocatedMemory<'g>`] and [`Library<'g>`].
///
/// On drop: the `Zygote clone` is killed, the guard is released, and any
/// [`AllocatedMemory<'g>`] / [`Library<'g>`] still alive is not freed
/// automatically (their own `Drop` runs only while `'g` is still valid — by
/// construction it has been, because we are now at the end of the borrow).
///
//  todo Requires consideration; this should theoretically not be possible:
//   If you need to keep an allocation past the `scope`, extract its raw address
//   via [`AllocatedMemory::address`] before the `scope` ends.
///
/// This is the non-macro entry point. It exists for use cases where the
/// boundaries of the FFI block are not known at compile time — a JIT, an
/// interpreter, or code generated from another language.
///
/// It is `!Send` and `!Sync`: the `Scope` is bound to the thread
/// where it was created.
pub struct FFIScope
{
  /// RAII handle that keeps the `Zygote clone` on the `thread-local` stack
  /// for as long as we are alive.
  _zygote: ZygoteGuard,
  
  /// Backing storage for the `'g` lifetime borrowed by [`Scope`],
  /// [`AllocatedMemory<'g>`] and [`Library<'g>`].
  guard: ScopeGuard
}

impl FFIScope
{
  /// Enters a new isolated FFI context: forks a fresh `Zygote clone` and
  /// prepares a `scope` guard. Returns an error if the `Main zygote` has
  /// not been initialized or if the `fork` / `IPC` handshake fails.
  ///
  /// The `scope` must be used and dropped on the thread where it was created.
  pub fn enter() -> Result<Self, FFIError>
  {
    let zygote: ClonedZygote = ClonedZygote::getMeClone()?;
    let _zygote: ZygoteGuard = ZygoteGuard::enter(zygote);
    let guard: ScopeGuard = ScopeGuard::new();
    Ok(Self { _zygote, guard })
  }

  /// Borrows a [`Scope`] handle tied to this [`FFIScope`]'s lifetime.
  ///
  /// All [`AllocatedMemory<'g>`] / [`Library<'g>`] values obtained through this
  /// handle are freed (via their own `Drop`) no later than when this [`FFIScope`]
  /// is dropped — the compiler enforces that statically through `'g`.
  pub fn scope(&self) -> Scope<'_>
  {
    Scope::new(&self.guard)
  }
}

// =================================================================================================

// todo
//  In general, this is not entirely correct, `scope` is not used here. But protection that it is
//  used only inside a `scope` should be present. Therefore, this should be fixed.

/// Calls a raw function pointer through a [`Scope`].
#[macro_export]
macro_rules! callPointer
{
  ($scope:expr, $pointer:expr $(, $args:expr)* $(,)?) => {
    $scope.callPointer($pointer, vec![$($crate::ffi::types::primitive::Arg::from($args)),*])
  };
}

/// Fire-and-forget variant of [`callPointer!`] — mirrors
/// [`CallBuilder::void`](crate::ffi::library::CallBuilder::void).
#[macro_export]
macro_rules! callvPointer
{
  ($scope:expr, $pointer:expr $(, $args:expr)* $(,)?) => {
    $scope.callvPointer($pointer, vec![$($crate::ffi::types::primitive::Arg::from($args)),*])
  };
}

// =================================================================================================
