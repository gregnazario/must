use crate::triple::{Os, Triple};
use std::path::PathBuf;
use std::process::Command;

/// Check if a Rust target is installed via rustup.
///
/// Runs `rustup target list --installed` and checks if `target` appears in the
/// output. Returns `None` when rustup is not available; `"host"` is always installed.
pub fn rust_target_installed(target: &str) -> Option<bool> {
    if target == "host" {
        return Some(true);
    }

    let output = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    Some(stdout.lines().any(|line| line.trim() == target))
}

/// Get the install hint for a missing Rust target.
pub fn rust_install_hint(target: &str) -> String {
    format!("Run: rustup target add {target}")
}

/// Check if Go is installed by running `go version`.
pub fn go_installed() -> bool {
    Command::new("go")
        .arg("version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Get the Go install hint.
pub fn go_install_hint() -> String {
    "Install Go from https://go.dev/dl/ or via your OS package manager".to_string()
}

/// Search PATH for a binary with the given name. Returns the full path if found.
fn which_in_path(name: &str) -> Option<PathBuf> {
    which_in(
        std::env::var_os("PATH")
            .iter()
            .flat_map(|p| std::env::split_paths(p)),
        name,
    )
}

fn which_in(dirs: impl IntoIterator<Item = PathBuf>, name: &str) -> Option<PathBuf> {
    let candidates = if cfg!(windows) {
        vec![
            name.to_string(),
            format!("{name}.exe"),
            format!("{name}.cmd"),
            format!("{name}.bat"),
        ]
    } else {
        vec![name.to_string()]
    };
    dirs.into_iter()
        .flat_map(|dir| candidates.iter().map(move |c| dir.join(c)))
        .find(|p| p.is_file())
}

/// The directories searched for a toolchain that is not on the PATH.
fn toolchain_dirs() -> Vec<PathBuf> {
    #[cfg(unix)]
    let mut dirs = vec![
        PathBuf::from("/usr/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/opt/homebrew/opt/llvm/bin"),
    ];
    #[cfg(windows)]
    let mut dirs: Vec<PathBuf> = Vec::new();

    #[cfg(unix)]
    for version in 14..=17u32 {
        dirs.push(PathBuf::from(format!("/usr/lib/llvm-{}/bin", version)));
    }
    dirs
}

/// Scan for a C cross-compiler for the given triple.
///
/// Looks for `<triple>-gcc` then `<triple>-clang` in:
///   - PATH (via which-style search)
///   - /usr/bin, /usr/local/bin
///   - /opt/homebrew/bin, /opt/homebrew/opt/llvm/bin (macOS)
///   - /usr/lib/llvm-14/bin through /usr/lib/llvm-17/bin (Ubuntu)
///
/// Returns the full path to the first found compiler, or `None`.
pub fn discover_c_compiler(triple: &Triple) -> Option<PathBuf> {
    discover_cross_compiler(&triple.raw)
}

/// Scan for a C cross-compiler for a target, in the places
/// [`discover_c_compiler`] searches.
///
/// The target is used as written, so `<target>-gcc` and `<target>-clang` are
/// also found for targets that [`Triple::parse`] rejects, such as
/// `armv7-unknown-linux-gnueabihf`.
pub fn discover_cross_compiler(target: &str) -> Option<PathBuf> {
    let dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .iter()
        .flat_map(|p| std::env::split_paths(p))
        .chain(toolchain_dirs())
        .collect();
    cross_compiler_in(target, &dirs)
}

fn cross_compiler_in(target: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    [format!("{target}-gcc"), format!("{target}-clang")]
        .into_iter()
        .find_map(|name| which_in(dirs.iter().cloned(), &name))
}

/// Check if any C compiler is available for this triple.
pub fn c_compiler_available(triple: &Triple) -> bool {
    if triple.is_host() {
        // For host, just check if `cc` or `gcc` exists in PATH
        which_in_path("cc").is_some() || which_in_path("gcc").is_some()
    } else {
        discover_c_compiler(triple).is_some()
    }
}

/// Return an OS-appropriate install hint for the C cross-compiler.
///
/// On Linux: suggests apt-get with a gcc cross package.
/// On macOS: suggests brew with FiloSottile/musl-cross or dockcross.
/// Fallback: generic install hint.
pub fn c_install_hint(triple: &Triple) -> String {
    let host = Triple::host();
    match host.os {
        Os::Linux => {
            // Derive short package name, e.g. aarch64-linux-gnu from aarch64-unknown-linux-gnu
            let short = triple.raw.replace("-unknown-", "-").replace("-none-", "-");
            format!(
                "Run: sudo apt-get install gcc-{} (e.g. gcc-aarch64-linux-gnu)",
                short
            )
        }
        Os::Macos => format!(
            "Run: brew install FiloSottile/musl-cross/{} or use a dockcross container",
            triple.raw
        ),
        Os::Windows => format!(
            "Install a cross-compiler for {} or use cross = \"container\"",
            triple.raw
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::triple::Triple;

    #[test]
    fn test_rust_install_hint_contains_rustup_target_add() {
        let hint = rust_install_hint("aarch64-unknown-linux-gnu");
        assert!(hint.contains("rustup target add"));
        assert!(hint.contains("aarch64-unknown-linux-gnu"));
    }

    #[test]
    fn test_rust_install_hint_host() {
        let hint = rust_install_hint("host");
        assert!(hint.contains("rustup target add"));
        assert!(hint.contains("host"));
    }

    #[test]
    fn test_go_install_hint_contains_go_dev() {
        let hint = go_install_hint();
        assert!(hint.contains("go.dev"));
    }

    // Note: rust_target_installed and go_installed are integration-style tests
    // that depend on the host environment. We don't assert a specific result,
    // but we verify they don't panic.
    #[test]
    fn test_rust_target_installed_does_not_panic() {
        let _ = rust_target_installed("x86_64-unknown-linux-gnu");
    }

    #[test]
    fn test_rust_target_installed_host_returns_true() {
        assert_eq!(rust_target_installed("host"), Some(true));
    }

    #[test]
    fn test_go_installed_does_not_panic() {
        let _ = go_installed();
    }

    #[test]
    fn test_discover_c_compiler_host_does_not_panic() {
        let triple = Triple::host();
        let _ = c_compiler_available(&triple);
    }

    #[test]
    fn cross_compiler_is_found_for_a_target_the_parser_rejects() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dirs = [tmp.path().join("first"), tmp.path().join("second")];
        for dir in &dirs {
            std::fs::create_dir_all(dir).unwrap();
        }
        let target = "armv7-unknown-linux-gnueabihf";
        assert!(Triple::parse(target).is_err());
        assert_eq!(cross_compiler_in(target, &dirs), None);

        let clang = dirs[1].join(format!("{target}-clang"));
        std::fs::write(&clang, "").unwrap();
        assert_eq!(cross_compiler_in(target, &dirs), Some(clang));

        let gcc = dirs[0].join(format!("{target}-gcc"));
        std::fs::write(&gcc, "").unwrap();
        assert_eq!(
            cross_compiler_in(target, &dirs),
            Some(gcc),
            "-gcc is preferred over -clang wherever either is"
        );
    }

    #[test]
    fn test_c_install_hint_contains_triple() {
        let triple = Triple::parse("aarch64-unknown-linux-gnu").unwrap();
        let hint = c_install_hint(&triple);
        assert!(
            hint.contains("aarch64"),
            "expected hint to contain 'aarch64', got: {}",
            hint
        );
    }
}
