# Cross-Compilation

must supports cross-compilation with automatic toolchain resolution.

## Defining targets

```toml
[targets]
default = ["x86_64-unknown-linux-gnu"]
release = [
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "x86_64-apple-darwin",
    "aarch64-apple-darwin",
]
```

## Building for a target

```bash
must build --target aarch64-unknown-linux-gnu
must build --target release   # builds all targets in the group
```

## Per-recipe cross-compilation config

Override linker, toolchain, or container settings per target:

```toml
[recipe.cli]
type    = "rust-bin"
package = "cli"

[recipe.cli.cross]
"x86_64-unknown-linux-gnu" = {}
"aarch64-unknown-linux-gnu" = { linker = "aarch64-linux-gnu-gcc" }
"x86_64-pc-windows-msvc" = { cross = "container" }
```

### Cross-compilation fields

| Field | Description |
|-------|-------------|
| `linker` | Custom linker for this target |
| `cross` | `"container"` to use cross-rs Docker containers |
| `ar` | Custom archiver |
| `sysroot` | Custom sysroot path |

## Language-specific behavior

### Rust

- Runs `cargo build --target <triple>` for the requested target
- With `cross = "container"` it runs the `cross` tool instead of cargo
- The linker comes from `linker` in the cross table, which overrides a `CARGO_TARGET_<TRIPLE>_LINKER` set in the recipe's `env`. Without one, a compiler named `<triple>-gcc` or `<triple>-clang` found on the machine is used unless the recipe's `env` already sets the linker; otherwise cargo picks its own default
- With `cross = "container"` none of that is applied: `cross` configures the linker for its image, in `Cross.toml`
- Before building, `must` checks that the target's standard library is installed and otherwise reports the command to run (`rustup target add <triple>`)
- `must test --target <triple>` builds the tests for the target and then needs a way to run them: a runner configured in `.cargo/config.toml` (`[target.<triple>] runner = "..."`) or `cross = "container"`. When the built test binary cannot be started on this machine, `must` adds a line that says so to cargo's output; failing tests and compile errors are reported as cargo reported them

### Go

- Sets `GOOS` and `GOARCH` from the target triple
- Supports all standard Go cross-compilation targets

### Zig

- Passes `-Dtarget=<target>` to `zig build`, rewritten in Zig's syntax: `x86_64-pc-windows-msvc` becomes `x86_64-windows-msvc`, `x86_64-apple-darwin` becomes `x86_64-macos`, `aarch64-apple-ios-sim` becomes `aarch64-ios-simulator`, and an `unknown` or `none` system means freestanding: `wasm32-unknown-unknown` becomes `wasm32-freestanding` and `riscv32-unknown-none-elf` becomes `riscv32-freestanding-none`. Any other system Zig names is kept as it is, without the vendor: `x86_64-unknown-fuchsia` becomes `x86_64-fuchsia`. A target with a system Zig does not name, such as `x86_64-pc-solaris`, is passed on as written and Zig reports it

### C/C++

- Uses the target triple to select a cross-compiler
- Example: `aarch64-unknown-linux-gnu` → `aarch64-linux-gnu-gcc`

## Target triple format

must uses LLVM target triples:

```
<arch>-<vendor>-<os>-<abi>
```

Common triples:

| Triple | Platform |
|--------|----------|
| `x86_64-unknown-linux-gnu` | Linux x86_64 |
| `aarch64-unknown-linux-gnu` | Linux ARM64 |
| `x86_64-apple-darwin` | macOS Intel |
| `aarch64-apple-darwin` | macOS Apple Silicon |
| `x86_64-pc-windows-msvc` | Windows x86_64 |
