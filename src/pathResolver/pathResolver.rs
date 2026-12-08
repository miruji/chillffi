//! A path resolver for searching for files. Contains a global instance, but
//! a declaration inside `scope` can also be used for local lists.
// =================================================================================================
use parking_lot::RwLock;
use std::path::PathBuf;
use std::sync::OnceLock;
// =================================================================================================

/// A resolver that searches for files in a list of directories.
#[derive(Default)]
pub struct PathResolver
{
  /// List of directories to search for files.
  dirs: Vec<PathBuf>
}

impl PathResolver
{
  /// Adds a directory to the search path.
  pub fn addPath(&mut self, path: impl Into<PathBuf>) -> ()
  {
    self.dirs.push(path.into());
  }

  /// Resolves a file name by searching in the registered directories. 
  /// 
  /// Returns `None` if the name contains a path separator or the file is not found.
  pub fn resolve(&self, name: &str) -> Option<String>
  {
    if name.contains(std::path::is_separator) { return None; }
    self.dirs.iter()
      .map(|dir| dir.join(name))
      .find(|p| p.exists())
      .map(|p| p.to_string_lossy().into_owned())
  }
}

// =================================================================================================

/// Global singleton holding the shared path resolver.
static GlobalPaths: OnceLock<RwLock<PathResolver>> = OnceLock::new();

/// Adds a directory to the global search path, initializing the resolver if not already present.
pub fn addGlobalSearchPath(path: impl Into<PathBuf>) -> ()
{
  GlobalPaths.get_or_init(|| RwLock::new(PathResolver::default()))
    .write()
    .addPath(path);
}

/// Resolves a file name using the global search path. 
/// 
/// Returns `None` if the global resolver is not initialized or the file is not found.
pub fn resolveGlobal(name: &str) -> Option<String>
{
  GlobalPaths.get()?
    .read()
    .resolve(name)
}

// =================================================================================================
