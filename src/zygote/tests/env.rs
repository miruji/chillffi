// =================================================================================================

/// Helper for [`envMarkerDecidesTheZygoteRole`]: prints a marker and finishes
/// normally — it must run only in a regular host process.
#[test]
fn regularHostMarker() -> ()
{
  println!("chillffiRegularHost");
}

/// The `Main zygote` role is decided by the env marker alone:
/// the arguments of the host are not inspected at all.
#[test]
fn envMarkerDecidesTheZygoteRole() -> ()
{
  // -----------------------------------------------------------------------------------------------
  
  let exe: std::path::PathBuf = std::env::current_exe().unwrap();

  // -----------------------------------------------------------------------------------------------
  // The marker alone puts the process into the `Main zygote` role: it never
  // reaches the test body and fails to connect to a non-existent server.
  
  let marked: std::process::Output = std::process::Command::new(&exe)
    .args(["--exact", "zygote::tests::env::regularHostMarker", "--nocapture"])
    .env(crate::platform::ipc::ZygoteEnv, "no-such-bootstrap-server")
    .output()
    .unwrap();

  assert!(
    !marked.status.success(),
    "a marked process must enter the `Main zygote` role, not run the test"
  );
  assert!(
    !String::from_utf8_lossy(&marked.stdout).contains("chillffiRegularHost"),
    "a marked process must not reach the test body"
  );
  
  // -----------------------------------------------------------------------------------------------
  // Without the marker the process stays a regular host, whatever
  // its arguments are (`__zygote` was the flag of the former `argv` scheme).
  
  let stray: std::process::Output = std::process::Command::new(&exe)
    .args(["--exact", "zygote::tests::env::regularHostMarker", "--nocapture"])
    .arg("__zygote")
    .output()
    .unwrap();

  assert!(
    stray.status.success(),
    "a stray `__zygote` in the arguments must not disturb a regular host"
  );
  assert!(
    String::from_utf8_lossy(&stray.stdout).contains("chillffiRegularHost"),
    "the host must run the test normally"
  );

  // -----------------------------------------------------------------------------------------------
}

// =================================================================================================
