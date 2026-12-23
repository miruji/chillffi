use crate::ffi::errors::FFIError;
use crate::ffi::scope::FFIScope;
use crate::platform::LibmPath;
// =================================================================================================

/// `sqrt(4.0)` through the zygote clone of the given scope.
fn sqrtIn(scope: &FFIScope) -> Result<f64, FFIError>
{
  scope.scope().load(LibmPath)?.call("sqrt").arg::<f64>(4.0).result()
}

/// `FFIScope` held across `.await` on a single-threaded runtime: the future
/// never leaves its thread, so the `thread_local!` zygote stack it was
/// entered on stays the right one.
#[test]
fn scopeAcrossAwaitOnCurrentThread() -> ()
{
  let runtime: tokio::runtime::Runtime = tokio::runtime::Builder::new_current_thread()
    .build()
    .expect("tokio runtime");

  let (before, after): (f64, f64) = runtime
    .block_on(async {
      let scope: FFIScope = FFIScope::enter()?;
      let before: f64 = sqrtIn(&scope)?;
      tokio::task::yield_now().await;
      let after: f64 = sqrtIn(&scope)?;
      Ok::<_, FFIError>((before, after))
    })
    .expect("FFI call failed");

  assert_eq!(before, 2.0);
  assert_eq!(after, 2.0);
}

/// `tokio::spawn` on a multi-threaded runtime (the future must be `Send`):
/// the scope lives and dies inside one poll, never across an `.await`, so
/// every task may be resumed on any worker thread.
#[test]
fn scopeInsideOnePollOnMultiThread() -> ()
{
  const Tasks: usize = 32;

  let runtime: tokio::runtime::Runtime = tokio::runtime::Builder::new_multi_thread()
    .worker_threads(4)
    .build()
    .expect("tokio runtime");

  let results: Vec<f64> = runtime.block_on(async {
    let handles: Vec<_> = (0..Tasks)
      .map(|_| {
        tokio::spawn(async {
          let value: f64 = {
            let scope: FFIScope = FFIScope::enter()?;
            sqrtIn(&scope)?
          };
          tokio::task::yield_now().await;
          Ok::<_, FFIError>(value)
        })
      })
      .collect();

    let mut results: Vec<f64> = Vec::with_capacity(Tasks);
    for handle in handles
    {
      results.push(handle.await.expect("task panicked").expect("FFI call failed"));
    }
    results
  });

  assert!(results.iter().all(|value| *value == 2.0));
}

// =================================================================================================
