//! Zygote process orchestration.
//!
//! Platform-neutral glue over [`ipc::Transport`]:
//! 1. spawns the Main Zygote ([`initZygote`]),
//! 2. on entry into the zygote process — enters the platform's control
//!    loop ([`runAsZygoteNamed`]),
//! 3. supervises the Main Zygote from a separate thread
//!    ([`supervisorLoop`]),
//! 4. hands out clone handles to callers via [`ClonedZygote::getMeClone`].
//!
//! All IPC details are hidden behind the [`ipc::Transport`] trait.
// =================================================================================================
pub use crate::platform::ipc::{FFIRequest, FFIResponse};
use crate::platform::ipc::{RuntimeSide as RuntimeSideTrait, Transport as TransportTrait};
use crate::platform::ipc::ZygoteFlag;
use crate::platform::low;
use parking_lot::{Mutex, MutexGuard};
use std::cell::RefCell;
use std::env;
use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use std::thread;
// =================================================================================================

#[cfg(target_os = "linux")]
use crate::platform::ipc::linux as ipc;
#[cfg(target_os = "macos")]
use crate::platform::ipc::macos as ipc;
#[cfg(windows)]
use crate::platform::ipc::windows as ipc;

#[cfg(windows)]
pub use crate::platform::ipc::windows::runAsClone;
#[cfg(all(windows, feature = "autoInit"))]
use crate::platform::ipc::windows::CloneFlag;

// =================================================================================================

/* todo
    There are several possible directions for improvements and experiments:
    1. Pair work. The idea is simple - there is 1 zygote for cloning and 2 of its clones.
       Essentially, this is a pool of cloned zygotes. So there would be 3 of them in total.
       Basically, while one is working, another one is ready to take the hit right after it.
       This should significantly reduce the load in tasks where FFIs go one after another.
    1.1.
       (By the way, for restarting the main zygote this is very important —
       you don't have to create a new dirty one, and if one died — you can quickly clone
       a duplicate through fork() for duplication).
    2. Dynamic zygote warming. The idea is also simple - depending on the load,
       we increase or decrease the number of cloned zygotes.
       This can be done using different algorithms.
    3. Splitting the Runtime into 2 parts - where the main zygote as a process initially
       will not even see the main Runtime. Something like 2 programs inside one.
       But making 2 programs is not a great approach - there needs to be a single file.
       This can be implemented in different ways. The idea is simple -
       even if the main zygote does not use Runtime instructions,
       it still declares them and they exist inside,
       although they will never be used.
       In some way, exec() and ctor solve this, but this solution fully solves it.
*/

// =================================================================================================

/// Runtime-side handle to the Main Zygote.
/// 
/// Wraps the platform-specific handle (which already owns 
/// the child process — its `Drop` calls `process.kill()`).
pub struct ZygoteHandle
{
  /// Platform-specific handle to the Main Zygote.
  pub inner: ipc::ZygoteHandle
}

impl ZygoteHandle
{
  /// PID of the Main Zygote (used by the supervisor).
  pub fn pid(&self) -> u32
  {
    self.inner.base.process.id()
  }
}

/// Custom command used to launch the Main Zygote (host is not the `chillffi` executable).
/// The bootstrap server name is appended as the last argument.
pub static ZygoteLaunch: OnceLock<(std::ffi::OsString, Vec<std::ffi::OsString>)> = OnceLock::new();

/// Sets the zygote launch command; returns false if it was already set.
pub fn setZygoteCommand(program: std::ffi::OsString, args: Vec<std::ffi::OsString>) -> bool
{
  ZygoteLaunch.set((program, args)).is_ok()
}

/// Builds the launch `Command` of the Main Zygote: either the custom host
/// command ([`ZygoteLaunch`]) or the fallback re-exec of the current
/// executable with [`ZygoteFlag`].
///
/// Single place for every platform backend — the bootstrap server name
/// is appended by the caller as the last argument.
pub fn zygoteCommand() -> io::Result<Command>
{
  match ZygoteLaunch.get()
  {
    Some((program, args)) =>
    {
      let mut command: Command = Command::new(program);
      command.args(args);
      Ok(command)
    }
    None =>
    {
      let currentExe: PathBuf = env::current_exe()?;
      // todo Might fail if the path to the executable file
      //  is too long or there are no permissions?
      let mut command: Command = Command::new(currentExe);
      command.arg(ZygoteFlag);
      Ok(command)
    }
  }
}

static InitLock: Mutex<()> = Mutex::new(());

/// Lazy start: first FFI call brings the Main Zygote up if nobody did.
fn ensureZygote() -> io::Result<()>
{
  let _guard = InitLock.lock();
  if ZygoteState.get().is_some() {
    return Ok(());
  }

  // Without `autoInit` the host registers the launch command itself via
  // `setZygoteCommand` — the only manual-host setup there is.
  // 
  // The command's whole job is to enter the zygote loop
  // (`runAsZygoteNamed`), so nobody has to handle `ZygoteFlag` in the
  // re-executed binary: it never runs the host again by accident.
  #[cfg(not(feature = "autoInit"))]
  if ZygoteLaunch.get().is_none()
  {
    return Err(io::Error::other(
      "zygote launch command is not set: call `setZygoteCommand` when `autoInit` is disabled"
    ));
  }

  initZygote()
}

/// Global state of the active zygote with synchronized access.
pub static ZygoteState: OnceLock<Mutex<ZygoteHandle>> = OnceLock::new();

// =================================================================================================

/// RAII handle for a separate zygote clone process.
pub struct ClonedZygote
{
  /// Process PID.
  pub pid: u32,

  /// Platform-specific Runtime-side data endpoint.
  pub(super) data: ipc::RuntimeSide
}

impl ClonedZygote
{
  /// Requests a clone from the main zygote and returns its RAII handle.
  pub fn getMeClone() -> io::Result<Self>
  {
    ensureZygote()?;
    let mutex: &Mutex<ZygoteHandle> = ZygoteState.get().ok_or_else(|| {
      io::Error::new(io::ErrorKind::NotFound, "Zygote not initialized")
    })?;
    let guard: MutexGuard<ZygoteHandle> = mutex.lock();

    let bootstrap: ipc::Bootstrap =
      <ipc::Transport as TransportTrait>::sendSpawnClone(
        &guard.inner
      )
      .map_err(|e| {
        io::Error::new(
          io::ErrorKind::BrokenPipe,
          format!("SpawnClone failed: {e}")
        )
      })?;

    let pid: u32 =
      <ipc::Transport as TransportTrait>::bootstrapPid(
        &bootstrap
      );

    if pid == 0
    {
      drop(guard);
      return Err(io::Error::other(
        "Main zygote failed to create a clone (pid=0)"
      ));
    }

    let data: ipc::RuntimeSide =
      <ipc::Transport as TransportTrait>::runtimeConnect(
        bootstrap
      )?;

    Ok(Self { pid, data })
  }

  /// FFI call inside a specific clone.
  pub(crate) fn call(&self, request: FFIRequest) -> Result<FFIResponse, String>
  {
    self.data.send(request)?;
    self.data.recv()
  }
}

impl Drop for ClonedZygote
{
  /// When drop() is called, the clone is immediately killed,
  /// the main zygote is not affected.
  fn drop(&mut self) -> ()
  {
    low::killProcess(self.pid);
  }
}

// =================================================================================================

thread_local! {
  /// Zygote stack: each entry into ffi!{} puts a new zygote on top of the stack.
  pub static ZygoteStack: RefCell<Vec<ClonedZygote>> = const { RefCell::new(Vec::new()) };
}

/// RAII guard of the active zygote in the current thread's stack.
pub struct ZygoteGuard;

impl ZygoteGuard
{
  /// Adds a zygote to the stack and returns a guard for its lifetime.
  pub fn enter(zygote: ClonedZygote) -> Self
  {
    ZygoteStack.with(|stack| {
      stack.borrow_mut().push(zygote);
    });
    Self
  }
}

impl Drop for ZygoteGuard
{
  /// Removes exactly this zygote from the stack,
  /// and Rust automatically calls its drop(), killing the process.
  fn drop(&mut self) -> ()
  {
    ZygoteStack.with(|stack| {
      stack.borrow_mut().pop();
    });
  }
}

// =================================================================================================

/// Entry of the Main Zygote when the bootstrap name is passed explicitly (cdylib hosts).
pub fn runAsZygoteNamed(serverName: String) -> !
{
  <ipc::Transport as TransportTrait>::zygoteControlLoop(Some(serverName))
}

/// Eager zygote initialization: spawns the Main Zygote immediately and
/// starts the supervisor. Internal starter for the `autoInit` `#[ctor]`
/// entrypoint; in lazy mode [`ensureZygote`] calls it on the first `ffi!`
/// block. Manual hosts never call this — they only register the launch
/// command via [`setZygoteCommand`] and stay lazy.
///
/// Returns an error if the zygote is already initialized.
pub fn initZygote() -> io::Result<()>
{
  let inner: ipc::ZygoteHandle =
    <ipc::Transport as TransportTrait>::spawnZygote()?;

  let handle: ZygoteHandle = ZygoteHandle { inner };
  ZygoteState
    .set(Mutex::new(handle))
    .map_err(|_| {
      io::Error::new(io::ErrorKind::AlreadyExists, "Zygote already initialized")
    })?;
  thread::spawn(supervisorLoop);
  Ok(())
}

// =================================================================================================

/// Checks `argv` and enters the `zygote` role if this process was re-executed
/// as one: `ZygoteFlag` followed by the bootstrap server name →
/// [`runAsZygoteNamed`] (never returns); a bare `ZygoteFlag` without a name
/// cannot happen without manual interference, so the process exits.
/// 
/// On Windows the legacy `CloneFlag` re-exec path is handled as well.
/// Returns normally only in a regular host process.
///
/// The caller is the ctor entrypoint only: `zygoteEntrypoint` (`autoInit`) —
/// a manual host has no `argv`-dispatch at all, its launcher command enters
/// [`runAsZygoteNamed`] directly.
#[cfg(feature = "autoInit")]
fn dispatchZygoteArgv() -> ()
{
  let mut args: env::ArgsOs = env::args_os();
  args.next();
  if let Some(arg) = args.next()
  {
    if arg == ZygoteFlag
    {
      if let Some(serverName) = args.next()
      {
        let name: String = serverName
          .into_string()
          .unwrap_or_else(|s| s.to_string_lossy().into_owned());
        runAsZygoteNamed(name);
      } else
      { // If there was no name - then we silently terminate execution;
        // In fact, the name is always present, and such a thing cannot
        // happen without manually interfering with the mechanisms of operation.
        //
        // Therefore, this is implemented as an additional step, and we do not
        // report an error here because this is outside the scope of normal operation.
        std::process::exit(1)
      }
    }

    #[cfg(windows)]
    if arg == CloneFlag
    {
      runAsClone();
    }
  }
}

// =================================================================================================

/// Single entry point for zygote initialization in any binary (including tests).
/// Checks whether the process is running as a zygote; if so — switches to daemon mode,
/// otherwise — initializes the parent side.
#[cfg(feature = "autoInit")]
#[ctor::ctor(unsafe)]
fn zygoteEntrypoint() -> ()
{
  dispatchZygoteArgv();

  // Do this once to start the main zygote
  initZygote().expect("Failed to setup zygote");
}

// =================================================================================================

/// Supervisor: blocks on the death of the current zygote (`waitpid` /
/// `WaitForSingleObject` under the hood) and recreates it.
///
/// Separate thread — therefore [`ipc::Transport::spawnZygote`]
/// inside must go through `Command`, not `fork()`.
fn supervisorLoop() -> ()
{
  loop
  {
    let pidToWait: u32 = {
      let mutex: &Mutex<ZygoteHandle> = match ZygoteState.get()
      {
        Some(m) => m,
        None => return
      };
      mutex.lock().pid()
    };

    low::waitProcess(pidToWait);

    let mutex: &Mutex<ZygoteHandle> = ZygoteState.get().unwrap();
    let mut guard: MutexGuard<ZygoteHandle> = mutex.lock();
    if guard.pid() == pidToWait // Not recreated in parallel yet through call()
    {
      match initZygoteInner()
      {
        Ok(newHandle) =>
        {
          *guard = newHandle;
        }
        Err(_) =>
        {
          drop(guard);
          thread::sleep(std::time::Duration::from_millis(200));
        }
      }
    }
  }
}

/// Re-spawns the Main Zygote without re-initializing the [`ZygoteState`]
/// (used by the supervisor after a crash).
fn initZygoteInner() -> io::Result<ZygoteHandle>
{
  let inner: ipc::ZygoteHandle =
    <ipc::Transport as TransportTrait>::spawnZygote()?;
  Ok(ZygoteHandle { inner })
}

// =================================================================================================
