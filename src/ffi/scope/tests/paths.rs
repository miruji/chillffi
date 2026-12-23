use crate::ffi;
use crate::ffi::types::primitive::Pointer;
use crate::pathResolver::addGlobalSearchPath;
use crate::platform::platformExt;
// =================================================================================================

/// `Scope::load` resolves scope search paths before falling back to the
/// global ones. Two directories hold a file with the same name — the
/// global one holds garbage bytes, the scope one holds a real, valid
/// `.so` (reused from the `paths` example, built by `build.rs`). If the
/// global path won instead, the load below would fail with
/// `LibraryLoadFailed`, not succeed.
#[test]
fn scopePathBeatsGlobalPath() -> ()
{
  use std::fs;
  use std::env::temp_dir;

  let libName: &str = platformExt!("chillffiScopeVsGlobalPriority");

  let globalDir: std::path::PathBuf = temp_dir().join("chillffiGlobalPriorityTest");
  fs::create_dir_all(&globalDir).expect("create global test dir");
  fs::write(globalDir.join(libName), b"not a real shared library").expect("write garbage");
  addGlobalSearchPath(&globalDir);

  let scopeDir: std::path::PathBuf = temp_dir().join("chillffiScopePriorityTest");
  fs::create_dir_all(&scopeDir).expect("create scope test dir");
  let realSo: String = format!(
    "{}{}", env!("CARGO_MANIFEST_DIR"), platformExt!("/examples/paths/libprint")
  );
  fs::copy(realSo, scopeDir.join(libName))
    .expect("examples/paths must be built first (cargo build --examples / cargo test builds it too)");

  let result: Pointer = ffi!(|scope| {
    scope.addSearchPath(&scopeDir);
    let lib: Library = scope.load(libName)?;
    lib.call("print").arg("priority test\n").result() // todo It goes outside the test bounds
  }).expect("scope path should have taken priority over the global one");

  assert!(matches!(result, Pointer(0)));

  fs::remove_dir_all(&globalDir).ok();
  fs::remove_dir_all(&scopeDir).ok();
}

// =================================================================================================
