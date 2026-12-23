//! Transport: platform-specific `IPC` between `Runtime` and `Main zygote` / `Zygote clone`.
//!
//! Each backend implements the same [`Transport`] trait, so [`crate::zygote`]
//! stays platform-neutral.
//!
//! The `IPC` payload ([`FFIRequest`] / [`FFIResponse`]) is the same on every
//! backend: `serde` on top of whatever the backend transports.
// =================================================================================================
use crate::ffi::errors::FFIError;
use crate::ffi::types::{Type, Value};
use fxhash::FxHashMap;
use libloading::Library;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{self, Read};
use std::process::{Child, Command, Stdio};
// =================================================================================================

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "linux")]
pub use self::linux::Bootstrap as LinuxBootstrap;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
pub use self::macos::Bootstrap as MacosBootstrap;

#[cfg(windows)]
pub mod windows;
#[cfg(windows)]
pub use self::windows::Bootstrap as WindowsBootstrap;

// Convenience alias used by [`crate::zygote`] to pick the active platform's
// `Bootstrap`. Per-platform aliases (`LinuxBootstrap`, `MacosBootstrap`,
// `WindowsBootstrap`) are re-exported above.
// Marked `allow(dead_code)` because only the platform-specific branch is
// consumed in `zygote.rs`; the inactive branches would otherwise trip
// `-D warnings`.
#[allow(dead_code)]
#[cfg(target_os = "linux")]
pub type Bootstrap = LinuxBootstrap;
#[allow(dead_code)]
#[cfg(target_os = "macos")]
pub type Bootstrap = MacosBootstrap;
#[allow(dead_code)]
#[cfg(windows)]
pub type Bootstrap = WindowsBootstrap;

// =================================================================================================

/// Env marker set by the core on the `Main zygote` process.
///
/// Its value is the name of the `bootstrap` server the `Main zygote` connects to.
/// Only a marked process enters the `Main zygote` role: the arguments of the host
/// are not inspected at all.
///
/// The `Main zygote` keeps the marker — nothing else reads it. Every freshly
/// created `Zygote clone` removes it from its own environment
/// ([`crate::zygote::dropZygoteMarker`]), so the processes a `Zygote clone` spawns do
/// not inherit it.
pub const ZygoteEnv: &str = "ChillffiZygote";

// =================================================================================================

/// Spawns the `Main zygote` and waits until it is ready.
///
/// Readiness is one byte in a pipe whose write end is the `stdin` of the
/// `Main zygote`. If the `Main zygote` exits before that, the `read` ends with
/// `EOF` and an error is returned.
///
/// A process that stays alive and does not report is not detected.
pub fn spawnZygoteProcess(command: &mut Command) -> io::Result<Child>
{
  use std::io::{PipeReader, PipeWriter};
  use std::process::{ExitStatus};
  
  let (mut readiness, writeEnd): (PipeReader, PipeWriter) = io::pipe()?;

  let mut process: Child = command
    .stdin(Stdio::from(writeEnd))
    .stdout(Stdio::inherit())
    .stderr(Stdio::inherit())
    .spawn()?;

  // Releases the write end still held by `command`.
  command.stdin(Stdio::null());

  let mut ready: [u8; 1] = [0u8; 1];
  loop
  {
    match readiness.read(&mut ready)
    {
      Ok(1) => return Ok(process),
      Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
      _ => break
    }
  }

  // Kills the process and collects its exit status.
  let _: io::Result<()> = process.kill();
  let status: ExitStatus = process.wait()?;
  let args: Vec<_> = command.get_args().collect();
  Err(io::Error::other(format!(
    "`Main zygote` exited before it was ready ({status}): {:?} {:?}. The \
     command must start a process that runs `chillffi::init` (it is given \
     the server name in the `{ZygoteEnv}` env variable)",
    command.get_program(),
    args
  )))
}

// =================================================================================================

/// Request for FFI execution, sent entirely to the `Zygote clone`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FFIRequest
{
  // ===============================================================================================
  
  /// Calls a function from a dynamic library with the given arguments and expected return type.
  ///
  /// `readErrno`: when true, the `Zygote clone` reads `errno` immediately after the C call
  /// returns and reports it back via [`CapturedErrno::errno`]. Costs one
  /// extra read when set — calls that don't need it can leave it `false`.
  ///
  /// `fixedArgs`: variadic-call marker. `Some(n)` means a C-style varargs
  /// function whose first `n` builder arguments (`.arg()` calls) are fixed
  /// and everything after them is variadic (`...`) — the `Zygote clone` then prepares
  /// the call interface with `libffi`'s `ffi_prep_cif_var` instead of
  /// `ffi_prep_cif`. `None` means a regular fixed-signature call. Always
  /// `None` for [`FFIRequest::CallPointer`].
  Call {
    libraryPath: String,
    functionName: String,
    args: Vec<Value>,
    resultType: Type,
    readErrno: bool,
    fixedArgs: Option<usize>
  },

  // ===============================================================================================

  /// Allocates a block of memory of the specified length in the `Zygote clone` address space.
  Alloc { length: usize },
  
  /// Allocates enough memory to hold a dynamically-shaped struct — the byte
  /// size (with correct platform padding/alignment) is computed by `libffi`
  /// on the `Zygote clone` side from `fields`, not guessed by the caller. Response
  /// carries both the pointer and the resolved size (see `executeFFI`).
  AllocDynamicStruct { fields: Vec<Type> },
  
  /// Allocates a block of memory with specific alignment.
  /// Uses `posix_memalign` under the hood — alignment must be a power of 2.
  AllocAligned { length: usize, alignment: usize },
  
  /// Frees a previously allocated memory block by its pointer.
  Free { pointer: usize },

  // ===============================================================================================

  /// Reads a raw memory block of the given length starting at the specified pointer.
  ReadMemory { pointer: usize, length: usize },
  
  /// Writes a value to the specified address in the `Zygote clone` memory.
  WriteMemory { pointer: usize, value: Value },

  // ===============================================================================================

  /// Reads a dynamically-typed struct at `pointer`. Field byte offsets
  /// (padding, alignment) are computed by `libffi` for the current ABI,
  /// not assumed — this is what makes [`Type::Struct`] usable for shapes
  /// that don't exist as a Rust type at compile time.
  ReadDynamicStruct { pointer: usize, fields: Vec<Type> },
  
  /// Writes `values` into a dynamically-typed struct at `pointer`.
  WriteDynamicStruct {
    pointer: usize,
    fields: Vec<Type>,
    values: Vec<Value>
  },

  // ===============================================================================================

  /// Parent sends a serialized closure; the `Zygote clone` deserializes and stores it.
  RegisterCallback {
    id: u64,
    #[serde(with = "serde_bytes")]
    bytes: Vec<u8>,
    argTypes: Vec<Type>,
    returnType: Type
  },
  
  /// Calls a function directly by its raw memory pointer
  /// with the provided arguments and expected return type.
  ///
  /// `readErrno`: see [`FFIRequest::Call`].
  CallPointer {
    pointer: usize,
    args: Vec<Value>,
    resultType: Type,
    readErrno: bool
  }

  // ===============================================================================================
}

/// `errno` captured immediately after a call, when the request asked for it
/// via `readErrno`. No capture is `None`, including for non-call requests.
///
/// `osError` is the Windows `GetLastError` channel of the same capture.
/// Unix has no second channel, so the field is not part of that build.
#[derive(Serialize, Deserialize)]
pub struct CapturedErrno
{
  /// CRT `errno`.
  pub errno: Option<i32>,

  /// `GetLastError`. Windows only.
  #[cfg(windows)]
  pub osError: Option<u32>
}

/// Response to the request with the execution result or error.
#[derive(Serialize, Deserialize)]
pub enum FFIResponse
{
  /// Successful execution with the returned value and the captured `errno`.
  Ok(Value, CapturedErrno),

  /// Execution failed with the corresponding error.
  Err(FFIError)
}

// =================================================================================================

/// Trait abstracting `IPC` between the `Runtime` and a `Zygote clone`.
///
/// One concrete implementation per platform — see module-level docs. The
/// trait owns the whole `IPC` lifecycle:
/// 1. [`spawnZygote`](Transport::spawnZygote) — `Runtime` spawns the `Main zygote` and
///    gets back a control-plane handle.
/// 2. [`zygoteControlLoop`](Transport::zygoteControlLoop) — the `Main zygote` runs
///    its command loop forever, servicing `SpawnClone` requests: the `Zygote clone` is
///    created inside this step — as a `fork()` child (Linux, macOS) or an
///    `RtlCloneUserProcess` continuation (Windows) — and its data endpoint
///    travels back to the `Runtime` as the `SpawnClone` reply.
/// 3. [`runtimeConnect`](Transport::runtimeConnect) — `Runtime` rebuilds the
///    data endpoint from the `bootstrap` it received.
///
/// Every step is `cfg`-clean in [`crate::zygote`] thanks to the per-platform
/// `pub type Transport = ...;` alias.
pub trait Transport: 'static
{
  // ===============================================================================================
  
  /// `Runtime`-side data endpoint: send a request, receive a response.
  type RuntimeSide: RuntimeSide + 'static;
  
  /// `Zygote clone`-side data endpoint: receive a request, send a response.
  type CloneSide: CloneSide + 'static;
  
  /// What a `Zygote clone` hands back through the control channel so the `Runtime` can
  /// reconnect to it.
  type Bootstrap: Serialize + DeserializeOwned + Send + 'static;
  
  /// Full handle `Runtime` holds for the `Main zygote` (`process` + `control plane`).
  type ZygoteHandle: Send + 'static;

  // ===============================================================================================
  
  /// Spawns the `Main zygote` process and returns its handle (`Runtime` side).
  fn spawnZygote() -> io::Result<Self::ZygoteHandle>;

  /// `Runtime` → `Main zygote`: asks the `Main zygote` to `fork` / clone and return
  /// the `Zygote clone`'s [`Bootstrap`](Transport::Bootstrap).
  fn sendSpawnClone(handle: &Self::ZygoteHandle) -> io::Result<Self::Bootstrap>;

  /// `PID` of a `Zygote clone` at the moment the `Runtime` receives its `bootstrap`.
  /// Used to populate [`crate::zygote::ClonedZygote::pid`].
  fn bootstrapPid(bootstrap: &Self::Bootstrap) -> u32;

  /// Enters the `Main zygote` command loop. Called inside the freshly-spawned
  /// the `Main zygote` (before any `Zygote clone` exists). Never returns.
  ///
  /// `serverName`: the `IpcOneShotServer` name the `Main zygote` connects
  /// back to — it comes from the env marker the core sets on the child.
  fn zygoteControlLoop(serverName: String) -> !;

  /// In `Runtime`, after receiving [`Bootstrap`](Transport::Bootstrap) from
  /// the `Zygote clone` via the control channel: rebuilds the data endpoint.
  fn runtimeConnect(bootstrap: Self::Bootstrap) -> io::Result<Self::RuntimeSide>;

  // ===============================================================================================
}

/// `Runtime`-side data endpoint.
pub trait RuntimeSide: Send + 'static
{
  /// Sends a serialized request. On broken pipe returns an error describing
  /// that the `Zygote clone` has gone away.
  fn send(&self, request: FFIRequest) -> Result<(), String>;
  
  /// Receives a serialized response. EOF means the `Zygote clone` died (treated as an
  /// error here — `ClonedZygote::call` converts it into a communication-failed
  /// `FFIError`).
  fn recv(&self) -> Result<FFIResponse, String>;
}

/// `Zygote clone`-side data endpoint.
pub trait CloneSide: Send + 'static
{
  /// Runs the `request`/`response` loop until the `Runtime` side closes the channel
  /// or a fatal error occurs (the `Zygote clone` then `std::process::exit(0)`s — that is
  /// the isolation contract). Never returns.
  #[allow(dead_code)]
  fn run(self, cache: &mut FxHashMap<String, Library>) -> !;
}

// =================================================================================================

/// Common supertype: every backend's `ZygoteHandle` wraps the [`Child`] so the
/// supervisor loop in [`crate::zygote`] can `kill()` / `wait()` on it without
/// caring which transport sits on top.
pub struct ZygoteHandleBase
{
  /// The `Main zygote` process.
  pub process: Child
}

impl Drop for ZygoteHandleBase
{
  /// Terminates the `Main zygote` process.
  fn drop(&mut self) -> ()
  {
    let _ = self.process.kill();
  }
}

// =================================================================================================
