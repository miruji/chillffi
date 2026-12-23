//! `Main zygote` process orchestration.
//!
//! Platform-neutral glue over [`ipc::Transport`]:
//! 1. spawns the `Main zygote` ([`initZygote`]),
//! 2. on entry into the `Main zygote` process — enters the platform's control
//!    loop ([`dispatchZygoteEnv`]),
//! 3. supervises the `Main zygote` from a separate thread
//!    ([`supervisorLoop`]),
//! 4. hands out `Zygote clone` handles to callers via [`ClonedZygote::getMeClone`].
//!
//! All `IPC` details are hidden behind the [`ipc::Transport`] trait.
// =================================================================================================
use crate::platform::ipc::{FFIRequest, FFIResponse};
use crate::ffi::errors::FFIError;
use crate::platform::ipc::{RuntimeSide as RuntimeSideTrait, Transport as TransportTrait};
use crate::platform::ipc::ZygoteEnv;
use crate::platform::low;
use parking_lot::{Mutex, MutexGuard};
use std::cell::RefCell;
use std::env;
use std::io;
use std::marker::PhantomData;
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

// =================================================================================================

/* todo
    There are several possible directions for improvements and experiments:
    1. Pair work. The idea is simple - there is 1 `Main zygote` for cloning and 2 of its `Zygote clone`s.
       Essentially, this is a pool of `Zygote clone`s. So there would be 3 of them in total.
       Basically, while one is working, another one is ready to take the hit right after it.
       This should significantly reduce the load in tasks where FFIs go one after another.
    1.1.
       (By the way, for restarting the `Main zygote` this is very important —
       you don't have to create a new dirty one, and if one died — you can quickly clone
       a duplicate through `fork()` for duplication).
    2. Dynamic `Zygote clone` warming. The idea is also simple - depending on the load,
       we increase or decrease the number of `Zygote clone`s.
       This can be done using different algorithms.
    3. Splitting the `Runtime` into 2 parts - where the `Main zygote` as a process initially
       will not even see the main `Runtime`. Something like 2 programs inside one.
       But making 2 programs is not a great approach - there needs to be a single file.
       This can be implemented in different ways. The idea is simple -
       even if the `Main zygote` does not use `Runtime` instructions,
       it still declares them and they exist inside,
       although they will never be used.
       In some way, `exec()` and `ctor` solve this, but this solution fully solves it.
*/

// =================================================================================================

/// `Runtime`-side handle to the `Main zygote`.
/// 
/// Wraps the platform-specific handle (which already owns 
/// the child process — its `Drop` calls `process.kill()`).
struct ZygoteHandle
{
  /// Platform-specific handle to the `Main zygote`.
  pub inner: ipc::ZygoteHandle
}

impl ZygoteHandle
{
  /// `PID` of the `Main zygote` (used by the supervisor).
  pub fn pid(&self) -> u32
  {
    self.inner.base.process.id()
  }
}

/// Custom command used to launch the `Main zygote`.
/// 
/// The `bootstrap` server name is passed in the [`ZygoteEnv`] env variable.
static ZygoteLaunch: OnceLock<(std::ffi::OsString, Vec<std::ffi::OsString>)> = OnceLock::new();

/// Builds the launch `Command` of the `Main zygote`: either the custom host
/// command ([`ZygoteLaunch`]) or the fallback `re-exec` of the current
/// executable.
///
/// Single place for every platform backend — the `bootstrap` server name goes
/// into the env variable the `Main zygote` reads.
pub fn zygoteCommand(serverName: &str) -> io::Result<Command>
{
  let mut command: Command = match ZygoteLaunch.get()
  {
    Some((program, args)) =>
    {
      let mut command: Command = Command::new(program);
      command.args(args);
      command
    }
    None =>
    {
      let currentExe: PathBuf = env::current_exe()?;
      // todo Might fail if the path to the executable file
      //  is too long or there are no permissions?
      let command: Command = Command::new(currentExe);
      command
    }
  };

  command.env(ZygoteEnv, serverName);

  Ok(command)
}

/// Global state of the active `Main zygote` with synchronized access.
static ZygoteState: OnceLock<Mutex<ZygoteHandle>> = OnceLock::new();

// =================================================================================================

/// RAII handle for a separate `Zygote clone` process.
pub struct ClonedZygote
{
  /// Process `PID`.
  pub pid: u32,

  /// Platform-specific `Runtime`-side data endpoint.
  pub(super) data: ipc::RuntimeSide
}

impl ClonedZygote
{
  /// Requests a `Zygote clone` from the `Main zygote` and returns its RAII handle.
  /// 
  /// Does not create the `Main zygote`: if it does not exist yet, the call
  /// fails — see [`init`].
  pub fn getMeClone() -> Result<Self, FFIError>
  {
    let mutex: &Mutex<ZygoteHandle> = ZygoteState.get().ok_or_else(|| {
      FFIError::ZygoteNotInitialized(
        "call `chillffi::init()` at startup (the `autoInit` feature does it before `main`)"
          .to_string()
      )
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
      return Err(FFIError::Other(
        "`Main zygote` failed to create a `Zygote clone` (pid=0)".to_string()
      ));
    }

    let data: ipc::RuntimeSide =
      <ipc::Transport as TransportTrait>::runtimeConnect(
        bootstrap
      )?;

    Ok(Self { pid, data })
  }

  /// FFI call inside a specific `Zygote clone`.
  pub(crate) fn call(&self, request: FFIRequest) -> Result<FFIResponse, String>
  {
    self.data.send(request)?;
    self.data.recv()
  }
}

impl Drop for ClonedZygote
{
  /// When `drop()` is called, the `Zygote clone` is immediately killed,
  /// the `Main zygote` is not affected.
  fn drop(&mut self) -> ()
  {
    low::killProcess(self.pid);
  }
}

// =================================================================================================

thread_local! {
  /// Zygote stack: each entry into ffi!{} puts a new `Zygote clone` on top of the stack.
  pub static ZygoteStack: RefCell<Vec<ClonedZygote>> = const { RefCell::new(Vec::new()) };
}

/// RAII guard of the active `Zygote clone` in the current thread's stack.
///
/// Deliberately `!Send` and `!Sync`: the guard is bound to the thread that
/// created it and is not intended to be shared between threads. The stack is
/// `thread_local!`, and `drop` pops the stack of the thread it runs on.
/// Moving the guard to another thread would pop that thread's own
/// `Zygote clone` instead of the one it pushed, killing the wrong clone
/// and leaving the original in the old thread's stack.
pub struct ZygoteGuard(PhantomData<*const ()>);

impl ZygoteGuard
{
  /// Adds a `Zygote clone` to the stack and returns a guard for its lifetime.
  pub fn enter(zygote: ClonedZygote) -> Self
  {
    ZygoteStack.with(|stack| {
      stack.borrow_mut().push(zygote);
    });
    Self(PhantomData)
  }
}

impl Drop for ZygoteGuard
{
  /// Removes exactly this `Zygote clone` from the stack,
  /// and Rust automatically calls its `drop()`, killing the process.
  fn drop(&mut self) -> ()
  {
    ZygoteStack.with(|stack| {
      stack.borrow_mut().pop();
    });
  }
}

// =================================================================================================

/// Removes the `Main zygote` marker from this process's environment.
///
/// The single cleanup policy for every backend: each freshly created `Zygote clone`
/// calls it before serving the first request — the `fork()` child
/// (`linux.rs`, `macos.rs`) or the `RtlCloneUserProcess` continuation
/// (`windows.rs`). These are the only moments where the process is guaranteed
/// to have a single thread, so touching the environment is sound.
pub fn dropZygoteMarker() -> ()
{
  // SAFETY: the caller is a process with a single thread - see the note
  // above - so the environment is not read concurrently.
  unsafe { env::remove_var(ZygoteEnv); }
}

/// Creates the `Main zygote`: spawns it and starts the supervisor.
///
/// With the `autoInit` feature the `#[ctor]` entrypoint calls it before
/// `main()`.
/// 
/// Without the `autoInit` feature [`init`] calls it, right after
/// [`dispatchZygoteEnv`]. Returns an error if the `Main zygote` is already
/// initialized.
fn initZygote() -> io::Result<()>
{
  let inner: ipc::ZygoteHandle =
    <ipc::Transport as TransportTrait>::spawnZygote()?;

  let handle: ZygoteHandle = ZygoteHandle { inner };
  ZygoteState
    .set(Mutex::new(handle))
    .map_err(|_| {
      io::Error::new(io::ErrorKind::AlreadyExists, "`Main zygote` already initialized")
    })?;
  thread::spawn(supervisorLoop);
  Ok(())
}

// =================================================================================================

/// The single entry point of a host without `autoInit`.
///
/// Call it as early as possible (the first line of `main`, or the module
/// import in a port): the earlier it is called, the cleaner the process
/// image the `Main zygote` inherits. In a process started as the `Main zygote` it
/// never returns; in a host it creates the `Main zygote`. Repeated calls are
/// harmless.
///
/// `launch`: command that starts the `Main zygote`; `None` — `re-exec` of the
/// current executable. The `bootstrap` server name reaches the spawned process
/// in the `ChillffiZygote` env variable.
///
/// A custom command must start a process that calls `init` itself: it sees the
/// variable and becomes the `Main zygote`. If that process exits before it is
/// ready, `init` returns an error. If it stays alive without calling `init`,
/// `init` keeps waiting.
pub fn init(launch: Option<(std::ffi::OsString, Vec<std::ffi::OsString>)>) -> io::Result<()>
{
  if let Some(command) = launch {
    let _: Result<(), _> = ZygoteLaunch.set(command);
  }

  dispatchZygoteEnv();

  if ZygoteState.get().is_some() {
    return Ok(());
  }
  initZygote()
}

// =================================================================================================

/// Enters the `Main zygote` role if this process was started as the `Main zygote`.
///
/// The environment marker determines the `Main zygote` role; host arguments are
/// ignored.
/// 
/// Returns normally only in a regular host process.
///
/// Two callers:
/// - the `ctor` entrypoint (`autoInit` feature) — runs it before `main()`;
/// - [`init`] (`autoInit` disabled) — the first line of the host's `main()`.
fn dispatchZygoteEnv() -> ()
{
  if let Some(serverName) = env::var_os(ZygoteEnv)
  {
    let name: String = match serverName.into_string()
    {
      Ok(name) => name,
      Err(_) =>
      { // If the name is broken - then we silently terminate execution;
        // In fact, the name is always present, and such a thing cannot
        // happen without manually interfering with the mechanisms of operation.
        //
        // Therefore, this is implemented as an additional step, and we do not
        // report an error here because this is outside the scope of normal operation.
        std::process::exit(1)
      }
    };

    <ipc::Transport as TransportTrait>::zygoteControlLoop(name);
  }
}

// =================================================================================================

/// Single entry point for `Main zygote` initialization in any binary (including tests).
/// Checks whether the process is running as the `Main zygote`; if so — switches to daemon mode,
/// otherwise — initializes the parent side.
#[cfg(feature = "autoInit")]
#[ctor::ctor(unsafe)]
fn zygoteEntrypoint() -> ()
{
  dispatchZygoteEnv();

  // Do this once to start the `Main zygote`.
  initZygote().expect("Failed to setup `Main zygote`");
}

// =================================================================================================

/// Supervisor: blocks on the death of the current `Main zygote` (`waitpid` /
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
    if guard.pid() == pidToWait // Not recreated in parallel yet through `call()`.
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
    
    //
  }
}

/// Re-spawns the `Main zygote` without re-initializing the [`ZygoteState`]
/// (used by the supervisor after a crash).
fn initZygoteInner() -> io::Result<ZygoteHandle>
{
  let inner: ipc::ZygoteHandle =
    <ipc::Transport as TransportTrait>::spawnZygote()?;
  Ok(ZygoteHandle { inner })
}

// =================================================================================================
