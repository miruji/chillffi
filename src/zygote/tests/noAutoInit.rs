// =================================================================================================

/// `init(Some(<dead command>))` must return an error, not hang:
/// the command starts and exits without reporting readiness.
#[test]
fn deadCommandReturnsError() -> ()
{
  let exe: std::path::PathBuf = std::env::current_exe().unwrap();
  let error: std::io::Error = crate::init(Some((
    exe.into_os_string(),
    vec![
      std::ffi::OsString::from("--exact"),
      std::ffi::OsString::from("no-such-test"),
      std::ffi::OsString::from("--quiet"),
    ],
  )))
  .expect_err("init with a dead command must return an error");

  assert!(
    error.to_string().contains("exited before it was ready"),
    "unexpected error: {error}"
  );
}

// =================================================================================================
