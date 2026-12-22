<img src="logo.svg" width="148" align="left" hspace="18" alt="chillffi logo">

### chillffi
A Framework for Simple, Isolated, Dynamic FFI in Rust

[![Crates.io](https://img.shields.io/crates/v/chillffi.svg)](https://crates.io/crates/chillffi)
[![Documentation](https://docs.rs/chillffi/badge.svg)](https://docs.rs/chillffi)
[![License: FCL](https://img.shields.io/badge/License-FCL-blue.svg)](LICENSE.md)
[![Contributing](https://img.shields.io/badge/Contributing-Guidelines-blueviolet.svg)](CONTRIBUTING.md)
[![Security](https://img.shields.io/badge/Security-Policy-slategray.svg)](SECURITY.md)

---

`chillffi` allows dynamically loading `C ABI-compatible libraries`
and calling their functions at runtime, `isolating each FFI call in a separate process`.
If third-party native code crashes or corrupts memory,
the failure is contained within the isolated process,
keeping your main Rust application running.

---

### ✨ Features

| Feature                                                    | Status                                                                              |
|------------------------------------------------------------|-------------------------------------------------------------------------------------|
| Native FFI execution                                       | ✅ Not a VM, not large in size, and does not require large dependencies.             |
| IPC                                                        | ✅ `ipc-channel` provides serialization and is implemented for different platforms.  |
| Startup speed                                              | ✅ The Zygote model does not retain garbage and uses a fast `fork` for each FFI.     |
| Multithreading and async                                   | ✅ Does not break with multithreading and async.                                     |
| [Crash isolation](examples/isolation/main.rs)              | ✅ A separate process for FFI that does not break your Runtime.                      |
| [Scope](examples/simple/main.rs)                           | ✅ Scope for FFI execution areas (`ffi!`); so that they are short and do not escape. |
| [Retained Scope](examples/retainedScope/main.rs)           | ✅ Temporary retention of the FFI scope for dynamic systems.                         |
| [Dynamic loading](examples/library/main.rs)                | ✅ `libffi` is simple, stable, cross-platform, and small in size.                    |
| [Path resolver](examples/paths/main.rs)                    | ✅ Global, scope-level, and direct path resolver for libraries.                      |
| [Static FFI](examples/simple/main.rs)                      | ✅ Through Rust code.                                                                |
| [Dynamic FFI](examples/library/main.rs)                    | ✅ On-the-fly function calls without the need to compile static C bindings.          |
| [Static structures](examples/reprStruct/main.rs)           | ✅ `repr` structures.                                                                |
| [Dynamic structures](examples/dynamicStruct/main.rs)       | ✅ Reading and writing structures with arbitrary layouts.                            |
| [Pointer-based structures](examples/dynamicStruct/main.rs) | ✅ Support for passing structures through pointers.                                  |
| [By-value structures](examples/byValueStruct/main.rs)      | ✅ Support for passing structures by value.                                          |
| [Allocation handling](examples/memory/main.rs)             | ✅ Allocation of a memory region for FFI.                                            |
| [Callbacks](examples/callback/main.rs)                     | ✅ Passing closures as C functions (`callback!`).                                    |
| [Signals](examples/callPointer/main.rs)                    | ✅ Working with signals and calling pointers (`callvPointer`, `callPointer`).        |
| [Errno Policy](examples/errno/main.rs)                     | ✅ Configuring `errno` reading at the call, scope, or global level.                  |
| [String data types](examples/strings/main.rs)              | ✅ String (`""`), CString (`c""`), RawString (`b""`).                                |
| [Variadic arguments](examples/variadic/main.rs)            | ✅ Support for variable arguments in function calls.                                 |
| Sandbox (FS protection)                                    | ⏳ [#45](https://github.com/rts-lang/chillffi/issues/45)                             |
| Libraries from bytes                                       | ⏳ [#42](https://github.com/rts-lang/chillffi/issues/42)                             |

Examples are taken from the [examples](examples) folder.

The tests there are divided by features, and inside there are different usage variations.

You can also run them via:

- `cargo ex <example>`: Run a specific example with its output;
- `cargo exs`: Run all examples in a row, briefly;
- `cargo exv`: Run all examples in a row, but with the full output from each.

> [!IMPORTANT]
>
> Examples and tests require using the `autoInit` flag by default: `#[ctor]` runs
> the `Main zygote` before the call to `main()`, so they do not require any additional explicit setup.
>
> The `--no-default-features` flag is not intended for them and you will get skips or an error.
> This is done intentionally, because it is a narrower scenario than the usual one.

---

### 📦 Installation

Add the dependency to `Cargo.toml`.

For details on build flags, see [CONTRIBUTING.md](CONTRIBUTING.md#-build-flags).

| Platforms         | Status                                                  |
|-------------------|---------------------------------------------------------|
| Linux (glibc)     | ✅ Ubuntu 24.04 / 26.04 (x86_64 & ARM64) |
| Linux (musl)      | ✅ Alpine 3.25 (x86_64 & ARM64)          |
| macOS             | ✅ macOS 15 / 26 (Intel & Apple Silicon)                 |
| Windows (MSVC)    | ✅ Windows Server 2025 (x86_64) and Windows 11 ARM       |
| Windows (GNU)     | ❌ `libffi-sys` has no vendored build for this toolchain |
| WASM              | ⏳ [#43](https://github.com/rts-lang/chillffi/issues/43) |
| Bare metal        | ⏳ [#44](https://github.com/rts-lang/chillffi/issues/44) |
| Build as `cdylib` | ❌                                                       |

> **Supported architectures only:** `x86_64` and `aarch64` on the platforms above.
> Other architectures (e.g. `x86`, `arm`, `riscv64`, …) are not supported.
>
> `32-bit` is not supported because the framework targets only `64-bit` and
> modern architectures — they can be checked and are used more widely.
>
> All because verification is done through GitHub `CI`, and there are no other platforms there.
> If you need other platforms — that is separate work and research.

---

### 🚀 Quick Start

Example of a safe call to the `sqrt` function from the system library `libm.so.6` 
using the `ffi!{}` macro and explicit typing:
```rust
fn main() -> ()
{
  // Perform an FFI call inside an isolated context using a macro.
  let result: f64 = ffi!(|scope| {
    // Dynamically load the system library.
    let libm: Library = scope.load("libm.so.6")?;
  
    // Call the `sqrt` function, specifying the expected return type.
    libm.call("sqrt").arg::<f64>(4.0).result()
    
    // Here `libm` will be automatically cleared due to `drop()` when exiting the closure.
    // You can also do this manually via `drop(libm)` or `libm.unload()?`.
  }).expect("FFI call failed");

  // Process the typed result
  println!("sqrt(4.0) = {}", result);
  assert!((result - 2.0).abs() < f64::EPSILON, "sqrt(4.0) != 2.0");
}
```

Example of a memory-sensitive call to the `clock_gettime` function 
from the system library `libc.so.6` using `AllocatedMemory`:
```rust
fn main() -> ()
{
  // `clock_gettime(CLOCK_REALTIME, &timespec)` — struct out-param via `Alloc`/`ReadMemory`,
  // the case a plain `Pointer` can't cover on its own.
  let (secs, nanos): (i64, i64) = ffi!(|scope| {
    let libc: Library = scope.load("libc.so.6")?;

    // `struct timespec { time_t tv_sec; long tv_nsec; }` — `16 bytes` on `x86_64 Linux`.
    let mem: AllocatedMemory = scope.alloc(16)?;

    libc.call("clock_gettime")
      .arg::<i32>(0 /* CLOCK_REALTIME */)
      .arg(mem.asPointer())
      .void()?;

    let bytes: Vec<u8> = mem.read()?;
    drop(mem);

    let secs: i64 = i64::from_ne_bytes(bytes[0..8].try_into().unwrap());
    let nanos: i64 = i64::from_ne_bytes(bytes[8..16].try_into().unwrap());
    Ok((secs, nanos))
  }).expect("clock_gettime failed");

  println!("clock_gettime(CLOCK_REALTIME) = {}.{:09}", secs, nanos);
}
```

---

### ⚡ Why is this convenient

In general practice, we are used to doing it like in Python
and other programming languages - precisely specifying all the wrappers for FFI.
After which we observe how FFI still crashes anyway
and the libraries are not built, and the code does not work.

This is all because FFI requires a manual bridge and it is not always possible to make one.

`chillffi` works on a different principle - you can write any FFI code inside isolated blocks.
Because FFI should not be scattered throughout your code - this is an unsafe approach.
Therefore, we write it in isolation and preferably briefly, only when necessary.

Since everything is located in isolated processes -
we do not damage the main runtime in any way and do not touch your code.
All FFI requests work in a sterile manner and
in case of errors will clearly let you know about it.
You can also simply ignore them if you want.

As a result, we can freely and simply write:
- Test code
- Educational code
- FFI bridges
- Dynamic programming languages
- Game engines
- Reactive systems and dynamic systems
- And many other things

This is also different from the WASM approach - because we preserve a true native execution here.

---

### 🛠️ How it works

1. Before your code starts running, a `Main zygote` is created - it is an empty process for cloning itself and isolating FFI.
2. When work with FFI is required - a `Zygote clone` is created from the `Main zygote`.
3. Data and descriptors are transferred through a secure socket channel in memory.
4. In case of errors, the supervisor intercepts the `Zygote clone` crash and returns the error to Rust, keeping your application stable.

> [!IMPORTANT]
>
> This does not protect you from the FFI code running inside the isolated process.
>
> For example, if it does something with your OS or file system -
> it is already your responsibility to separately protect against this.
>
> For example: You can use a virtual space for the file system and so on.

> [!IMPORTANT]
>
> FFI blocks should be as small as possible in size. I.e., not 100 lines in 1 FFI space.
>
> An exception can be considered when you need a single address space for several operations.
>
> In other cases, you should separate FFI requests as much as possible.
>
> Because no one can guarantee that any FFI request will not break your code.
>
> Even if you are an experienced programmer, there are things that do not depend on your experience.

---

### 🌐 Porting to Other Languages

The `chillffi` API can be ported to other programming languages.

The manual `Main zygote` setup (`--no-default-features`: one `chillffi::init` call at the very start of the
host; a port without `re-exec` passes its own launch command via `init(Some(command))`, and the
spawned process calls `init` again) and the `Scope retain` mechanism also make it possible to
port chillffi to interpreted languages.

- [RTS](https://github.com/rts-lang/rts) uses `chillffi` as its main mechanism for working with FFI;
  it is one of the core parts inside the language.

- [chillffi-py](https://github.com/rts-lang/chillffi-py) uses all the capabilities of `chillffi`
  in Python, implementing this via PyO3 and Maturin.

- A `chillffi-c` implementation is planned for the future, so this crate does not implement `cdylib`.

You can also make your own ports when needed, it is not difficult.

---

### 📄 License

The source code is distributed under the [FCL](LICENSE.md) license.
This is a custom license of the [RTS](https://github.com/rts-lang/rts) programming language.

In addition, `chillffi` is distributed under this license because the source code was
originally taken from the `RTS` language itself. Therefore, `chillffi` inherits this license.

For a more accurate understanding, you should familiarize yourself with the text of the license.

But if very simply, for those who just work and want to use it:
- Personal/non-commercial use ➞ free
- Commercial use without modifications ➞ free
- Commercial use with modifications ➞ requires the author's permission or opening the changes

Keep this in mind for your projects.

---

### 🧠 Contributing

If you want to contribute to the development of the project, read [this](CONTRIBUTING.md).
