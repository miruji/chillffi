use super::*;
use std::env::temp_dir;
use std::fs::File;
use std::path::PathBuf;
use crate::platform::platformExt;
// ===============================================================================================

/// Checks that paths containing a slash are ignored.
#[test]
fn ignoresPathWithSlash() -> ()
{
  let resolver: PathResolver = PathResolver::default();
  assert_eq!(resolver.resolve(platformExt!("foo/bar")), None);
}

/// Checks that None is returned when the file is not found.
#[test]
fn returnsNoneWhenNotFound() -> ()
{
  let mut resolver: PathResolver = PathResolver::default();
  resolver.addPath("/nonexistent/dir");
  assert_eq!(resolver.resolve(platformExt!("libNope")), None);
}

/// Checks finding an existing file in the registered directories.
#[test]
fn findsExistingFile() -> ()
{
  let dir: PathBuf = temp_dir();
  let fileName: &str = platformExt!("chillffiTestResolve");
  File::create(dir.join(fileName)).unwrap();

  let mut resolver: PathResolver = PathResolver::default();
  resolver.addPath(&dir);

  let resolved: String = resolver.resolve(fileName).expect("should find file");
  assert!(resolved.ends_with(fileName));

  std::fs::remove_file(dir.join(fileName)).unwrap();
}

/// Checks resolving a file name via the global search path.
#[test]
fn globalRoundtrip() -> ()
{
  let dir: PathBuf = temp_dir();
  let fileName: &str = platformExt!("chillffiTestGlobal");
  File::create(dir.join(fileName)).unwrap();

  addGlobalSearchPath(&dir);
  let resolved: String = resolveGlobal(fileName).expect("should find via global");
  assert!(resolved.ends_with(fileName));

  std::fs::remove_file(dir.join(fileName)).unwrap();
}

// ===============================================================================================
