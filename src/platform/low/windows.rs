//! Windows low layer for `Zygote clone`s.
//!
//! `RtlCloneUserProcess` does CoW cloning: the `Zygote clone` gets a copy of the memory
//! of the `Main zygote` and an empty handle table.
//! 
//! Everything the `Zygote clone` needs from the OS (`CSRSS` connection, `IPC` channels)
//! is therefore created again inside it — see `reconnectCsr` here and `cloneBootstrapLoop`
//! in `ipc::windows`.
// =================================================================================================
use std::ffi::c_void;
#[cfg(target_arch = "x86_64")]
use std::path::PathBuf;
use std::ptr;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};
use crate::platform::low;
// =================================================================================================

/// Opaque `Win32` handle (`HANDLE`).
pub type Handle = *mut c_void;

// =================================================================================================

/// `PROCESS_TERMINATE` access right.
const ProcessTerminate: u32 = 0x0001;

/// `SYNCHRONIZE` access right.
const Synchronize: u32 = 0x0010_0000;

/// `INFINITE` wait timeout.
const Infinite: u32 = 0xFFFF_FFFF;

/// Flags for `SetErrorMode` that suppress crash dialogs.
const SilentErrorMode: u32 = 0x0001 | 0x0002 | 0x8000;

/// `GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | UNCHANGED_REFCOUNT`.
const ModuleHandleFromAddress: u32 = 0x0002 | 0x0004;

// =================================================================================================

/// `PROCESS_QUERY_LIMITED_INFORMATION` access right.
const ProcessQueryLimitedInformation: u32 = 0x1000;

/// `GetExitCodeProcess` reports this while the process is still running.
const StillActive: u32 = 259;

/// `OpenProcess` fails with this for a `PID` that no longer exists.
const ErrorInvalidParameter: u32 = 87;

// =================================================================================================

/// `NTSTATUS` returned to the child of `RtlCloneUserProcess`.
pub const StatusProcessCloned: i32 = 0x00000129;

// =================================================================================================

/// `CLIENT_ID` (process + thread identifiers).
#[repr(C)]
pub struct ClientID
{
  /// Process handle / id.
  pub uniqueProcess: *mut c_void,

  /// Thread handle / id.
  pub uniqueThread: *mut c_void
}

/// `SECTION_IMAGE_INFORMATION` from `ntdll`.
#[repr(C)]
pub struct SectionImageInformation
{
  /// Preferred entry-point address of the image.
  pub TransferAddress: *mut c_void,

  /// Number of high zero bits in the preferred base.
  pub ZeroBits: usize,

  /// Maximum stack size for the primary thread.
  pub MaximumStackSize: usize,

  /// Initially committed stack size.
  pub CommittedStackSize: usize,

  /// Subsystem type (`GUI` / `CUI` / …).
  pub SubSystemType: u32,

  /// Subsystem version (major/minor packed).
  pub SubSystemVersion: u32,

  /// `GP` value for architectures that need it.
  pub GpValue: u32,

  /// `PE` image characteristics flags.
  pub ImageCharacteristics: u16,

  /// `DLL` characteristics flags.
  pub DllCharacteristics: u16,

  /// Machine architecture (`IMAGE_FILE_MACHINE_*`).
  pub Machine: u16,

  /// Non-zero if the image contains executable code.
  pub ImageContainsCode: u8,

  /// Loader image flags.
  pub ImageFlags: u8,

  /// Loader flags.
  pub LoaderFlags: u32,

  /// Size of the image file on disk.
  pub ImageFileSize: u32,

  /// `PE` checksum.
  pub CheckSum: u32
}

/// Result of `RtlCloneUserProcess` — process/thread handles and client id.
#[repr(C)]
pub struct RtlUserProcessInformation
{
  /// Size of this structure in bytes.
  pub length: u32,

  /// Handle to the newly created process.
  pub processHandle: Handle,

  /// Handle to the primary thread of the `Zygote clone`.
  pub threadHandle: Handle,

  /// Client id of the `Zygote clone` (process + thread).
  pub clientId: ClientID,

  /// Image information of the `Zygote clone` process.
  pub imageInformation: SectionImageInformation
}

/// `SYMBOL_INFO` (`dbghelp`).
/// 
/// `SizeOfStruct` must be set to the size of the struct without the trailing `Name`
/// array — `88` bytes on `x64`.
/// 
/// We allocate a `2000-byte` Name buffer to be safe regardless of decoration length.
/// 
/// Only used by the `x64 PDB` strategy; on `ARM64` only the `CsrGetProcessId`
/// path compiles, so the struct is cfg-gated to avoid dead code.
#[cfg(target_arch = "x86_64")]
#[repr(C)]
struct SymbolInfo
{
  /// Size of the fixed part of `SYMBOL_INFO` (without Name).
  sizeOfStruct: u32,

  /// Type index of the symbol.
  typeIndex: u32,

  /// Reserved.
  reserved: [u64; 2],

  /// Symbol index.
  index: u32,

  /// Size of the symbol in bytes.
  size: u32,

  /// Module base address.
  modBase: u64,

  /// Symbol flags.
  flags: u32,

  /// Value of the symbol (if applicable).
  value: u64,

  /// Address of the symbol.
  address: u64,

  /// Register (if the symbol lives in one).
  register: u32,

  /// Scope of the symbol.
  scope: u32,

  /// Symbol tag (`SymTagEnum`).
  tag: u32,

  /// Length of the name that follows.
  nameLen: u32,

  /// Capacity of the name buffer.
  maxNameLen: u32,

  /// `Null`-terminated symbol name.
  name: [i8; 2000]
}

#[link(name = "kernel32")]
unsafe extern "system"
{
  /// Opens an existing process by `PID`.
  fn OpenProcess(desiredAccess: u32, inheritHandle: i32, processId: u32) -> Handle;

  /// Terminates the given process.
  fn TerminateProcess(process: Handle, exitCode: u32) -> i32;

  /// Waits until the object is signaled or the timeout expires.
  fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;

  /// Closes an open handle.
  fn CloseHandle(object: Handle) -> i32;

  /// Returns the last error code for the calling thread.
  fn GetLastError() -> u32;

  /// Sets the error mode of the current process.
  fn SetErrorMode(mode: u32) -> u32;

  /// Retrieves a module handle from an address inside it.
  fn GetModuleHandleExW(flags: u32, moduleName: *const u16, module: *mut Handle) -> i32;

  /// Retrieves a module handle by ANSI name.
  fn GetModuleHandleA(moduleName: *const u8) -> Handle;

  /// Resolves an exported function by name.
  fn GetProcAddress(module: Handle, name: *const u8) -> *mut c_void;

  /// Detaches the calling process from its console.
  fn FreeConsole() -> i32;

  /// Attaches the calling process to the console of another process.
  fn AttachConsole(dwProcessId: u32) -> i32;

  /// Returns the `PID` of the calling process.
  fn GetCurrentProcessId() -> u32;

  /// Maps a process `ID` to a terminal session `ID`.
  fn ProcessIdToSessionId(processId: u32, sessionId: *mut u32) -> i32;

  /// Retrieves the exit code of a process.
  fn GetExitCodeProcess(process: Handle, exitCode: *mut u32) -> i32;

  /// Retrieves a standard handle (`stdin`, `stdout` or `stderr`).
  fn GetStdHandle(stdHandle: u32) -> Handle;

  /// Replaces a standard handle.
  fn SetStdHandle(stdHandle: u32, handle: Handle) -> i32;

  /// Writes bytes to a file or pipe handle.
  fn WriteFile(
    file: Handle,
    buffer: *const u8,
    bytesToWrite: u32,
    bytesWritten: *mut u32,
    overlapped: *mut c_void
  ) -> i32;
  
  /// Returns a pseudo-handle to the current process;
  /// 
  /// Only used by the `x64 PDB` strategy in `resolveCsrBlockViaPdb`.
  #[cfg(target_arch = "x86_64")]
  fn GetCurrentProcess() -> Handle;
}

#[link(name = "bcryptprimitives", kind = "raw-dylib")]
unsafe extern "system"
{
  /// The system per-processor `PRNG` (what `getrandom` / `Uuid::new_v4` end up in).
  fn ProcessPrng(data: *mut u8, length: usize) -> i32;
}

// Only needed for the `x64 PDB` strategy.
// 
// On `ARM64` there's nothing to link to (would just be dead symbols),
// so the whole block is cfg-gated.
#[cfg(target_arch = "x86_64")]
#[link(name = "dbghelp")]
unsafe extern "system"
{
  /// Initializes the symbol handler for a process.
  fn SymInitializeW(hProcess: Handle, userSearchPath: *const u16, fInvadeProcess: i32) -> i32;

  /// Looks up a symbol by name.
  fn SymFromName(hProcess: Handle, name: *const i8, symbol: *mut SymbolInfo) -> i32;

  /// Releases resources allocated by the symbol handler.
  fn SymCleanup(hProcess: Handle) -> i32;
}

#[link(name = "ntdll")]
unsafe extern "system"
{
  /// Clones the current process via CoW (`ntdll`).
  fn RtlCloneUserProcess(
    processFlags: u32,
    processSecurityDescriptor: *mut c_void,
    threadSecurityDescriptor: *mut c_void,
    debugPort: Handle,
    processInformation: *mut RtlUserProcessInformation
  ) -> i32;
  
  /// Undocumented. Re-establishes the `ALPC` connection to `csrss.exe`.
  /// 
  /// Lazy: if `CsrInitOnceDone` is already set (which is always the case in a CoW
  /// `Zygote clone`, because the parent already went through `CsrpConnectToServer`),
  /// the call becomes a no-op. The whole `CSR` data block must be zeroed first.
  ///
  /// Signature note: `ConnectionInfoLength` is a plain `ULONG` value on `Win10 1809+`
  /// (older builds took an in-out `PULONG`). We follow the `Win10/11` shape.
  fn CsrClientConnectToServer(
    objectDirectory: *const u16,
    serverId: u32,
    connectionInfo: *mut c_void,
    connectionInfoLength: u32,
    calledFromServer: *mut u8
  ) -> i32;
  
  /// Undocumented. Registers the current thread with `CSRSS`
  /// (`CSR_THREAD` allocation on the `csrss.exe` side).
  /// 
  /// Without it, the first `Win32` call that does `CsrClientCallServer` can blow
  /// up because the thread is unknown to the subsystem.
  fn RtlRegisterThreadWithCsrss() -> i32;
  
  /// Exported on both `x64` and `ARM64` (checked on `ntdll` from `Win11 23H2 ARM64`).
  /// 
  /// Best-effort fallback when the `CSR` data block can't be located —
  /// the official counterpart to the manual zero + `CsrClientConnectToServer` +
  /// `RtlRegisterThreadWithCsrss` dance.
  /// 
  /// Treated as `NTSTATUS`: `success is >= 0`.
  fn RtlPrepareForProcessCloning() -> i32;
}

unsafe extern "C"
{
  /// Returns a pointer to the `thread-local` `errno`.
  fn _errno() -> *mut i32;
}

// =================================================================================================

/// No-op on Windows (no `SIGCHLD` equivalent to ignore).
pub const fn ignoreChildExits() -> () {}

/// Terminates the process identified by `PID`.
pub fn killProcess(pid: low::ProcessId) -> ()
{
  let process: Handle = unsafe{ OpenProcess(ProcessTerminate, 0, pid) };
  if process.is_null() {
    return;
  }
  unsafe{ TerminateProcess(process, 1) };
  unsafe{ CloseHandle(process) };
}

/// Waits until the process identified by `PID` exits.
pub fn waitProcess(pid: low::ProcessId) -> ()
{
  let process: Handle = unsafe{ OpenProcess(Synchronize, 0, pid) };
  if process.is_null() {
    return;
  }
  unsafe{ WaitForSingleObject(process, Infinite) };
  unsafe{ CloseHandle(process) };
}

/// Makes the `RNG` stream of a fresh `Zygote clone` differ from those of its siblings.
///
/// A `Zygote clone` starts with a copy of the memory of the `Main zygote`, and the `RNG`
/// behind `Uuid::new_v4` (`ProcessPrng`) keeps its state there: `Zygote clone`s taken
/// from the same `Main zygote` then draw the same `UUID`s, i.e. the same `ipc-channel`
/// pipe names.
/// 
/// Skipping a `PID`/`time` dependent amount of output puts every `Zygote clone` at its
/// own place in the stream (up to `1 MiB`, well below a millisecond).
pub fn decorrelateRandom() -> ()
{
  let nanos: u32 = SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map_or(0, |elapsed| elapsed.subsec_nanos());
  let mixed: u32 = nanos ^ currentProcessId().wrapping_mul(0x9E37_79B1);
  let length: usize = (mixed & 0xFFFF) as usize * 16 + 16;

  let mut skipped: Vec<u8> = vec![0u8; length];
  unsafe{ ProcessPrng(skipped.as_mut_ptr(), skipped.len()) };
}

/// Exit code of a process that has terminated; `None` while it is running.
///
/// A `PID` that cannot be opened any more (`ERROR_INVALID_PARAMETER`) is a
/// process that is gone: `Some(u32::MAX)`.
pub fn processExitCode(pid: low::ProcessId) -> Option<u32>
{
  let process: Handle = unsafe{ OpenProcess(ProcessQueryLimitedInformation, 0, pid) };
  if process.is_null() {
    return if unsafe{ GetLastError() } == ErrorInvalidParameter { Some(u32::MAX) } else { None };
  }
  let mut code: u32 = 0;
  let ok: i32 = unsafe{ GetExitCodeProcess(process, &mut code) };
  unsafe{ CloseHandle(process) };
  if ok != 0 && code != StillActive { Some(code) } else { None }
}

/// Suppresses Windows error / crash dialogs for this process.
pub fn silenceCrashReporting() -> ()
{
  unsafe{ SetErrorMode(SilentErrorMode) };
}

/// Detaches from the current console and attaches to the parent's.
pub fn reattachConsole() -> ()
{
  unsafe{
    FreeConsole();
    AttachConsole(0xFFFF_FFFF);
  }
}

/// Returns the `PID` of the calling process.
pub fn currentProcessId() -> u32
{
  unsafe{ GetCurrentProcessId() }
}

/// `STD_INPUT_HANDLE`, i.e. `(DWORD)-10`.
const StdInputHandle: u32 = 0xFFFF_FFF6;

/// Reports to the `Runtime` that the `Main zygote` is ready.
///
/// Writes one byte into `stdin`, the write end of the readiness pipe, then
/// removes the handle from the process and closes it.
pub fn signalMainZygoteReady() -> ()
{
  let pipe: Handle = unsafe{ GetStdHandle(StdInputHandle) };
  if pipe.is_null() || pipe as isize == -1 {
    return;
  }

  let byte: u8 = 1;
  let mut written: u32 = 0;
  unsafe
  {
    WriteFile(pipe, &byte, 1, &mut written, ptr::null_mut());
    SetStdHandle(StdInputHandle, ptr::null_mut());
  }
  closeHandle(pipe);
}

/// Closes a handle if it is non-null and not `INVALID_HANDLE_VALUE`.
pub fn closeHandle(h: Handle) -> ()
{
  if !h.is_null() && h as isize != -1 {
    unsafe{ CloseHandle(h) };
  }
}

// =================================================================================================

/// Result of a successful `RtlCloneUserProcess` call.
pub struct CloneResult
{
  /// `PID` of the newly created `Zygote clone`.
  pub pid: low::ProcessId,
  
  /// Handle to the `Zygote clone` process.
  pub processHandle: Handle,
  
  /// Handle to the primary thread of the `Zygote clone`.
  pub threadHandle: Handle
}

/// Clones the current process via `RtlCloneUserProcess`.
pub fn cloneProcess() -> Result<CloneResult, i32>
{
  let mut info: RtlUserProcessInformation = unsafe{ std::mem::zeroed() };
  info.length = size_of::<RtlUserProcessInformation>() as u32;

  // No `INHERIT_HANDLES` — keeps `Runtime`↔`Main zygote` control pipes intact.
  //
  // No `CREATE_SUSPENDED` — some `Win32`/`CSRSS` init paths (filesystem APIs like `_stat64`)
  // are incomplete when the `Zygote clone` starts suspended and is resumed later.
  //
  // `ERROR_BROKEN_PIPE` (109) on the data pipe was the symptom.
  let flags: u32 = 0u32;

  let status: i32 = unsafe
  {
    RtlCloneUserProcess(
      flags,
      ptr::null_mut(),
      ptr::null_mut(),
      ptr::null_mut(),
      &mut info
    )
  };

  if status == StatusProcessCloned {
    return Err(StatusProcessCloned);
  }
  if status < 0 {
    return Err(status);
  }

  Ok(CloneResult {
    pid: info.clientId.uniqueProcess as u32,
    processHandle: info.processHandle,
    threadHandle: info.threadHandle
  })
}

/// Process handles of the most recent `Zygote clone`s, kept open by the `Main zygote`.
///
/// A process object lives exactly as long as somebody holds a handle to it.
/// Without this, a `Zygote clone` that dies right after `RtlCloneUserProcess` is gone
/// before the `Runtime` can ask why (`OpenProcess` fails with
/// `ERROR_INVALID_PARAMETER`); with it, `processExitCode` still has the answer.
/// Handles are stored as `usize`: a raw pointer is not `Send`.
static RecentCloneProcesses: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// How many `Zygote clone` process handles the `Main zygote` keeps.
const RecentCloneProcessesLimit: usize = 256;

/// Called by the `Main zygote` after a successful `cloneProcess()`.
///
/// The thread handle is closed at once; the process handle is kept (see
/// [`RecentCloneProcesses`]) and only the oldest one is closed to make room.
pub fn closeCloneHandles(result: &CloneResult) -> ()
{
  closeHandle(result.threadHandle);

  let mut recent: MutexGuard< Vec<usize> > = 
    RecentCloneProcesses.lock().unwrap_or_else(PoisonError::into_inner);
  recent.push(result.processHandle as usize);
  if recent.len() > RecentCloneProcessesLimit {
    closeHandle(recent.remove(0) as Handle);
  }
}

// =================================================================================================
// `CSRSS` reconnect (undocumented).
//
// After `RtlCloneUserProcess` the child inherits the parent's `CSR` data block
// in `ntdll.dll` verbatim:
//
//   `CsrServerApiRoutine`, `CsrClientProcess`, `CsrInitOnceDone`, `CsrPortName`,
//   `CsrProcessId`, `CsrReadOnlySharedMemorySize`, `CsrPortMemoryRemoteDelta`,
//   `CsrPortHandle`, `CsrPortHeap`, `CsrPortBaseTag`, `CsrHeap`, `RtlpCurDirRef`,
//   ... up to `RtlpEnvironLookupTable`.
//
// Because `CsrInitOnceDone` is already 1, `CsrClientConnectToServer` bails
// out immediately (lazy-init guard). The handle/heap/ports are stale (they
// reference the parent's `CSR_PROCESS` on the `csrss.exe` side). Any `Win32` call
// that does `CsrClientCallServer` (file APIs, `_stat64`, activation contexts,
// console, etc.) then crashes the `Zygote clone` — observed as `ERROR_BROKEN_PIPE`
// (109) on the data pipe. `ucrt`-only paths (math, string) keep working
// because they never touch `CSR`.
//
// Fix:
//
//   1. Resolve the address of the `CSR` data block in the healthy `Main zygote`,
//      before the first `Zygote clone`. The address is cached in a static `OnceLock`;
//      children inherit it through CoW for free.
//
//   2. In the `Zygote clone`: zero out the whole block — not just `CsrPortHandle` — so
//      `CsrInitOnceDone` goes back to 0 and `CsrClientConnectToServer` will run.
//      Block size is hardcoded (`0x80` bytes, a margin over the `0x78` that
//      public write-ups report for `Win10 1809`, to accommodate newer Win11
//      builds where the layout may have grown). Over-zeroing is safe — bytes
//      past the block are `.data` padding.
//
//   3. Call `CsrClientConnectToServer` twice:
//        a) `BASESRV`  (`ServerId=1`), `ConnectionInfo` = `&kernelbase!CtrlRoutine`,
//           `ConnectionInfoLength` = `8`.
//        b) `USERSRV`  (`ServerId=3`), `ConnectionInfo` = zeroed `0x240-byte` buffer,
//           `ConnectionInfoLength` = `0x240`.
//      `ObjectDirectory` must be `\Sessions\{sid}\Windows`, not `\Windows`
//      (the latter resolves to session 0 = services).
//
//   4. Call `RtlRegisterThreadWithCsrss` so the new thread is registered with
//      the subsystem. Without it, the first `CsrClientCallServer` can AV
//      because the TID is not in the `CSR_THREAD` table.
//
// Block address resolution strategy (two-tier):
//
//   - Strategy 1 (`PDB`): `dbghelp!SymFromName`(`ntdll!CsrServerApiRoutine`).
//     Works on `Win10/11 x64` where Microsoft still ships the symbol in the
//     public `PDB`. Fails on Win11 `ARM64` where the symbol was stripped.
//
//   - Strategy 2 (`CsrGetProcessId`): the exported `ntdll!CsrGetProcessId`
//     is just `return CsrProcessId;`, so its machine code references the
//     address of `CsrProcessId` (which sits at offset `+0x20` in the `CSR`
//     data block). Reading the reference out of the code gives the address
//     without any `PDB`. Works on every architecture and doesn't need
//     network access.
//
// Notes:
//   - `NotifyCsrssParent` (`CsrClientCallServer` with `BasepCreateProcess` from
//     the parent) is optional — the child works without it.
//   - The first `PDB` resolve pulls `ntdll.pdb` from `msdl` (or `_NT_SYMBOL_PATH`
//     if set). In air-gapped `CI`, Strategy 2 still works.
// =================================================================================================

/// Hardcoded `CSR` data block size in `ntdll`. Public write-ups report `0x78`
/// bytes from `CsrServerApiRoutine` to `RtlpEnvironLookupTable` on `Win10 1809`;
/// `0x80` (128) is used as a safety margin for newer Win11 builds where the
/// layout may have grown slightly. Over-zeroing past the block is safe —
/// it lands in `.data`-section padding (zeros or uninitialised globals that
/// are never read before being written by `ntdll` itself).
///
/// Empirically verified working on:
///   - `Win10/11 x64` (via `PDB` base + this size)
///   - `Win11 23H2 ARM64` (`build 22631.7584`, via the `CsrGetProcessId`
///     strategy; the `+0x20` offset between `CsrProcessId` and block base
///     matches the `x64` layout exactly, so the same size is assumed to hold).
const CsrBlockSize: usize = 0x80;

/// Offset of `CsrProcessId` inside the `CSR` data block, relative to
/// `CsrServerApiRoutine` (the block start). Used by Strategy 2 to derive
/// the block base from the address referenced by the exported
/// `CsrGetProcessId`. Layout (`x64`, from public write-ups):
///   `+0x00`  `CsrServerApiRoutine`          `8 bytes`
///   `+0x08`  `CsrClientProcess`             `1 byte`
///   `+0x09`  `CsrInitOnceDone`              `1 byte`
///   `+0x0A`  `padding`                      `6 bytes`
///   `+0x10`  `CsrPortName`                  `4 bytes`
///   `+0x14`  `padding`                      `4 bytes`
///   `+0x18`  `qword_`...                    `8 bytes`
///   `+0x20`  `CsrProcessId`                 `8 bytes` ← this
///   `+0x28`  `CsrReadOnlySharedMemorySize`  `8 bytes`
///   ...
const CsrProcessIdOffset: usize = 0x20;

/// Location and size of the `CSR` data block inside `ntdll`.
#[derive(Clone, Copy)]
struct CsrDataBlock
{
  /// Base address of the `CSR` data block.
  base: usize,
  
  /// Size of the block in bytes.
  size: usize,
  
  /// `kernelbase!CtrlRoutine` address (passed as `BASESRV` `ConnectionInfo`).
  /// Stored as `usize` so the struct is `Send` + `Sync` — raw pointers are
  /// neither. The address is read once from `dbghelp` and only ever
  /// dereferenced inside `unsafe` blocks in `reconnectCsr`.
  ctrlRoutine: usize
}

/// Lazily resolved `CSR` data block of the current process.
static CsrDataBlockAddress: std::sync::OnceLock<Option<CsrDataBlock>> =
  std::sync::OnceLock::new();

/// Look up a single symbol in the current process via `dbghelp`. Tries
/// several decorations because different `PDB` builds expose symbols under
/// slightly different names (with or without the `module!` prefix, with or
/// without a leading underscore for `x86`-decorated globals).
///
/// `x64` only — on `ARM64` the public `PDB` doesn't carry `CsrServerApiRoutine`
/// at all, so the whole path is compiled out and `resolveCsrBlockViaExport`
/// is used instead.
#[cfg(target_arch = "x86_64")]
unsafe fn lookupSymbol(process: Handle, names: &[&std::ffi::CStr]) -> Option<u64>
{
  for name in names 
  {
    let mut info: SymbolInfo = unsafe{ std::mem::zeroed() };
    info.sizeOfStruct = 88; // `sizeof(SYMBOL_INFO)` with `Name[1]`, `x64`
    info.maxNameLen = 2000;
    let ok: i32 = unsafe{ SymFromName(process, name.as_ptr(), &mut info) };
    if ok != 0 {
      return Some(info.address);
    }
  }
  None
}

/// Resolve the address of `kernelbase!CtrlRoutine` via `GetProcAddress`.
/// 
/// Returns `NULL` if `kernelbase` is not loaded or the export is missing —
/// `BASESRV` is tolerant of a `NULL` pointer in `ConnectionInfo`.
unsafe fn resolveCtrlRoutine() -> *mut c_void
{
  let kernelBase: Handle = unsafe{ GetModuleHandleA(c"kernelbase.dll".as_ptr().cast()) };
  if kernelBase.is_null() {
    return ptr::null_mut();
  }
  unsafe{ GetProcAddress(kernelBase, c"CtrlRoutine".as_ptr().cast()) }
}

/// Strategy 1: `PDB` symbol lookup. Works on `Win10/11 x64` where Microsoft
/// still ships `CsrServerApiRoutine` in the public `ntdll` `PDB`.
///
/// `x64` only. On `ARM64` Win11 the public `PDB` doesn't carry the symbol under
/// any decoration, so the whole function is compiled out there.
#[cfg(target_arch = "x86_64")]
unsafe fn resolveCsrBlockViaPdb() -> Option<CsrDataBlock>
{
  let process: Handle = unsafe{ GetCurrentProcess() };

  // If `_NT_SYMBOL_PATH` is already set, let `dbghelp` read it; otherwise
  // build a default cache + `msdl` path so first-run `CI` also works.
  let searchPath: Option<Vec<u16>> =
    if std::env::var("_NT_SYMBOL_PATH").is_ok() {
      None
    } else {
      let cache: PathBuf = std::env::temp_dir().join("chillffi-symbols");
      Some(
        format!(
          "srv*{}*https://msdl.microsoft.com/download/symbols\0",
          cache.display()
        )
        .encode_utf16().collect()
      )
    };
  let searchPathPtr: *const u16 = searchPath.as_ref().map_or(ptr::null(), |v| v.as_ptr());

  if unsafe{ SymInitializeW(process, searchPathPtr, 1) } == 0 
  {
    eprintln!(
      "[csr] PDB: SymInitializeW failed: {}",
      unsafe{ GetLastError() }
    );
    return None;
  }

  let csrBegin: Option<u64> = unsafe
  {
    lookupSymbol(process, &[
      c"ntdll!CsrServerApiRoutine",
      c"CsrServerApiRoutine",
      c"_CsrServerApiRoutine",
    ])
  };
  unsafe{ SymCleanup(process) };

  let Some(begin) = csrBegin else
  {
    eprintln!("[csr] PDB: CsrServerApiRoutine not found in any decoration");
    return None;
  };

  let ctrlRoutine: *mut c_void = unsafe{ resolveCtrlRoutine() };
  eprintln!(
    "[csr] PDB: resolved base={:#x} size={} ctrl_routine={:p}",
    begin,
    CsrBlockSize,
    ctrlRoutine
  );

  Some(CsrDataBlock {
    base: begin as usize,
    size: CsrBlockSize,
    ctrlRoutine: ctrlRoutine as usize
  })
}

/// Strategy 2: read the machine code of the exported `ntdll!CsrGetProcessId` to find
/// the address of `CsrProcessId` (which sits inside the `CSR` data block at offset `+0x20`),
/// then subtract the offset to get the block base. Works without any `PDB` / network access
/// on any architecture.
unsafe fn resolveCsrBlockViaExport() -> Option<CsrDataBlock>
{
  let ntdll: Handle = unsafe{ GetModuleHandleA(c"ntdll.dll".as_ptr().cast()) };
  if ntdll.is_null() {
    eprintln!("[csr] export: ntdll not loaded");
    return None;
  }
  let fnAddr: usize = unsafe{ GetProcAddress(ntdll, c"CsrGetProcessId".as_ptr().cast()) } as usize;
  if fnAddr == 0 {
    eprintln!("[csr] export: CsrGetProcessId not exported");
    return None;
  }

  let csrProcessIdAddr: usize = unsafe{ getCsrProcessIdAddress(fnAddr) }?;
  let base: usize = csrProcessIdAddr.checked_sub(CsrProcessIdOffset)?;
  let ctrlRoutine: *mut c_void = unsafe{ resolveCtrlRoutine() };

  eprintln!(
    "[csr] export: CsrGetProcessId={:#x} CsrProcessId={:#x} base={:#x} size={} ctrl_routine={:p}",
    fnAddr,
    csrProcessIdAddr,
    base,
    CsrBlockSize,
    ctrlRoutine
  );

  Some(CsrDataBlock {
    base,
    size: CsrBlockSize,
    ctrlRoutine: ctrlRoutine as usize
  })
}

/// Gets the address of `CsrProcessId` out of the machine code of the exported
/// `CsrGetProcessId`. Architecture-specific.
///
/// The work happens in two steps: first the bytes that carry the reference are located,
/// then those bytes are parsed and validated.
///
/// - On `x64` the reference sits at fixed offsets from `fnAddr`, so the bytes are simply
///   read there and the opcode is only checked as a guard.
///
/// - On `ARM64` the prologue is not fixed, so a window of code words is scanned and the
///   `adrp` + `ldr` pair is selected by opcode masks.
///
/// The located bytes are then parsed (`disp32` on `x64`, `imm21` and `imm12` on `ARM64`)
/// and checked: anything that does not match the expected pattern is rejected instead
/// of being interpreted, so the function reports "not found" rather than returning
/// a wrong address.
///
/// This is not disassembly. No instruction stream is decoded, no instruction boundaries
/// are determined, no mnemonics are produced — there is nothing to follow control flow
/// through. A single known pattern is located in raw bytes and read as plain data,
/// exactly like picking a value out of a binary file by its offset.
unsafe fn getCsrProcessIdAddress(fnAddr: usize) -> Option<usize>
{
  #[cfg(target_arch = "x86_64")]
  {
    // `x64`: `CsrGetProcessId` is a single `rip`-relative load of
    // `CsrProcessId` into `eax` — `8B 05 disp32`, followed by `C3` (`ret`).
    //
    // The address of `CsrProcessId` = (`fnAddr` + 6) + `sign_extend(disp32)`.
    //
    let bytes: &[u8] = unsafe { std::slice::from_raw_parts(fnAddr as *const u8, 8) };
    if bytes[0] != 0x8B || bytes[1] != 0x05 {
      eprintln!(
        "[csr] export x64: expected the `CsrProcessId` load (8B 05 ..), got {:02x} {:02x}",
        bytes[0], bytes[1]
      );
      return None;
    }
    let disp: i32 = i32::from_le_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]);
    Some(fnAddr.wrapping_add(6).wrapping_add(disp as usize))
  }

  #[cfg(target_arch = "aarch64")]
  {
    // `ARM64` `CsrGetProcessId` on `Win11` returns `CsrProcessId` through an
    // `adrp` + `ldr` pair:
    //   adrp x8, flag_page
    //   ldrb w8, [x8, #flag_off]     ; some byte flag
    //   cmp  w8, #0
    //   adrp x8, data_page
    //   ldr  x8, [x8, #data_off]     ; ← this loads `CsrProcessId`
    //   csel x0, x8, xzr, ne
    //   ret
    // The relevant pair is the `SECOND` `adrp`+`ldr` (a real `32/64-bit`
    // unsigned-offset load), not the leading `adrp`+`ldrb`. Scan a window
    // of code words for that pair; skip byte/halfword loads by matching
    // only LDR (W or X) opcodes.
    //
    // Scan window: 32 code words cover a hefty prologue (stack
    // protector, /GS, Spectre v2 mitigations, BTI landing pad) plus the
    // body we actually need. Bumping this has no cost.
    //
    let words: &[u32] = unsafe{ std::slice::from_raw_parts(fnAddr as *const u32, 32) };
    eprintln!(
      "[csr] export ARM64: words = {:08x} {:08x} {:08x} {:08x} {:08x} {:08x} {:08x} {:08x}",
      words[0], words[1], words[2], words[3],
      words[4], words[5], words[6], words[7]
    );

    for i in 0..(words.len() - 1)
    {
      let a: u32 = words[i];
      let l: u32 = words[i+1];

      // adrp xD: bits[31:24] = 1001_0000 and bits[28:24] = 10000.
      if (a & 0x9F000000) != 0x90000000 {
        continue;
      }
      let rd: u32 = a & 0x1F;
      let rn: u32 = (l >> 5) & 0x1F;
      if rn != rd {
        continue;
      }

      // Only accept unsigned-offset LDR of `32` or `64 bits`.
      //   ldr Wt, [Xn, #imm12] : `0xB9400000` mask `0xFFC00000`, scale 4
      //   ldr Xt, [Xn, #imm12] : `0xF9400000` mask `0xFFC00000`, scale 8
      // ldrb (`0x39400000`) / ldrh (`0x79400000`) won't match, so the
      // flag-byte load in the prologue is naturally skipped.
      let scale: usize = match l & 0xFFC00000 {
        0xB9400000 => 4usize,
        0xF9400000 => 8usize,
        _ => continue
      };

      let immlo: u64 = ((a >> 29) & 0x3) as u64;
      let immhi: u64 = ((a >> 5) & 0x7FFFF) as u64;
      let mut imm21: u64 = (immhi << 2) | immlo;
      if imm21 & (1u64 << 20) != 0 {
        imm21 |= !0u64 << 21;
      }
      let pageAddr: usize = (fnAddr & !0xFFFusize).wrapping_add((imm21 << 12) as usize);
      let imm12: usize = ((l >> 10) & 0xFFF) as usize;
      let addr: usize = pageAddr.wrapping_add(imm12 * scale);

      eprintln!(
        "[csr] export ARM64: matched adrp@{} + ldr@{} -> {:#x} (scale {})",
        i, i + 1, addr, scale
      );
      return Some(addr);
    }

    eprintln!("[csr] export ARM64: no adrp+ldr (32/64-bit) pair found");
    None
  }

  #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
  {
    let _: usize = fnAddr;
    eprintln!("[csr] export: not implemented for this architecture");
    None
  }
}

/// Locates the `CSR` data block (`PDB` or the exported `CsrGetProcessId`) and caches it.
pub fn resolveCsrDataBlock() -> ()
{
  CsrDataBlockAddress.get_or_init(|| {
    // Strategy 1: `PDB` symbol lookup.
    // 
    // Only worth trying on `x64` — on `Win11` `ARM64` `CsrServerApiRoutine` is
    // not exported and the public `PDB` doesn't carry it under any decoration,
    // so `SymFromName` always fails after a wasted network round-trip to `msdl`.
    // 
    // Skipped entirely there (see the cfg on `resolveCsrBlockViaPdb` and
    // the `dbghelp` block).
    //
    #[cfg(target_arch = "x86_64")]
    {
      if let Some(block) = unsafe{ resolveCsrBlockViaPdb() } {
        return Some(block);
      }
    }

    // Strategy 2: derive the base from the exported `CsrGetProcessId`.
    // 
    // Works on `ARM64` `Win11` and any other build where `PDB` symbols are unavailable.
    //
    if let Some(block) = unsafe{ resolveCsrBlockViaExport() } {
      return Some(block);
    }

    eprintln!("[csr] both strategies failed");
    None
  });
}

/// Child-side: zero the stale `CSR` data block, then re-run
/// `CsrClientConnectToServer` for `BASESRV` (`ServerId=1`) and `USERSRV`
/// (`ServerId=3`) against `\Sessions\{sid}\Windows`, and finally
/// `RtlRegisterThreadWithCsrss`.
///
/// Returns `true` only if every step succeeded. The caller should still
/// proceed even on `false` — the failure mode is the same as without this
/// fix (`ERROR_BROKEN_PIPE` on the data pipe), but logging the exact step
/// that failed helps diagnosing version-specific issues.
pub fn reconnectCsr() -> bool
{
  let block: CsrDataBlock = match CsrDataBlockAddress.get()
  {
    Some(Some(b)) => *b,
    _ =>
    {
      // Fallback: neither the `PDB` nor the exported `CsrGetProcessId`
      // located the `CSR` data block.
      // 
      // `ntdll` exports `RtlPrepareForProcessCloning` — the official counterpart
      // to the manual `CSR` fixup. Call it best-effort and report the `NTSTATUS`.
      // 
      // If it hangs (as it may, if it internally touches the still-broken `CSR` port),
      // the caller will see it never return — same failure mode as before this fallback.
      //
      eprintln!("[csr] block unresolved; trying RtlPrepareForProcessCloning");
      let status: i32 = unsafe{ RtlPrepareForProcessCloning() };
      eprintln!(
        "[csr] RtlPrepareForProcessCloning -> ntstatus={:#x}",
        status
      );
      return status >= 0;
    }
  };

  // Step 1: zero the entire `CSR` data block so `CsrInitOnceDone` goes back to `0`.
  unsafe{ ptr::write_bytes(block.base as *mut u8, 0, block.size); }

  // Step 2: build the per-session object directory `\Sessions\{sid}\Windows`.
  //
  // `CSRSS` is session-local; using `\Windows` connects to session 0 (services)
  // and any subsequent `Win32` call in an interactive session will fail.
  //
  let mut sessionId: u32 = 0;
  if unsafe{ ProcessIdToSessionId(currentProcessId(), &mut sessionId) } == 0
  {
    eprintln!(
      "[csr] ProcessIdToSessionId failed: {}",
      unsafe{ GetLastError() }
    );
    return false;
  }
  let objectDirectory: Vec<u16> =
    format!("\\Sessions\\{}\\Windows\0", sessionId)
      .encode_utf16()
      .collect();

  // Step 3a: connect to `BASESRV` (`ServerId=1`).
  // 
  // `ConnectionInfo` is the address of `kernelbase!CtrlRoutine`
  // (`8 bytes` on `x64`) — passed verbatim, no capture buffer.
  //
  let mut baseSrvInfo: *mut c_void = block.ctrlRoutine as *mut c_void;
  let mut calledFromServer: u8 = 0;
  let status1: i32 = unsafe
  {
    CsrClientConnectToServer(
      objectDirectory.as_ptr(),
      1,
      &mut baseSrvInfo as *mut _ as *mut c_void,
      8,
      &mut calledFromServer
    )
  };
  if status1 < 0
  {
    eprintln!(
      "[csr] CsrClientConnectToServer(BASESRV) failed: ntstatus={:#x}",
      status1
    );
    return false;
  }

  // Step 3b: connect to `USERSRV` (`ServerId=3`).
  // 
  // `ConnectionInfo` is a zeroed `0x240-byte` buffer
  // (matches what `kernel32!BasepConnect` does on first connect).
  //
  let mut userSrvInfo: [u8; 576] = [0u8; 0x240];
  let status2: i32 = unsafe
  {
    CsrClientConnectToServer(
      objectDirectory.as_ptr(),
      3,
      userSrvInfo.as_mut_ptr() as *mut c_void,
      0x240,
      &mut calledFromServer
    )
  };
  if status2 < 0
  {
    eprintln!(
      "[csr] CsrClientConnectToServer(USERSRV) failed: ntstatus={:#x}",
      status2
    );
    return false;
  }

  // Step 4: register the current thread with `CSRSS`.
  // 
  // This is the piece that was completely missing from the first attempt.
  //
  let status3: i32 = unsafe{ RtlRegisterThreadWithCsrss() };
  if status3 < 0
  {
    eprintln!(
      "[csr] RtlRegisterThreadWithCsrss failed: ntstatus={:#x}",
      status3
    );
    return false;
  }

  eprintln!(
    "[csr] reconnectCsr OK (sid={} base={:#x} size={} ctrl={:#x})",
    sessionId,
    block.base,
    block.size,
    block.ctrlRoutine
  );
  true
}

// =================================================================================================

/// Returns the base address of the module containing this function.
pub fn moduleBase() -> usize
{
  let mut module: Handle = ptr::null_mut();
  
  let found: i32 = unsafe
  {
    GetModuleHandleExW(
      ModuleHandleFromAddress,
      moduleBase as *const () as *const u16,
      &mut module
    )
  };
  
  if found == 0 {
    return 0;
  }
  
  module as usize
}

/// Reads the current thread's `errno` value.
pub fn readErrno() -> i32
{
  unsafe{ *_errno() }
}

/// Reads the last `Win32` error for the calling thread.
pub fn readOsError() -> Option<u32>
{
  Some(unsafe{ GetLastError() })
}

// =================================================================================================

/// Alignment that plain `malloc` is assumed to guarantee.
const MallocAlignment: usize = low::MinAlignment * 2;

thread_local!{
  /// Tracks pointers obtained via `_aligned_malloc`.
  static AlignedAllocations: std::cell::RefCell<std::collections::HashSet<usize>> =
    std::cell::RefCell::new(std::collections::HashSet::new());
}

/// Allocates `length` bytes via `malloc`.
pub fn allocate(length: usize) -> *mut c_void
{
  unsafe{ libc::malloc(length) }
}

/// Allocates `length` bytes with the requested alignment.
pub fn allocateAligned(length: usize, alignment: usize) -> Result<*mut c_void, String>
{
  if alignment <= MallocAlignment
  {
    let pointer: *mut c_void = unsafe{ libc::malloc(length) };
    if pointer.is_null() {
      return Err(format!("malloc failed for {} bytes", length));
    }
    return Ok(pointer);
  }

  let pointer: *mut c_void = unsafe{ libc::aligned_malloc(length, alignment) };
  if pointer.is_null()
  {
    return Err(format!(
      "_aligned_malloc failed for {} bytes at alignment {}",
      length, alignment
    ));
  }
  AlignedAllocations.with(|set| {
    set.borrow_mut().insert(pointer as usize);
  });
  Ok(pointer)
}

/// Frees a pointer previously returned by `allocate` / `allocateAligned`.
pub fn deallocate(pointer: *mut c_void) -> ()
{
  let wasAligned: bool =
    AlignedAllocations.with(|set| set.borrow_mut().remove(&(pointer as usize)));
  
  if wasAligned {
    unsafe{ libc::aligned_free(pointer) };
  } else {
    unsafe{ libc::free(pointer) };
  }
}

// =================================================================================================
