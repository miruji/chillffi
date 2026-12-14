// =================================================================================================
//! This is the single point for running all examples.
//!
//! `cargo` builds every `examples/<name>/main.rs` as its own example target, but none
//! of them is started directly: this runner builds and runs each one through a
//! nested `cargo run --example <name>`, so the invocation is identical to a manual
//! one (including `build.rs`, which compiles the C helper libraries next to their
//! sources before the example starts).
//!
//! Run:
//!
//! - `cargo ex <name>`: A single example with its output;
//!
//! - `cargo exs`: All examples in a row, briefly;
//!
//! - `cargo exv`: All examples in a row, but with the full output of each.
//!
//! The `ex` alias (in `.cargo/config.toml`) expands to `run --example run --`,
//! so the example name arrives in `argv[1]`; `exs` and `exv` add `--all`
//! and `--verbose`.
//!
//! The nested `cargo` uses the same `target-dir` and the same profile as the
//! outer `cargo run`, so everything is built once and reused: the outer pass
//! compiles the library and this runner, every nested pass compiles only its
//! own example.
// =================================================================================================
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, ExitCode, ExitStatus};
// =================================================================================================

/// Flag that runs every example.
const AllFlag: &str = "--all";

/// Flag that prints the full output of every example.
const VerboseFlag: &str = "--verbose";

/// How to show the output of an example.
enum Output
{
  /// Stream to the console as is.
  Stream,
  
  /// Capture: the console shows the status only, the output on failure.
  Capture
}

fn main() -> ExitCode
{
  // 1. Mode: `--all` runs every example, otherwise — a single one by name.
  let args: Vec<String> = env::args().skip(1).collect();

  let all: bool = args.iter().any(|arg| arg == AllFlag);
  let verbose: bool = args.iter().any(|arg| arg == VerboseFlag);

  if all {
    return runAll(verbose);
  }

  let Some(name) = args.first().filter(|name| !name.is_empty()) else
  {
    eprintln!("usage: cargo ex <example-name> | cargo exs | cargo exv");
    return ExitCode::from(2);
  };

  println!("example: {name}");

  // 2. The example itself.
  match runExample(name, Output::Stream)
  {
    Ok(()) => ExitCode::SUCCESS,
    Err(error) =>
    {
      eprintln!("{error}");
      ExitCode::FAILURE
    }
  }
}

/// Runs all examples one by one: `cargo exs` (briefly) or `cargo exv` (with output).
///
/// A failing example does not interrupt the run: the summary for all examples
/// is printed at the end.
///
/// Output: by default (`cargo exs`) — statuses only, like `cargo test`: the
/// example output is captured and printed only if the example fails.
/// With `--verbose` (`cargo exv`) — the output goes to the console as is:
/// this is the `CI` mode, where the log shows exactly which example stalled.
fn runAll(verbose: bool) -> ExitCode
{
  // 1. All examples: `examples/<name>/main.rs`, in alphabetical order.
  let names: Vec<String> = exampleNames();

  if names.is_empty()
  {
    eprintln!("No examples found in {}", examplesDir().display());
    return ExitCode::FAILURE;
  }

  println!("\nrunning {} examples:", names.len());
  // Empty line after the header — the same in both modes.
  println!();

  let mut failed: Vec<String> = Vec::new();

  for name in &names
  {
    let output: Output = if verbose { Output::Stream } else { Output::Capture };

    match runExample(name, output)
    {
      Ok(()) => println!("example {name} ... ok"),
      Err(error) =>
      {
        println!("example {name} ... FAILED");
        println!("{error}");
        failed.push(name.clone());
      }
    }

    if verbose {
      // Empty line — a separator between examples.
      println!();
    }
  }

  let passed: usize = names.len() - failed.len();

  if !verbose {
    // Empty line before the summary: the brief mode has no separators
    // between examples.
    println!();
  }

  if failed.is_empty()
  {
    println!("example result: ok. {passed} passed; 0 failed\n");
    return ExitCode::SUCCESS;
  }

  println!("failures:\n");

  for name in &failed {
    println!("    {name}");
  }

  println!("example result: FAILED. {passed} passed; {} failed\n", failed.len());
  ExitCode::FAILURE
}

/// Names of the examples: subdirectories of `examples/` that contain `main.rs`.
///
/// The `platform` directory is a shared module (`mod.rs`), not an example,
/// so it — like any other directory without `main.rs` — is not listed.
fn exampleNames() -> Vec<String>
{
  let mut names: Vec<String> = Vec::new();

  let Ok(entries) = fs::read_dir(examplesDir()) else {
    return names;
  };

  for entry in entries.flatten()
  {
    let path: PathBuf = entry.path();

    if path.is_dir() && path.join("main.rs").exists()
    {
      if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
        names.push(name.to_string());
      }
    }
    
    //
  }

  names.sort();
  names
}

// =================================================================================================

/// Root of the package (`Cargo.toml` of the crate).
fn rootDir() -> PathBuf
{
  PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Directory with the examples.
fn examplesDir() -> PathBuf
{
  rootDir().join("examples")
}

// =================================================================================================

/// Builds and runs a single example through a nested `cargo run`.
///
/// `Output::Stream` — the output goes to the console as is: everything is
/// visible, including a stalled example (the `CI` mode). `Output::Capture` —
/// the output is captured and shown only if the example fails (the brief
/// mode, like `cargo test`).
fn runExample(name: &str, output: Output) -> Result<(), String>
{
  // `CARGO` points at the `cargo` that started this runner; a direct binary
  // launch falls back to `PATH`.
  let cargo: String = env::var("CARGO").unwrap_or_else(|_| "cargo".into());

  let mut command: Command = Command::new(&cargo);
  command
    // `--quiet` hides the `Compiling`/`Finished` noise: warnings and errors
    // still come through.
    .args(["run", "--quiet", "--example", name])
    .current_dir(rootDir());

  // The jobserver of the parent `cargo` is already closed by the time this
  // runner executes — the nested build must work on its own, otherwise it
  // stalls waiting for a free job token.
  command.env_remove("CARGO_MAKEFLAGS");
  command.env_remove("MAKEFLAGS");

  match output
  {
    Output::Stream =>
    {
      let status: std::io::Result<ExitStatus> = command.status();

      match status
      {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("cargo run --example {name}: {status}")),
        Err(error) => Err(format!("failed to run cargo run --example {name}: {error}")),
      }
    }
    Output::Capture =>
    {
      let output: std::io::Result<std::process::Output> = command.output();

      let Ok(output) = output else {
        return Err(format!("failed to run cargo run --example {name}"));
      };

      if output.status.success() {
        return Ok(());
      }

      // The example output is part of the error message: the brief mode has
      // nothing else to show, so it must not be lost.
      let stdout: String = String::from_utf8_lossy(&output.stdout).into_owned();
      let stderr: String = String::from_utf8_lossy(&output.stderr).into_owned();

      let mut message: String = format!("cargo run --example {name}: {}", output.status);

      for stream in [&stdout, &stderr]
      {
        let text: &str = stream.trim_end();

        if !text.is_empty() {
          message.push('\n');
          message.push_str(text);
        }
      }

      Err(message)
    }
  }
}

// =================================================================================================
