use crate::ffi::errors::FFIError;
use crate::ffi::scope::FFIScope;
use crate::platform::LibmPath;
use std::future::Future;
use std::pin::{pin, Pin};
use std::task::{Context, Poll, Waker};
// =================================================================================================

/// Compile-time check: fails to build if `FFIScope` becomes `Send` again.
///
/// With `T: !Send` only the first impl applies and `_` resolves to `()`;
/// with `T: Send` both apply and the inference is ambiguous.
trait AmbiguousIfSend<A>
{
  fn some() {}
}

// Fallback impl for all types, including `!Send` types.
impl<T: ?Sized> AmbiguousIfSend<()> for T {}

// Additional impl for `Send` types.
impl<T: ?Sized + Send> AmbiguousIfSend<u8> for T {}

// If `FFIScope` is `Send`, both impls apply and this const fails to compile.
const _: fn() = || {
  let _ = <FFIScope as AmbiguousIfSend<_>>::some;
};

// =================================================================================================

/// Minimal single-threaded executor (no dependencies).
fn blockOn<F: Future>(future: F) -> F::Output
{
  let mut cx: Context = Context::from_waker(Waker::noop());
  let mut future: Pin<&mut F> = pin!(future);
  loop
  {
    if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
      return value;
    }
  }
}

/// Returns `Pending` once, then `Ready` (like `yield_now`).
struct YieldNow(bool);

impl Future for YieldNow
{
  type Output = ();

  /// First poll returns `Pending` and wakes; the next poll returns `Ready`.
  fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()>
  {
    if self.0 { return Poll::Ready(()); }
    self.0 = true;
    cx.waker().wake_by_ref();
    Poll::Pending
  }
}

/// Calls `sqrt(4.0)` through the given `scope`.
fn sqrtIn(scope: &FFIScope) -> Result<f64, FFIError>
{
  scope.scope().load(LibmPath)?
    .call("sqrt")
    .arg::<f64>(4.0)
    .result()
}

/// Compile-time assertion that `T` is `Send`.
const fn assertSend<T: Send>(_: &T) {}

// =================================================================================================

/// A scope held across `.await` works while the future stays on one thread.
#[test]
fn scopeSurvivesAwaitOnOneThread() -> ()
{
  let result: (f64, f64) = blockOn(async
  {
    let scope: FFIScope = FFIScope::enter()?;
    
    let before: f64 = sqrtIn(&scope)?;
    YieldNow(false).await;
    let after: f64 = sqrtIn(&scope)?;
    
    Ok::<_, FFIError>((before, after))
  }).expect("FFI call failed");

  assert_eq!(result, (2.0, 2.0));
}

/// A scope that does not live across `.await` keeps the future `Send`
/// (so `tokio::spawn`-style executors still accept it).
#[test]
fn scopeInsideOnePollKeepsFutureSend() -> ()
{
  let future = async
  {
    let value: f64 = {
      let scope: FFIScope = FFIScope::enter()?;
      sqrtIn(&scope)?
    };
    YieldNow(false).await;
    Ok::<_, FFIError>(value)
  };
  assertSend(&future);

  assert_eq!(blockOn(future).expect("FFI call failed"), 2.0);
}

// =================================================================================================
