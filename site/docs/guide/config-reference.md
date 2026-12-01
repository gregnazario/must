# Mustfile.toml Reference

The `Mustfile.toml` is the single source of truth for your project's build configuration.

## Validate your Mustfile.toml

<div id="validator-config" data-must-validator></div>

`must` rejects keys it does not recognise, in every table and in included files, so a misspelt key is an error rather than a silent no-op. The error points at the line and names the closest valid key:

```text
error: config error in Mustfile.toml: TOML parse error at line 7, column 1
  |
7 | sha_256 = "abc"
  | ^^^^^^^
unknown field `sha_256`, expected one of `type`, `deps`, ...
did you mean `sha256`?
```

## Top-level sections

```text
[project]          # required — project metadata
[env]              # optional — global environment variables
[env.<profile>]    # optional — profile-specific overrides
[targets]          # optional — cross-compilation target groups
[recipe.<name>]    # required — one or more recipes
```

## `[project]`

```toml
[project]
name    = "my-app"       # required
version = "1.0.0"        # optional
include = ["libs/core/Mustfile.toml"]   # optional
```

## `[env]`

Environment variables available to all recipes. Supports variable interpolation.

```toml
[env]
OPT_LEVEL  = "2"
TARGET_DIR = "target/${TARGET}"    # ${VAR} expanded at runtime
REGISTRY   = "ghcr.io/myorg"

[env.release]
OPT_LEVEL = "3"
```

Resolution order (later wins):

1. System environment
2. `[env]` section
3. `[env.<profile>]` section
4. Recipe-level `env` field
5. `MUST_ARGS` environment variable

## `[targets]`

Define named groups of compilation targets:

```toml
[targets]
default = ["x86_64-unknown-linux-gnu"]
release = [
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "x86_64-apple-darwin",
]
```

Use with `--target`:

```bash
must build --target release
must build --target aarch64-unknown-linux-gnu
```

## `[recipe.<name>]`

Every recipe has these fields:

| Field | Type | Description |
|-------|------|-------------|
| `type` | string | **Required.** One of the 41 recipe type identifiers |
| `package` | string | Package/target/module path (most types) |
| `workdir` | string | Working directory, relative to the project root (Rust recipes; also `npm`) |
| `script` | string | Shell command (`shell` / `npm` types) |
| `script_win` | string | Windows override for `script` (shorthand) |
| `scripts` | map | Per-OS script overrides. Keys: `macos`, `linux`, `freebsd`, `netbsd`, `openbsd`, `win`, `unix`, `bsd`. Distro-level keys like `linux.ubuntu`, `linux.alpine`, `linux.arch`, `linux.fedora` are also supported (read from `/etc/os-release`). See [Cross-Platform Scripts](cross-platform.md) for details. Takes priority over `script_win` and `script`. |
| `deps` | string[] | Dependencies — must complete before this recipe |
| `env` | map | Recipe-specific environment variables |
| `inputs` | string[] | Input file globs (`shell` recipes only; used for caching) |
| `outputs` | string[] | Output file paths |
| `phony` | bool | Always re-run, skip caching (`shell` recipes only; default: false) |
| `cache` | string | `"hash"`, `"mtime"`, or `"none"` (`shell` recipes only) |
| `features` | string[] | Feature flags (Rust recipes) |
| `image` | string | Docker image name (Docker recipes) |
| `dockerfile` | string | Path to Dockerfile |
| `build_args` | string[] | Docker build arguments |
| `plugin` | string | Plugin name (plugin type) |
| `url` | string | Download URL (`precompiled-bin` type) |
| `sha256` | string | Expected SHA-256 hash (`precompiled-bin` type) |
| `sources` | string[] | Source files (C recipes) |
| `includes` | string[] | Include directories (C recipes) |
| `link_libs` | string[] | Libraries to link (C recipes) |
| `cflags` | string[] | Extra compiler flags (C recipes) |
| `static_lib` | bool | `true` for a `.a`, `false` for a `.so` (`c-lib`; default: true) |
| `ldflags` | string | Linker flags (Go recipes) |
| `build_tags` | string[] | Build tags, passed as `-tags` (`go-bin`) |
| `npm_script` | string | npm script to run (`npm`; alternative to `script`) |
| `context` | string | Build context directory (`docker-build`; default: `.`) |
| `output` | string | Where to install the downloaded file (`precompiled-bin`) |

### Cross-compilation overrides

```toml
[recipe.cli.cross]
"x86_64-unknown-linux-gnu" = {}
"aarch64-unknown-linux-gnu" = { linker = "aarch64-linux-gnu-gcc" }

[recipe.core.cross.aarch64-unknown-linux-gnu]
linker  = "aarch64-linux-gnu-gcc"
ar      = "aarch64-linux-gnu-ar"
sysroot = "/sysroots/aarch64-linux-gnu"
```

| Field | Type | Description |
|-------|------|-------------|
| `linker` | string | Compiler or linker for this target |
| `cross` | string | `"container"` to build in a cross-rs container |
| `ar` | string | Archiver for this target (C recipes) |
| `sysroot` | string | Passed as `--sysroot` (C recipes) |

### Examples

**Rust binary:**

```toml
[recipe.build]
type     = "rust-bin"
package  = "my-app"
features = ["cli", "default"]
```

**Go service:**

```toml
[recipe.api]
type    = "go-bin"
package = "./cmd/api"
ldflags = "-s -w -X main.version=$(git describe --tags --always)"
```

**TypeScript with deps:**

```toml
[recipe.build]
type    = "ts-bin"
package = "tsconfig.json"

[recipe.check]
type    = "ts-check"
package = "tsconfig.json"
deps    = ["build"]
```

**Python:**

```toml
[recipe.test]
type    = "py-test"
package = "tests/"

[recipe.lint]
type    = "py-lint"
package = "src/"
```

**Docker:**

```toml
[recipe.image]
type       = "docker-build"
image      = "${REGISTRY}/api:latest"
dockerfile = "Dockerfile"
build_args = ["VERSION=1.0.0"]
deps       = ["build"]
```

**Shell with caching:**

```toml
[recipe.proto]
type    = "shell"
inputs  = ["proto/**/*.proto"]
outputs = ["src/proto/mod.rs"]
cache   = "hash"
script  = "protoc --rust_out=src/proto proto/*.proto"
```

**Lua plugin:**

```toml
[recipe.codegen]
type   = "plugin"
plugin = "protoc"
```

## `[include]`

Include other Mustfile.toml files (relative paths):

```toml
[project]
name = "my-app"
include = ["libs/core/Mustfile.toml"]
```

## Layered environments

Environment variables are resolved in layers, with later layers overriding earlier ones:

```
system env → [env] → [env.<profile>] → recipe.env → MUST_ARGS
```

Use `MUST_ARGS` to pass extra args from CI:

```bash
MUST_ARGS="--release" must build
```
