use std::time::Duration;

#[test]
fn test_simple_shell_mtime_cache() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    // Create input file
    std::fs::write(root.join("input.txt"), "hello").unwrap();

    // Write Mustfile.toml
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.build]
type = "shell"
inputs = ["input.txt"]
outputs = ["output.txt"]
script = "cp input.txt output.txt"
"#,
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_must");

    // First run: output doesn't exist -> should execute
    let status = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(status.success(), "first build should succeed");
    assert!(root.join("output.txt").exists(), "output should be created");

    // Get output mtime
    let mtime1 = root
        .join("output.txt")
        .metadata()
        .unwrap()
        .modified()
        .unwrap();

    // Small sleep to ensure mtime would differ if file was rewritten
    std::thread::sleep(Duration::from_millis(50));

    // Second run: input not changed -> should use cache (not rewrite output)
    let status = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(status.success(), "second build should succeed");

    let mtime2 = root
        .join("output.txt")
        .metadata()
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(
        mtime1, mtime2,
        "output should not be rewritten on cache hit"
    );
}

#[test]
fn test_deps_dag_topo_order() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.codegen]
type = "shell"
script = "printf 'codegen\n' >> order.log"

[recipe.build]
type = "shell"
deps = ["codegen"]
script = "printf 'build\n' >> order.log"

[recipe.release]
type = "shell"
deps = ["build"]
script = "printf 'release\n' >> order.log"
"#,
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_must");
    let status = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
            "release",
        ])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(status.success());

    let log = std::fs::read_to_string(root.join("order.log")).unwrap();
    let lines: Vec<&str> = log.trim().lines().collect();
    assert_eq!(lines.len(), 3, "all three recipes should have run: {log}");

    let codegen_pos = lines.iter().position(|&l| l == "codegen").unwrap();
    let build_pos = lines.iter().position(|&l| l == "build").unwrap();
    let release_pos = lines.iter().position(|&l| l == "release").unwrap();

    assert!(codegen_pos < build_pos, "codegen must run before build");
    assert!(build_pos < release_pos, "build must run before release");
}

#[test]
fn test_parallelism() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.a]
type = "shell"
script = "sleep 0.5"

[recipe.b]
type = "shell"
script = "sleep 0.5"

[recipe.c]
type = "shell"
script = "sleep 0.5"

[recipe.d]
type = "shell"
script = "sleep 0.5"
"#,
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_must");

    // Time with -j 1 (sequential)
    let t1_start = std::time::Instant::now();
    let status = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "-j",
            "1",
            "build",
            "a",
            "b",
            "c",
            "d",
        ])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(status.success());
    let t1 = t1_start.elapsed();

    // Time with -j 4 (parallel)
    let t4_start = std::time::Instant::now();
    let status = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "-j",
            "4",
            "build",
            "a",
            "b",
            "c",
            "d",
        ])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(status.success());
    let t4 = t4_start.elapsed();

    // -j 4 should be meaningfully faster; 3/4 (not 1/2) leaves slack for
    // process spawn overhead and CPU contention on loaded CI runners while
    // still catching a fully sequential scheduler
    assert!(
        t4 * 4 < t1 * 3,
        "-j 4 ({:?}) should be meaningfully faster than -j 1 ({:?})",
        t4,
        t1
    );
}

#[test]
fn test_rust_bin_recipe() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    // Create a minimal Cargo workspace with one binary crate
    std::fs::write(
        root.join("Cargo.toml"),
        r#"
[workspace]
resolver = "2"
members = ["hello"]

[workspace.package]
version = "0.1.0"
edition = "2021"
"#,
    )
    .unwrap();

    std::fs::create_dir(root.join("hello")).unwrap();
    std::fs::write(
        root.join("hello").join("Cargo.toml"),
        r#"
[package]
name = "hello"
version.workspace = true
edition.workspace = true

[[bin]]
name = "hello"
path = "src/main.rs"
"#,
    )
    .unwrap();

    std::fs::create_dir(root.join("hello").join("src")).unwrap();
    std::fs::write(
        root.join("hello").join("src").join("main.rs"),
        r#"fn main() { println!("hello from must"); }"#,
    )
    .unwrap();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.build]
type = "rust-bin"
package = "hello"
"#,
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_must");

    // First run: binary doesn't exist → should build
    let output = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "first build should succeed\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    // The built binary should exist
    let built = root.join("target").join("debug").join("hello");
    assert!(
        built.exists(),
        "hello binary should be built at {}",
        built.display()
    );

    let run_must = || {
        std::process::Command::new(binary)
            .args([
                "--file",
                &root.join("Mustfile.toml").to_string_lossy(),
                "build",
            ])
            .current_dir(root)
            .output()
            .unwrap()
    };

    // Second run with no change: the tool runs again and decides nothing changed
    let output2 = run_must();
    assert!(output2.status.success(), "second build should succeed");
    assert!(
        String::from_utf8_lossy(&output2.stdout).contains("1 built"),
        "the tool must be invoked on every run: {}",
        String::from_utf8_lossy(&output2.stdout)
    );

    // A source edit must reach the binary
    std::fs::write(
        root.join("hello").join("src").join("main.rs"),
        r#"fn main() { println!("hello from rebuilt must"); }"#,
    )
    .unwrap();
    let output3 = run_must();
    assert!(output3.status.success(), "third build should succeed");
    let ran = std::process::Command::new(&built).output().unwrap();
    assert!(
        String::from_utf8_lossy(&ran.stdout).contains("hello from rebuilt must"),
        "the binary should reflect the edited source, got: {}",
        String::from_utf8_lossy(&ran.stdout)
    );
}

#[test]
fn test_parallelism_zero_is_rejected_instead_of_hanging() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        "[project]\nname = \"j0\"\n\n[recipe.build]\ntype = \"shell\"\nphony = true\nscript = \"touch ran.txt\"\n",
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args(["-j", "0", "build"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "-j 0 used to hang forever; it must be rejected"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid value '0'"));
    assert!(!root.join("ran.txt").exists());
}

#[test]
fn test_dry_run_foreach_runs_nothing() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    for name in ["a", "b"] {
        let sub = root.join(name);
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(
            sub.join("Mustfile.toml"),
            format!(
                "[project]\nname = \"sub-{name}\"\n\n[recipe.build]\ntype = \"shell\"\nphony = true\nscript = \"touch built.txt\"\n"
            ),
        )
        .unwrap();
    }
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args(["--dry-run", "foreach", "build"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    for name in ["a", "b"] {
        assert!(
            !root.join(name).join("built.txt").exists(),
            "--dry-run must reach the sub-projects"
        );
    }
}

#[test]
fn test_dry_run_records_no_build_history() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        "[project]\nname = \"history\"\n\n[recipe.build]\ntype = \"shell\"\nphony = true\nscript = \"true\"\n",
    )
    .unwrap();
    let binary = env!("CARGO_BIN_EXE_must");
    let output = std::process::Command::new(binary)
        .args(["--dry-run", "build"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("would run"),
        "a plan is not a build: {stdout}"
    );
    let history = root.join(".must/history");
    let recorded = std::fs::read_dir(&history)
        .map(|entries| entries.filter_map(Result::ok).count())
        .unwrap_or(0);
    assert_eq!(recorded, 0, "a dry run must not be recorded as a build");

    let output = std::process::Command::new(binary)
        .args(["build"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success());
    let recorded = std::fs::read_dir(&history)
        .unwrap()
        .filter_map(Result::ok)
        .count();
    assert_eq!(recorded, 1, "a real build is recorded");
}

#[test]
fn test_imported_recipe_stops_at_first_failing_line() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Makefile"),
        "deploy:\n\tgrep '\\.rs$' Makefile > /dev/null\n\texit 1\n\ttouch should-not-exist\n",
    )
    .unwrap();
    let binary = env!("CARGO_BIN_EXE_must");
    let out = std::process::Command::new(binary)
        .args(["import", "--makefile", "Makefile", "--out", "Mustfile.toml"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(out.status.success(), "import should succeed");

    let out = std::process::Command::new(binary)
        .args(["--file", "Mustfile.toml", "run", "deploy"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "a failing line must fail the recipe\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !root.join("should-not-exist").exists(),
        "lines after the failing one must not run"
    );
}

#[test]
fn test_shell_hash_cache_content_sensitive() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(root.join("input.txt"), "version 1").unwrap();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.process]
type = "shell"
inputs = ["input.txt"]
outputs = ["output.txt"]
cache = "hash"
script = "cp input.txt output.txt"
"#,
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_must");

    // First run: cache miss → execute
    let s1 = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
            "process",
        ])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(s1.success());
    assert!(root.join("output.txt").exists());

    // Second run: same content → cache hit (output unchanged)
    let out_mtime1 = root
        .join("output.txt")
        .metadata()
        .unwrap()
        .modified()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    let s2 = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
            "process",
        ])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(s2.success());
    let out_mtime2 = root
        .join("output.txt")
        .metadata()
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(
        out_mtime1, out_mtime2,
        "hash cache: unchanged content should not rerun"
    );

    // Change file content → should rebuild
    std::fs::write(root.join("input.txt"), "version 2").unwrap();
    let s3 = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
            "process",
        ])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(s3.success());
    let output_content = std::fs::read_to_string(root.join("output.txt")).unwrap();
    assert_eq!(
        output_content.trim(),
        "version 2",
        "output should reflect new content after rebuild"
    );
}

#[test]
fn test_go_bin_recipe() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    // Skip if Go is not installed
    let go_available = std::process::Command::new("go")
        .arg("version")
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !go_available {
        eprintln!("skipping test_go_bin_recipe: go not installed");
        return;
    }

    // Write a minimal main.go
    std::fs::write(
        root.join("main.go"),
        r#"package main
import "fmt"
func main() { fmt.Println("hello from go") }
"#,
    )
    .unwrap();

    // Write go.mod
    std::fs::write(
        root.join("go.mod"),
        r#"module example.com/hello
go 1.21
"#,
    )
    .unwrap();

    // Write Mustfile.toml
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"[project]
name = "gotest"

[recipe.build]
type = "go-bin"
package = "."
"#,
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_must");
    let status = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(status.success(), "go-bin build should succeed");
}

fn dry_run(root: &std::path::Path, mustfile: &str, recipe: &str) -> String {
    std::fs::write(root.join("Mustfile.toml"), mustfile).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "--dry-run",
            recipe,
        ])
        .current_dir(root)
        .output()
        .unwrap();
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    assert!(
        output.status.success(),
        "dry run of '{recipe}' should exit 0\n{text}"
    );
    text
}

#[test]
fn test_go_build_tags_reach_the_command() {
    let dir = tempfile::TempDir::new().unwrap();
    let stdout = dry_run(
        dir.path(),
        r#"[project]
name = "gotest"

[recipe.build]
type = "go-bin"
package = "."
build_tags = ["integration", "cgo"]
"#,
        "build",
    );
    assert!(
        stdout.contains("[dry-run] go build -tags integration,cgo ."),
        "build_tags should be passed to go\nstdout: {stdout}"
    );
}

#[test]
fn test_docker_context_reaches_the_command() {
    let dir = tempfile::TempDir::new().unwrap();
    let stdout = dry_run(
        dir.path(),
        r#"[project]
name = "dockertest"

[recipe.build]
type = "docker-build"
image = "myapp:latest"
context = "docker"
"#,
        "build",
    );
    assert!(
        stdout.contains("build -t myapp:latest docker\n"),
        "context should be passed to the build\nstdout: {stdout}"
    );
}

#[test]
fn test_npm_recipe_accepts_the_documented_keys() {
    let dir = tempfile::TempDir::new().unwrap();
    let stdout = dry_run(
        dir.path(),
        r#"[project]
name = "web"

[recipe.bundle]
type = "npm"
npm_script = "build"
workdir = "packages/api"
"#,
        "bundle",
    );
    assert!(
        stdout.contains("[dry-run] npm run build (in packages/api)"),
        "npm_script and workdir should reach npm\nstdout: {stdout}"
    );
}

#[test]
fn test_npm_empty_values_behave_like_unset_ones() {
    let dir = tempfile::TempDir::new().unwrap();
    let stdout = dry_run(
        dir.path(),
        r#"[project]
name = "web"

[recipe.bundle]
type = "npm"
npm_script = ""
workdir = ""
script = "build"
"#,
        "bundle",
    );
    assert!(
        stdout.contains("[dry-run] npm run build (in .)"),
        "empty npm_script and workdir should fall back like unset ones\nstdout: {stdout}"
    );
}

#[test]
fn test_npm_recipe_still_accepts_script() {
    let dir = tempfile::TempDir::new().unwrap();
    let stdout = dry_run(
        dir.path(),
        r#"[project]
name = "web"

[recipe.bundle]
type = "npm"
script = "build"
package = "packages/api"
"#,
        "bundle",
    );
    assert!(
        stdout.contains("[dry-run] npm run build (in packages/api)"),
        "script and package should keep working for npm\nstdout: {stdout}"
    );
}

#[test]
fn test_rust_workdir_runs_cargo_in_that_directory() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    let app = root.join("app");
    std::fs::create_dir_all(app.join("src")).unwrap();
    std::fs::write(
        app.join("Cargo.toml"),
        r#"[package]
name = "hello"
version = "0.1.0"
edition = "2021"
"#,
    )
    .unwrap();
    std::fs::write(
        app.join("src").join("main.rs"),
        r#"fn main() { println!("hello from a subdirectory"); }"#,
    )
    .unwrap();

    let stdout = dry_run(
        root,
        r#"[project]
name = "workdirtest"

[recipe.build]
type = "rust-bin"
package = "hello"
workdir = "app"
"#,
        "build",
    );
    assert!(
        stdout.contains("[dry-run] cargo build -p hello (in app)"),
        "workdir should be passed to the rust recipe\nstdout: {stdout}"
    );

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success(),
        "building in a workdir should succeed\n{text}"
    );
    assert!(
        app.join("target").join("debug").join("hello").exists(),
        "cargo should have run inside the workdir\n{text}"
    );
}

#[test]
fn test_c_cross_config_reaches_the_command() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"[project]
name = "ctest"

[recipe.mylib]
type = "c-lib"
sources = ["src/lib.c"]

[recipe.mylib.cross.aarch64-unknown-linux-gnu]
linker = "aarch64-linux-gnu-gcc"
ar = "aarch64-linux-gnu-ar"
sysroot = "/sysroots/aarch64"
"#,
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "--dry-run",
            "--target",
            "aarch64-unknown-linux-gnu",
            "mylib",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success(),
        "cross dry run should exit 0\n{text}"
    );
    assert!(
        text.contains(
            "[dry-run] aarch64-linux-gnu-gcc -fPIC -c src/lib.c --sysroot=/sysroots/aarch64 -o "
        ) && text.contains("[dry-run] aarch64-linux-gnu-ar rcs "),
        "the cross table should reach the compiler and archiver\n{text}"
    );
}

#[test]
fn test_misspelt_config_key_is_rejected() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("Mustfile.toml"),
        r#"[project]
name = "tooltest"

[recipe.tool]
type = "precompiled-bin"
url = "https://example.com/tool.tar.gz"
sha_256 = "abc"
"#,
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &dir.path().join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(dir.path())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "a misspelt key must not be ignored\nstderr: {stderr}"
    );
    assert!(
        stderr.contains("unknown field `sha_256`") && stderr.contains("did you mean `sha256`?"),
        "the error should name the key and the likely intent\nstderr: {stderr}"
    );
}

#[test]
fn test_c_lib_builds_when_must_runs_from_a_subdirectory() {
    if !c_compiler_available() {
        eprintln!(
            "skipping test_c_lib_builds_when_must_runs_from_a_subdirectory: no C compiler found"
        );
        return;
    }
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("src/a.c"), "int a(void) { return 1; }\n").unwrap();
    std::fs::write(root.join("src/b.c"), "int b(void) { return 2; }\n").unwrap();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"[project]
name = "ctest"

[recipe.mylib]
type = "c-lib"
sources = ["src/a.c", "src/b.c"]
"#,
    )
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
            "mylib",
        ])
        .current_dir(root.join("sub"))
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success(),
        "building from a subdirectory should succeed\n{text}"
    );
    assert!(
        root.join("build").join("libmylib.a").exists(),
        "the library should be created under the project root\n{text}"
    );
    assert!(
        !root.join("sub").join("build").exists(),
        "nothing should be written relative to the working directory\n{text}"
    );
}

#[test]
fn test_rust_target_is_passed_to_cargo() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("Mustfile.toml"),
        r#"[project]
name = "crosstest"

[recipe.cli]
type    = "rust-bin"
package = "cli"

[recipe.cli.cross]
"x86_64-pc-windows-msvc" = { cross = "container" }
"aarch64-unknown-linux-gnu" = { linker = "aarch64-linux-gnu-gcc" }
"#,
    )
    .unwrap();
    let dry = |target: &str| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
            .args([
                "--file",
                &dir.path().join("Mustfile.toml").to_string_lossy(),
                "--dry-run",
                "--target",
                target,
                "cli",
            ])
            .current_dir(dir.path())
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "dry run for {target}\n{text}");
        text
    };
    let container = dry("x86_64-pc-windows-msvc");
    assert!(
        container.contains("[dry-run] cross build -p cli --target x86_64-pc-windows-msvc"),
        "cross = \"container\" should run the cross tool\n{container}"
    );
    let linux = dry("aarch64-unknown-linux-gnu");
    assert!(
        linux.contains("[dry-run] cargo build -p cli --target aarch64-unknown-linux-gnu"),
        "the target should reach cargo\n{linux}"
    );
    let host = dry("host");
    assert!(
        host.contains("[dry-run] cargo build -p cli\n"),
        "the host build should stay unchanged\n{host}"
    );
}

#[cfg(unix)]
#[test]
fn test_cross_is_started_with_the_process_environment() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    let record = root.join("cross-saw.txt");
    let shim = root.join("bin");
    std::fs::create_dir_all(&shim).unwrap();
    must_core::write_executable(
        &shim.join("cross"),
        format!(
            "#!/bin/sh\n{{ for arg; do printf 'arg %s\\n' \"$arg\"; done\nprintf 'PATH %s\\nHOME %s\\nDOCKER_HOST %s\\nCROSS_CONTAINER_OPTS %s\\n' \"$PATH\" \"$HOME\" \"$DOCKER_HOST\" \"$CROSS_CONTAINER_OPTS\"; }} > '{}'\n",
            record.display()
        )
        .as_bytes(),
    )
    .unwrap();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"[project]
name = "crosstest"

[recipe.cli]
type    = "rust-bin"
package = "cli"

[recipe.cli.cross]
"x86_64-unknown-linux-gnu" = { cross = "container" }
"#,
    )
    .unwrap();

    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let path = format!("{}:{}", shim.display(), std::env::var("PATH").unwrap());
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "--target",
            "x86_64-unknown-linux-gnu",
            "cli",
        ])
        .current_dir(root)
        .env("PATH", &path)
        .env("HOME", &home)
        .env("DOCKER_HOST", "tcp://docker.example:2375")
        .env("CROSS_CONTAINER_OPTS", "--network=host")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success(),
        "the cross tool should have been run\n{text}"
    );
    let seen = std::fs::read_to_string(&record).unwrap_or_else(|e| {
        panic!("the cross tool did not record what it was started with: {e}\n{text}")
    });
    assert_eq!(
        seen,
        format!(
            "arg build\narg -p\narg cli\narg --target\narg x86_64-unknown-linux-gnu\nPATH {path}\nHOME {}\nDOCKER_HOST tcp://docker.example:2375\nCROSS_CONTAINER_OPTS --network=host\n",
            home.display()
        ),
        "cross should see the environment must was started with"
    );
}

#[test]
fn test_zig_target_is_passed_to_zig() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("Mustfile.toml"),
        r#"[project]
name = "zigtest"

[recipe.build]
type    = "zig-bin"
package = "src/main.zig"
"#,
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &dir.path().join("Mustfile.toml").to_string_lossy(),
            "--dry-run",
            "--target",
            "aarch64-unknown-linux-gnu",
            "build",
        ])
        .current_dir(dir.path())
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "zig dry run\n{text}");
    assert!(
        text.contains(
            "[dry-run] zig build src/main.zig -Doptimize=ReleaseSafe -Dtarget=aarch64-linux-gnu"
        ),
        "the target should reach zig\n{text}"
    );
}

#[test]
fn test_c_cflags_reach_the_command() {
    let dir = tempfile::TempDir::new().unwrap();
    let stdout = dry_run(
        dir.path(),
        r#"[project]
name = "ctest"

[recipe.app]
type = "c-bin"
sources = ["src/main.c"]
cflags = ["-O2", "-Wall"]
"#,
        "app",
    );
    assert!(
        stdout.contains("-O2 -Wall -o "),
        "cflags should be passed to the compiler\nstdout: {stdout}"
    );
}

#[test]
fn test_c_lib_static_lib_selects_the_library_type() {
    let dir = tempfile::TempDir::new().unwrap();
    let mustfile = r#"[project]
name = "ctest"

[recipe.mylib]
type = "c-lib"
sources = ["src/lib.c"]
static_lib = {static_lib}
"#;
    let shared = dry_run(
        dir.path(),
        &mustfile.replace("{static_lib}", "false"),
        "mylib",
    );
    assert!(
        shared.contains("[dry-run] cc -shared -fPIC ") && shared.contains("-o build/libmylib.so"),
        "static_lib = false should build a shared library\n{shared}"
    );
    let default = dry_run(
        dir.path(),
        &mustfile.replace("{static_lib}", "true"),
        "mylib",
    );
    assert!(
        default.contains("[dry-run] ar rcs ") && default.contains("libmylib.a"),
        "static_lib = true should build a static library\n{default}"
    );
}

#[test]
fn test_multi_target_expansion() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    // Write Mustfile.toml with a [targets] section and a shell recipe
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"[project]
name = "multitarget"

[targets]
release = ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"]

[recipe.build]
type = "shell"
script = "echo building for target"
"#,
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_must");
    let output = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
            "--target",
            "release",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "multi-target build should succeed\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stdout.contains("[target: x86_64-unknown-linux-gnu]"),
        "expected x86_64 target header in output\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stdout.contains("[target: aarch64-unknown-linux-gnu]"),
        "expected aarch64 target header in output\nstdout: {stdout}\nstderr: {stderr}"
    );
}

fn c_compiler_available() -> bool {
    ["cc", "gcc"].iter().any(|compiler| {
        std::process::Command::new(compiler)
            .arg("--version")
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

#[test]
fn test_c_bin_recipe_local() {
    // Skip if no C compiler available on host
    if !c_compiler_available() {
        eprintln!("skipping test_c_bin_recipe_local: no C compiler found");
        return;
    }

    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    // Write a minimal C program
    std::fs::write(
        root.join("hello.c"),
        r#"
#include <stdio.h>
int main(void) { puts("hello from c"); return 0; }
"#,
    )
    .unwrap();

    // Write Mustfile.toml
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "ctest"

[recipe.build]
type = "c-bin"
sources = ["hello.c"]
"#,
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_must");
    let status = std::process::Command::new(binary)
        .args(["--file", &root.join("Mustfile.toml").to_string_lossy()])
        .arg("build")
        .current_dir(root)
        .status()
        .unwrap();
    assert!(status.success(), "c-bin build should succeed");
    assert!(
        root.join("build").join("build").exists() || root.join("build").exists(),
        "build output directory should exist"
    );
}

#[test]
fn test_c_bin_recipe_container() {
    if std::env::var("MUST_TEST_DOCKER").as_deref() != Ok("1") {
        eprintln!(
            "skipping test_c_bin_recipe_container: set MUST_TEST_DOCKER=1 to run (pulls a toolchain image)"
        );
        return;
    }
    // Skip if docker/podman not available
    let docker_available = std::process::Command::new("docker")
        .arg("info")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
        || std::process::Command::new("podman")
            .arg("info")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
    if !docker_available {
        eprintln!("skipping test_c_bin_recipe_container: no container runtime found");
        return;
    }

    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("hello.c"),
        r#"
#include <stdio.h>
int main(void) { puts("hello from container"); return 0; }
"#,
    )
    .unwrap();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "ctest"

[recipe.build]
type = "c-bin"
sources = ["hello.c"]

[recipe.build.cross]
"x86_64-unknown-linux-gnu" = { cross = "container" }
"#,
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_must");
    let status = std::process::Command::new(binary)
        .args(["--file", &root.join("Mustfile.toml").to_string_lossy()])
        .args(["--target", "x86_64-unknown-linux-gnu"])
        .arg("build")
        .current_dir(root)
        .status()
        .unwrap();
    assert!(status.success(), "c-bin container build should succeed");
}

#[test]
fn test_list_command() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"[project]
name = "listtest"

[recipe.build]
type = "shell"
script = "echo build"

[recipe.test]
type = "shell"
deps = ["build"]
script = "echo test"

[recipe.lint]
type = "shell"
script = "echo lint"
"#,
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_must");
    let output = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "list",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "must list should exit 0\nstdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.contains("build"),
        "stdout should contain 'build': {stdout}"
    );
    assert!(
        stdout.contains("test"),
        "stdout should contain 'test': {stdout}"
    );
    assert!(
        stdout.contains("lint"),
        "stdout should contain 'lint': {stdout}"
    );
    assert!(
        stdout.contains("shell"),
        "stdout should contain 'shell' (type column): {stdout}"
    );
}

#[test]
fn test_explain_command() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"[project]
name = "explaintest"

[recipe.build]
type = "shell"
script = "echo build"
cache = "hash"
"#,
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_must");
    let output = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "explain",
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "must explain should exit 0\nstdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.contains("Cache key"),
        "stdout should contain 'Cache key': {stdout}"
    );
    assert!(
        stdout.contains("build"),
        "stdout should contain 'build' (recipe name): {stdout}"
    );
    assert!(
        stdout.contains("Strategy") || stdout.contains("hash"),
        "stdout should contain 'Strategy' or 'hash': {stdout}"
    );
}

#[test]
fn test_dry_run_flag() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"[project]
name = "dryruntest"

[recipe.build]
type = "shell"
script = "touch sentinel_file.txt"
"#,
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_must");
    let output = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "--dry-run",
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "must build --dry-run should exit 0\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stdout.contains("[dry-run] would run: sh -c 'touch sentinel_file.txt'"),
        "dry run should print the command it would run\nstdout: {stdout}"
    );
    assert!(
        !root.join("sentinel_file.txt").exists(),
        "sentinel_file.txt should NOT exist after --dry-run"
    );
}

#[test]
fn test_clean_cache_command() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"[project]
name = "cleantest"

[recipe.build]
type = "shell"
cache = "hash"
script = "echo cached"
"#,
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_must");

    // First run: populate the cache
    let status = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(status.success(), "initial build should succeed");

    // Cache directory should now exist
    let cache_dir = root.join(".must").join("cache");
    assert!(
        cache_dir.exists(),
        "cache directory should exist after first build: {}",
        cache_dir.display()
    );

    // Run must clean --cache
    let output = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "clean",
            "--cache",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "must clean --cache should exit 0\nstdout: {stdout}\nstderr: {stderr}"
    );

    // Cache directory should no longer exist
    assert!(
        !cache_dir.exists(),
        "cache directory should be removed after must clean --cache: {}",
        cache_dir.display()
    );
}

#[test]
fn test_test_subcommand() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.test]
type = "shell"
script = "touch test_ran.txt"
"#,
    )
    .unwrap();
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "test",
        ])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(root.join("test_ran.txt").exists());
}

#[test]
fn test_unknown_recipe_exits_nonzero() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.build]
type = "shell"
script = "echo ok"
"#,
    )
    .unwrap();
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
            "nonexistent",
        ])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(!status.success(), "should exit nonzero for unknown recipe");
}

#[test]
fn test_resolve_targets_group_expansion() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[targets]
mygroup = ["host"]

[recipe.build]
type = "shell"
script = "echo building"
"#,
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "--target",
            "mygroup",
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "group target should expand correctly"
    );
}

#[test]
fn test_explain_recipe_with_inputs() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(root.join("hello.txt"), "hello").unwrap();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.build]
type = "shell"
inputs = ["hello.txt"]
outputs = ["out.txt"]
script = "cp hello.txt out.txt"
"#,
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "explain",
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Inputs:"), "should show inputs section");
    assert!(stdout.contains("hello.txt"), "should list the input file");
}

#[test]
fn test_explain_unknown_recipe_exits_nonzero() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.build]
type = "shell"
script = "echo ok"
"#,
    )
    .unwrap();
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "explain",
            "bogus",
        ])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(!status.success(), "should exit nonzero for unknown recipe");
}

#[test]
fn test_failing_recipe_exits_nonzero() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.build]
type = "shell"
script = "exit 1"
"#,
    )
    .unwrap();
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(
        !status.success(),
        "failing recipe should cause nonzero exit"
    );
}

#[test]
fn test_clean_when_no_cache_dir() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.build]
type = "shell"
script = "echo ok"
"#,
    )
    .unwrap();
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "clean",
            "--cache",
        ])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(
        status.success(),
        "clean --cache on nonexistent cache should succeed"
    );
}

#[test]
fn test_list_shows_deps() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.codegen]
type = "shell"
script = "echo codegen"

[recipe.build]
type = "shell"
deps = ["codegen"]
script = "echo build"
"#,
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "list",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("codegen"), "should list codegen recipe");
    assert!(
        stdout.contains("build"),
        "should list build recipe with dep"
    );
}

#[test]
fn test_explain_recipe_with_env_vars() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[env.default]
MY_BUILD_VAR = "some_value"

[recipe.build]
type = "shell"
script = "echo ok"
"#,
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "explain",
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    // The env var MY_BUILD_VAR should appear in the "Env (affects hash):" section
    assert!(
        stdout.contains("MY_BUILD_VAR"),
        "should show env var: {stdout}"
    );
}

#[test]
fn test_build_with_two_targets_shows_header() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.build]
type = "shell"
script = "echo building"
"#,
    )
    .unwrap();
    // Pass two distinct target strings so we get target headers in output.
    // x86_64-unknown-linux-gnu and aarch64-unknown-linux-gnu are both shell-compatible
    // (shell recipe doesn't care about target).
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "--target",
            "x86_64-unknown-linux-gnu",
            "--target",
            "aarch64-unknown-linux-gnu",
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    // Should contain "[target: ...]" headers since 2 targets
    assert!(
        stdout.contains("[target:"),
        "expected target headers, got: {stdout}"
    );
}

#[test]
fn test_py_bin_recipe() {
    if std::env::var("MUST_TEST_NETWORK").as_deref() != Ok("1") {
        eprintln!(
            "skipping test_py_bin_recipe: set MUST_TEST_NETWORK=1 to run (installs from the package index)"
        );
        return;
    }
    let python3_available = std::process::Command::new("python3")
        .arg("--version")
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !python3_available {
        eprintln!("skipping test_py_bin_recipe: python3 not installed");
        return;
    }

    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("pyproject.toml"),
        r#"[project]
name = "hello-py"
version = "0.1.0"
"#,
    )
    .unwrap();

    std::fs::create_dir_all(root.join("hello_py")).unwrap();
    std::fs::write(root.join("hello_py/__init__.py"), "").unwrap();

    // Create a virtual environment so uv/pip doesn't complain about externally-managed Python
    let venv_status = std::process::Command::new("python3")
        .args(["-m", "venv", ".venv"])
        .current_dir(root)
        .status()
        .unwrap();
    if !venv_status.success() {
        eprintln!("skipping test_py_bin_recipe: could not create venv");
        return;
    }

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "pytest"

[recipe.build]
type = "py-bin"
package = "."

[recipe.build.env]
VIRTUAL_ENV = ".venv"
"#,
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_must");
    let output = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "py-bin build should succeed\nstdout: {stdout}\nstderr: {stderr}"
    );
}

#[test]
fn test_py_test_recipe() {
    let pytest_available = std::process::Command::new("pytest")
        .arg("--version")
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !pytest_available {
        eprintln!("skipping test_py_test_recipe: pytest not installed");
        return;
    }

    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("test_basic.py"),
        r#"def test_ok():
    assert True
"#,
    )
    .unwrap();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "pytest"

[recipe.test]
type = "py-test"
package = "."
"#,
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_must");
    let output = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "test",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "py-test should succeed\nstdout: {stdout}\nstderr: {stderr}"
    );
}

#[test]
fn test_zig_bin_recipe() {
    let zig_available = std::process::Command::new("zig")
        .arg("version")
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !zig_available {
        eprintln!("skipping test_zig_bin_recipe: zig not installed");
        return;
    }

    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("build.zig"),
        r#"const std = @import("std");
pub fn build(b: *std.Build) void {
    const target = b.standardTargetOptions(.{});
    const optimize = b.standardOptimizeOption(.{});
    const exe = b.addExecutable(.{
        .name = "hello",
        .root_module = b.createModule(.{
            .root_source_file = b.path("src/main.zig"),
            .target = target,
            .optimize = optimize,
        }),
    });
    b.installArtifact(exe);
}
"#,
    )
    .unwrap();

    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("src").join("main.zig"),
        r#"const std = @import("std");
pub fn main() !void {
    std.debug.print("hello from zig\n", .{});
}
"#,
    )
    .unwrap();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "zigtest"

[recipe.build]
type = "zig-bin"
package = "install"
"#,
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_must");
    let output = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "zig-bin build should succeed\nstdout: {stdout}\nstderr: {stderr}"
    );
}

#[test]
fn test_docker_build_recipe() {
    if std::env::var("MUST_TEST_DOCKER").as_deref() != Ok("1") {
        eprintln!(
            "skipping test_docker_build_recipe: set MUST_TEST_DOCKER=1 to run (pulls a base image)"
        );
        return;
    }
    let docker_available = std::process::Command::new("docker")
        .arg("version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
        || std::process::Command::new("podman")
            .arg("version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
    if !docker_available {
        eprintln!("skipping test_docker_build_recipe: no container runtime found");
        return;
    }

    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Dockerfile"),
        r#"FROM alpine:latest
RUN echo "hello from docker"
"#,
    )
    .unwrap();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "dockertest"

[recipe.build]
type = "docker-build"
image = "mustfile-test-docker-build:latest"
dockerfile = "Dockerfile"
"#,
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_must");
    let output = std::process::Command::new(binary)
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "docker-build should succeed\nstdout: {stdout}\nstderr: {stderr}"
    );
}

#[test]
fn test_log_no_logs_found() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.build]
type = "shell"
script = "echo ok"
"#,
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "log",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("No logs found"), "unexpected: {stdout}");
}

#[test]
fn test_log_after_build() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.build]
type = "shell"
script = "echo hello_from_build"
"#,
    )
    .unwrap();

    let build = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(build.status.success(), "build should succeed");

    let log = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "log",
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(log.status.success(), "log build should succeed");
    let stdout = String::from_utf8_lossy(&log.stdout);
    assert!(
        stdout.contains("hello_from_build"),
        "log should contain build output, got: {stdout}"
    );
}

#[test]
fn test_log_lists_recipes() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.alpha]
type = "shell"
script = "echo alpha"

[recipe.beta]
type = "shell"
script = "echo beta"
"#,
    )
    .unwrap();

    let build = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
            "alpha",
            "beta",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(build.status.success());

    let log = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "log",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(log.status.success());
    let stdout = String::from_utf8_lossy(&log.stdout);
    assert!(stdout.contains("alpha"), "should list alpha log");
    assert!(stdout.contains("beta"), "should list beta log");
}

#[test]
fn test_log_missing_recipe_exits_nonzero() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.build]
type = "shell"
script = "echo ok"
"#,
    )
    .unwrap();

    let log = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "log",
            "nonexistent",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(!log.status.success(), "log nonexistent should exit nonzero");
}

#[test]
fn test_plugin_recipe_execution() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    let plugin_dir = root.join(".must").join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("hello.lua"),
        r#"
function execute(ctx)
    return { stdout = "plugin-output:" .. ctx.project_root, stderr = "", success = true }
end
"#,
    )
    .unwrap();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "plugin-test"

[recipe.build]
type = "plugin"
plugin = "hello"
"#,
    )
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "plugin build should succeed\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stdout.contains("plugin-output:"),
        "should contain plugin output, got: {stdout}"
    );
}

#[test]
fn test_plugin_recipe_list() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    let plugin_dir = root.join(".must").join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("greet.lua"),
        r#"
function execute(ctx)
    return { stdout = "hello", stderr = "", success = true }
end
"#,
    )
    .unwrap();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "plugin-list"

[recipe.greet]
type = "plugin"
plugin = "greet"
"#,
    )
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "list",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("greet"),
        "should list greet recipe: {stdout}"
    );
    assert!(
        stdout.contains("plugin"),
        "should show plugin type: {stdout}"
    );
}

#[test]
fn test_log_clear() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "test"

[recipe.build]
type = "shell"
script = "echo hello"
"#,
    )
    .unwrap();

    let build = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(build.status.success());

    let clear = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "log",
            "--clear",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(clear.status.success());
    let stdout = String::from_utf8_lossy(&clear.stdout);
    assert!(
        stdout.contains("Cleared"),
        "should confirm cleared: {stdout}"
    );

    let log = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "log",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(log.status.success());
    let stdout = String::from_utf8_lossy(&log.stdout);
    assert!(
        stdout.contains("No logs found"),
        "logs should be empty after clear: {stdout}"
    );
}

#[test]
fn test_plugin_list_command() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    let plugin_dir = root.join(".must").join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("hello.lua"),
        r#"
function execute(ctx)
    return { stdout = "hi", stderr = "", success = true }
end
"#,
    )
    .unwrap();
    std::fs::write(plugin_dir.join("bad.lua"), "not valid lua {{{{").unwrap();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "plugin-list-test"
"#,
    )
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "plugin",
            "list",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("hello"),
        "should list hello plugin: {stdout}"
    );
    assert!(stdout.contains("bad"), "should list bad plugin: {stdout}");
    assert!(stdout.contains("ok"), "hello should be valid: {stdout}");
    assert!(
        stdout.contains("invalid"),
        "bad should be invalid: {stdout}"
    );
}

#[test]
fn test_plugin_check_valid() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    let plugin_dir = root.join(".must").join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("valid.lua"),
        r#"
function execute(ctx)
    return { stdout = "ok", stderr = "", success = true }
end
"#,
    )
    .unwrap();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "plugin-check"
"#,
    )
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "plugin",
            "check",
            "valid",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("valid"), "should confirm valid: {stdout}");
}

#[test]
fn test_plugin_check_invalid_exits_nonzero() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    let plugin_dir = root.join(".must").join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(plugin_dir.join("broken.lua"), "bad lua {{{{").unwrap();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "plugin-check"
"#,
    )
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "plugin",
            "check",
            "broken",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(!output.status.success(), "invalid plugin should fail");
}

#[test]
fn test_foreach_discovers_subprojects() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    let alpha = root.join("alpha");
    let beta = root.join("beta");
    let gamma = root.join("gamma");
    std::fs::create_dir_all(&alpha).unwrap();
    std::fs::create_dir_all(&beta).unwrap();
    std::fs::create_dir_all(&gamma).unwrap();

    std::fs::write(
        alpha.join("Mustfile.toml"),
        r#"
[project]
name = "alpha"

[recipe.build]
type = "shell"
script = "echo alpha-built"
"#,
    )
    .unwrap();

    std::fs::write(
        beta.join("Mustfile.toml"),
        r#"
[project]
name = "beta"

[recipe.build]
type = "shell"
script = "echo beta-built"
"#,
    )
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args(["foreach", "build"])
        .current_dir(root)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "foreach should succeed\nstdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains("alpha"), "should mention alpha: {stdout}");
    assert!(stdout.contains("beta"), "should mention beta: {stdout}");
    assert!(
        !stdout.contains("gamma"),
        "should not mention gamma (no Mustfile.toml): {stdout}"
    );
}

#[test]
fn test_foreach_with_filter() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    let lib_a = root.join("lib-a");
    let lib_b = root.join("lib-b");
    let app = root.join("app");
    std::fs::create_dir_all(&lib_a).unwrap();
    std::fs::create_dir_all(&lib_b).unwrap();
    std::fs::create_dir_all(&app).unwrap();

    for (subdir, name) in [(&lib_a, "lib-a"), (&lib_b, "lib-b"), (&app, "app")] {
        std::fs::write(
            subdir.join("Mustfile.toml"),
            format!(
                r#"
[project]
name = "{name}"

[recipe.build]
type = "shell"
script = "echo {name}-built"
"#,
            ),
        )
        .unwrap();
    }

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args(["foreach", "build", "--filter", "lib-*"])
        .current_dir(root)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "foreach with filter should succeed\nstdout: {stdout}"
    );
    assert!(stdout.contains("lib-a"), "should contain lib-a: {stdout}");
    assert!(stdout.contains("lib-b"), "should contain lib-b: {stdout}");
    assert!(
        !stdout.contains("app"),
        "should not contain app (filtered out): {stdout}"
    );
}

#[test]
fn test_foreach_no_subprojects() {
    let dir = tempfile::TempDir::new().unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args(["foreach", "build"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("No sub-projects found"),
        "should report no sub-projects: {stdout}"
    );
}

#[test]
fn test_foreach_failure_propagates() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    let good = root.join("good");
    let bad = root.join("bad");
    std::fs::create_dir_all(&good).unwrap();
    std::fs::create_dir_all(&bad).unwrap();

    std::fs::write(
        good.join("Mustfile.toml"),
        r#"
[project]
name = "good"

[recipe.build]
type = "shell"
script = "echo ok"
"#,
    )
    .unwrap();

    std::fs::write(
        bad.join("Mustfile.toml"),
        r#"
[project]
name = "bad"

[recipe.build]
type = "shell"
script = "exit 1"
"#,
    )
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args(["foreach", "build"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "foreach should fail when sub-project fails"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("✗"), "should show failure icon: {stdout}");
}

#[test]
fn test_diff_after_two_builds() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "diff-test"

[recipe.build]
type = "shell"
script = "echo ok"
"#,
    )
    .unwrap();

    let build1 = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(build1.status.success());

    let build2 = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(build2.status.success());

    let diff = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "diff",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(diff.status.success());
    let stdout = String::from_utf8_lossy(&diff.stdout);
    assert!(
        stdout.contains("build"),
        "should mention build recipe: {stdout}"
    );
    assert!(
        stdout.contains("unchanged") || stdout.contains("changed"),
        "should have diff output: {stdout}"
    );
}

#[test]
fn test_must_args_env_var() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "args-test"

[recipe.build]
type = "shell"
script = "echo args=$MUST_ARGS"

[recipe.build.env]
MUST_ARGS = "${MUST_ARGS}"
"#,
    )
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .env("MUST_ARGS", "hello world")
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("args=hello world"),
        "should contain MUST_ARGS, got: {stdout}"
    );
}

#[test]
fn test_plugin_install_from_local_file() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    let src = root.join("my-plugin.lua");
    std::fs::write(
        &src,
        r#"
function execute(ctx)
    return { stdout = "installed!", stderr = "", success = true }
end
"#,
    )
    .unwrap();

    let plugin_dir = root.join(".must").join("plugins");

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "plugin-install-test"
"#,
    )
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "plugin",
            "install",
            &src.to_string_lossy(),
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "plugin install should succeed");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Installed"),
        "should confirm install: {stdout}"
    );

    assert!(
        plugin_dir.join("my-plugin.lua").exists(),
        "plugin file should exist"
    );
}

#[test]
fn test_plugin_remove() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    let plugin_dir = root.join(".must").join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("temp.lua"),
        r#"
function execute(ctx)
    return { stdout = "ok", stderr = "", success = true }
end
"#,
    )
    .unwrap();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "plugin-remove-test"
"#,
    )
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "plugin",
            "remove",
            "temp",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(
        !plugin_dir.join("temp.lua").exists(),
        "plugin should be removed"
    );
}

#[test]
fn test_bridge_makefile_explicit() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "bridge-make-test"

[recipe.build]
type    = "bridge"
package = "make"
script  = "make hello"
"#,
    )
    .unwrap();

    std::fs::write(root.join("Makefile"), "hello:\n\techo hello-from-make\n").unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("hello-from-make"),
            "should contain make output, got: {stdout}"
        );
    }
}

#[test]
fn test_bridge_justfile_explicit() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "bridge-just-test"

[recipe.fmt]
type    = "bridge"
package = "just"
script  = "just fmt"
"#,
    )
    .unwrap();

    std::fs::write(root.join("justfile"), "fmt:\n\techo formatted-by-just\n").unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "fmt",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("formatted-by-just"),
            "should contain just output, got: {stdout}"
        );
    }
}

#[test]
fn test_bridge_npm_explicit() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "bridge-npm-test"

[recipe.build]
type    = "bridge"
package = "npm"
script  = "npm run build"
"#,
    )
    .unwrap();

    std::fs::write(
        root.join("package.json"),
        r#"{ "scripts": { "build": "echo npm-build-output" } }"#,
    )
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("npm-build-output"),
            "should contain npm output, got: {stdout}"
        );
    }
}

#[test]
fn test_bridge_gradle_explicit() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "bridge-gradle-test"

[recipe.build]
type    = "bridge"
package = "gradle"
script  = "gradle tasks"
"#,
    )
    .unwrap();

    std::fs::write(root.join("build.gradle"), "").unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("tasks") || stdout.contains("BUILD"),
            "should contain gradle output, got: {stdout}"
        );
    }
}

#[test]
fn test_bridge_rake_explicit() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "bridge-rake-test"

[recipe.build]
type    = "bridge"
package = "rake"
script  = "rake hello"
"#,
    )
    .unwrap();

    std::fs::write(
        root.join("Rakefile"),
        "task :hello do\n  puts 'hello-from-rake'\nend\n",
    )
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("hello-from-rake"),
            "should contain rake output, got: {stdout}"
        );
    }
}

#[test]
fn test_bridge_invoke_explicit() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "bridge-invoke-test"

[recipe.build]
type    = "bridge"
package = "invoke"
script  = "invoke hello"
"#,
    )
    .unwrap();

    std::fs::write(
        root.join("tasks.py"),
        "from invoke import task\n@task\ndef hello(ctx):\n    print('hello-from-invoke')\n",
    )
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("hello-from-invoke"),
            "should contain invoke output, got: {stdout}"
        );
    }
}

#[test]
fn test_bridge_cache_is_none() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "bridge-cache-test"

[recipe.build]
type    = "bridge"
package = "make"
script  = "make hello"
cache   = "none"
"#,
    )
    .unwrap();

    std::fs::write(root.join("Makefile"), "hello:\n\techo no-cache\n").unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("no-cache"),
            "should contain output, got: {stdout}"
        );
        assert!(
            !stdout.contains("from_cache"),
            "bridge should never report from_cache"
        );
    }
}

#[test]
fn test_autodetect_makefile() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(root.join("Makefile"), "hello:\n\techo autodetected-make\n").unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("auto-detected"),
        "should show auto-detect message, got stderr: {stderr}"
    );

    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("autodetected-make"),
            "should contain make output, got: {stdout}"
        );
    }
}

#[test]
fn test_autodetect_makefile_test_target() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Makefile"),
        "test:\n\techo autodetected-make-test\n",
    )
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "test",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("autodetected-make-test"),
            "should contain make test output, got: {stdout}"
        );
    }
}

#[test]
fn test_autodetect_justfile() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(root.join("justfile"), "build:\n\techo autodetected-just\n").unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("auto-detected"),
        "should show auto-detect message, got stderr: {stderr}"
    );

    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("autodetected-just"),
            "should contain just output, got: {stdout}"
        );
    }
}

#[test]
fn test_autodetect_package_json() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("package.json"),
        r#"{ "scripts": { "build": "echo autodetected-npm-build" } }"#,
    )
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("auto-detected"),
        "should show auto-detect message, got stderr: {stderr}"
    );

    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("autodetected-npm-build"),
            "should contain npm output, got: {stdout}"
        );
    }
}

#[test]
fn test_autodetect_multi_tool() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(root.join("Makefile"), "build:\n\techo multi-make-build\n").unwrap();

    std::fs::write(
        root.join("package.json"),
        r#"{ "scripts": { "build": "echo multi-npm-build" } }"#,
    )
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "list",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    let combined = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    assert!(
        combined.contains("auto-detected"),
        "should show auto-detect message, got: {combined}"
    );

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "list",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("build"),
        "should have unprefixed build recipe"
    );
    assert!(
        stdout.contains("npm-build"),
        "should have prefixed npm-build recipe"
    );
}

#[test]
fn test_autodetect_no_files_error() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    assert!(!output.status.success());
    let combined = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    assert!(
        combined.contains("no Mustfile.toml") || combined.contains("no build files"),
        "should error about missing files, got: {combined}"
    );
}

#[test]
fn test_autodetect_list_shows_bridge_recipes() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(root.join("Makefile"), "build:\n\techo hi\n").unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "list",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("build"), "should list build recipe");
    assert!(stdout.contains("test"), "should list test recipe");
    assert!(stdout.contains("bridge"), "should show bridge type");
}

#[test]
fn test_bridge_maven_explicit() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "bridge-maven-test"

[recipe.build]
type    = "bridge"
package = "mvn"
script  = "mvn --version"
"#,
    )
    .unwrap();

    std::fs::write(root.join("pom.xml"), "<project></project>").unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("Maven") || stdout.contains("Apache"),
            "should contain maven output, got: {stdout}"
        );
    }
}

#[test]
fn test_bridge_sbt_explicit() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "bridge-sbt-test"

[recipe.build]
type    = "bridge"
package = "sbt"
script  = "sbt --version"
"#,
    )
    .unwrap();

    std::fs::write(root.join("build.sbt"), "").unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(!stdout.is_empty(), "should have sbt output");
    }
}

#[test]
fn test_bridge_dry_run() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();

    std::fs::write(
        root.join("Mustfile.toml"),
        r#"
[project]
name = "bridge-dry-test"

[recipe.build]
type    = "bridge"
package = "make"
script  = "make dangerous-target"
"#,
    )
    .unwrap();

    std::fs::write(root.join("Makefile"), "dangerous-target:\n\texit 1\n").unwrap();

    let normal = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    let dry = std::process::Command::new(env!("CARGO_BIN_EXE_must"))
        .args([
            "--file",
            &root.join("Mustfile.toml").to_string_lossy(),
            "--dry-run",
            "build",
        ])
        .current_dir(root)
        .output()
        .unwrap();

    assert!(dry.status.success(), "dry-run should always succeed");
    assert!(
        !normal.status.success(),
        "normal run should fail with exit 1"
    );
}
