use crate::error::{Error, Result};
use crate::output::{print_error, print_output};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::time::Duration;

/// Check a Command spawn result, converting NotFound to ToolNotFound.
pub fn run_status(
    result: std::io::Result<ExitStatus>,
    tool: &str,
    hint: &str,
) -> Result<ExitStatus> {
    match result {
        Ok(status) => Ok(status),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(Error::ToolNotFound {
            tool: tool.to_string(),
            hint: hint.to_string(),
        }),
        Err(e) => Err(Error::Io(e)),
    }
}

/// Captured output from a spawned command.
pub struct CommandOutput {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

/// Spawn a command with piped stdout/stderr. Streams output live and captures it.
pub fn run_command(cmd: &mut Command, tool: &str, hint: &str) -> Result<CommandOutput> {
    run_command_with_grace(cmd, tool, hint, Duration::from_secs(10))
}

/// Like [`run_command`], but gives up waiting for output `grace` after the
/// child exits. A grandchild that inherits the pipes (e.g. `my-server &`)
/// would otherwise block the reader threads forever.
pub fn run_command_with_grace(
    cmd: &mut Command,
    tool: &str,
    hint: &str,
    grace: Duration,
) -> Result<CommandOutput> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(Error::ToolNotFound {
                tool: tool.to_string(),
                hint: hint.to_string(),
            });
        }
        Err(e) => return Err(Error::Io(e)),
    };

    let stdout_pipe = child.stdout.take().unwrap();
    let stderr_pipe = child.stderr.take().unwrap();

    enum Pipe {
        Out(Option<String>),
        Err(Option<String>),
    }

    let (tx, rx) = std::sync::mpsc::channel::<Pipe>();
    let stdout_tx = tx.clone();

    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout_pipe);
        let mut buf = Vec::new();
        while let Ok(Some(line)) = read_line_lossy(&mut reader, &mut buf) {
            print_output(&line);
            let _ = stdout_tx.send(Pipe::Out(Some(line)));
        }
        let _ = stdout_tx.send(Pipe::Out(None));
    });

    std::thread::spawn(move || {
        let mut reader = BufReader::new(stderr_pipe);
        let mut buf = Vec::new();
        while let Ok(Some(line)) = read_line_lossy(&mut reader, &mut buf) {
            print_error(&line);
            let _ = tx.send(Pipe::Err(Some(line)));
        }
        let _ = tx.send(Pipe::Err(None));
    });

    let status = child.wait().map_err(Error::Io)?;
    let deadline = std::time::Instant::now() + grace;
    let mut stdout = String::new();
    let mut stderr = String::new();
    let mut open_pipes = 2;
    while open_pipes > 0 {
        let timeout = deadline.saturating_duration_since(std::time::Instant::now());
        match rx.recv_timeout(timeout) {
            Ok(Pipe::Out(Some(l))) => {
                stdout.push_str(&l);
                stdout.push('\n');
            }
            Ok(Pipe::Err(Some(l))) => {
                stderr.push_str(&l);
                stderr.push('\n');
            }
            Ok(Pipe::Out(None)) | Ok(Pipe::Err(None)) => open_pipes -= 1,
            Err(_) => break,
        }
    }

    Ok(CommandOutput {
        status,
        stdout,
        stderr,
    })
}

fn read_line_lossy(
    reader: &mut impl BufRead,
    buf: &mut Vec<u8>,
) -> std::io::Result<Option<String>> {
    buf.clear();
    if reader.read_until(b'\n', buf)? == 0 {
        return Ok(None);
    }
    let line = String::from_utf8_lossy(buf);
    let line = line.strip_suffix('\n').unwrap_or(&line);
    let line = line.strip_suffix('\r').unwrap_or(line);
    Ok(Some(line.to_owned()))
}

/// Create a shell Command: `sh -c <script>` on Unix, `cmd /C <script>` on Windows.
pub fn shell_command(script: &str) -> Command {
    let mut cmd = Command::new(shell_program());
    cmd.arg(shell_arg()).arg(script);
    cmd
}

/// Returns the shell binary name for the current platform.
pub fn shell_program() -> &'static str {
    if cfg!(windows) { "cmd" } else { "sh" }
}

/// Returns the shell flag for inline scripts (`-c` on Unix, `/C` on Windows).
pub fn shell_arg() -> &'static str {
    if cfg!(windows) { "/C" } else { "-c" }
}

/// Format a script for human-readable display.
pub fn shell_display(script: &str) -> String {
    if cfg!(windows) {
        format!("cmd /C \"{script}\"")
    } else {
        format!("sh -c '{script}'")
    }
}

/// Write `contents` to `path` and make it executable.
///
/// The file is written by a child process so that this process never holds
/// it open for writing. Such a descriptor is copied into every child that
/// any thread forks or spawns while it is open, and the copy keeps the file
/// locked against execution until that child calls `exec`; running the file
/// before then fails with `ETXTBSY` ("Text file busy").
#[cfg(unix)]
pub fn write_executable(path: &Path, contents: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    let mut child = shell_command("cat > \"$1\"")
        .arg("write_executable")
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(Error::Io)?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let write = stdin.write_all(contents);
    drop(stdin);
    let output = child.wait_with_output().map_err(Error::Io)?;
    let reason = match write {
        Err(e) => Some(e.to_string()),
        Ok(()) if !output.status.success() => {
            Some(format!("exit code {}", output.status.code().unwrap_or(-1)))
        }
        Ok(()) => None,
    };
    if let Some(reason) = reason {
        return Err(Error::Io(std::io::Error::other(format!(
            "failed to write {}: {reason}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ))));
    }
    let mut permissions = std::fs::metadata(path).map_err(Error::Io)?.permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(path, permissions).map_err(Error::Io)
}

/// Join an argument list for display the way it would be typed in a POSIX
/// shell: an argument is double-quoted unless every character of it is one
/// the shell passes through unchanged, and backslashes are kept as they are.
pub fn display_args(args: &[String]) -> String {
    args.iter()
        .map(|arg| quote_for_display(arg))
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote_for_display(arg: &str) -> String {
    if !arg.is_empty() && arg.chars().all(is_plain) {
        return arg.to_string();
    }
    let mut quoted = String::from("\"");
    let mut rest = arg.chars().peekable();
    while let Some(ch) = rest.next() {
        match ch {
            '"' | '$' | '`' => {
                quoted.push('\\');
                quoted.push(ch);
            }
            '\\' if rest
                .peek()
                .is_none_or(|next| matches!(next, '"' | '\\' | '$' | '`' | '\n')) =>
            {
                quoted.push_str("\\\\")
            }
            _ => quoted.push(ch),
        }
    }
    quoted.push('"');
    quoted
}

fn is_plain(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(c, '_' | '%' | '+' | ',' | '-' | '.' | '/' | ':' | '=' | '@')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    unsafe extern "C" {
        fn usleep(microseconds: u32) -> i32;
    }

    #[test]
    #[cfg(unix)]
    fn write_executable_creates_a_runnable_file() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("a dir with 'quotes' and $dollar");
        std::fs::create_dir(&dir).unwrap();
        let exe = dir.join("tool name");
        let script = b"#!/bin/sh\necho \"args: $#\"\n";
        write_executable(&exe, script).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), script);
        let mode = std::fs::metadata(&exe).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
        let out = Command::new(&exe).arg("x").output().unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, b"args: 1\n");
    }

    #[test]
    #[cfg(unix)]
    fn write_executable_replaces_an_existing_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let exe = tmp.path().join("tool");
        std::fs::write(&exe, "much longer previous contents").unwrap();
        write_executable(&exe, b"#!/bin/sh\nexit 0\n").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"#!/bin/sh\nexit 0\n");
    }

    fn shell_message_for(path: &Path) -> String {
        let output = shell_command("cat > \"$1\"")
            .arg("write_executable")
            .arg(path)
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stderr).trim().to_string()
    }

    #[test]
    #[cfg(unix)]
    fn write_executable_reports_a_failed_write() {
        let tmp = tempfile::TempDir::new().unwrap();
        let missing = tmp.path().join("missing").join("tool");
        let err = write_executable(&missing, b"x").unwrap_err();
        let message = err.to_string();
        assert!(
            message.contains(&shell_message_for(&missing)),
            "the error should carry the child's stderr: {message}"
        );
    }

    #[test]
    #[cfg(unix)]
    fn write_executable_reports_a_write_that_fails_part_way() {
        let tmp = tempfile::TempDir::new().unwrap();
        let missing = tmp.path().join("missing").join("tool");
        let larger_than_the_pipe = vec![b'#'; 4 * 1024 * 1024];
        let err = write_executable(&missing, &larger_than_the_pipe).unwrap_err();
        let message = err.to_string();
        assert!(
            message.contains("Broken pipe"),
            "the write itself should fail: {message}"
        );
        assert!(
            message.contains(&shell_message_for(&missing)),
            "the error should still say why the child exited: {message}"
        );
    }

    #[test]
    #[cfg(unix)]
    fn executable_stays_runnable_while_other_threads_spawn() {
        use std::os::unix::process::CommandExt;
        use std::sync::mpsc;

        let tmp = tempfile::TempDir::new().unwrap();
        let exe = tmp.path().join("tool");
        let mut script = b"#!/bin/sh\nexit 0\n#".to_vec();
        script.resize(script.len() + 32 * 1024 * 1024, b'#');
        let spawners: Vec<_> = (0..4)
            .map(|_| {
                let (stop_tx, stop_rx) = mpsc::channel::<()>();
                let thread = std::thread::spawn(move || {
                    while let Err(mpsc::TryRecvError::Empty) = stop_rx.try_recv() {
                        let mut cmd = Command::new("true");
                        unsafe {
                            cmd.pre_exec(|| {
                                usleep(5_000);
                                Ok(())
                            });
                        }
                        let _ = cmd.status();
                    }
                });
                (thread, stop_tx)
            })
            .collect();

        for _ in 0..4 {
            write_executable(&exe, &script).unwrap();
            let status = Command::new(&exe).status().unwrap();
            assert!(status.success());
        }

        for (thread, stop_tx) in spawners {
            drop(stop_tx);
            thread.join().unwrap();
        }
    }

    #[test]
    fn display_args_quotes_only_arguments_with_spaces() {
        let args = ["build", "-ldflags", "-s -w", ".", ""].map(String::from);
        assert_eq!(display_args(&args), "build -ldflags \"-s -w\" . \"\"");
    }

    #[test]
    fn display_args_keeps_backslashes_and_escapes_shell_specials() {
        let args = [
            r"C:\Program Files\x",
            "a\"b",
            "a\\\"b",
            r"C:\dir\",
            "$HOME",
            "it's",
            "-DMSG='hello'",
            "*.rs",
            "a;b",
            "plain_-.%+,:=/@",
        ]
        .map(String::from);
        assert_eq!(
            display_args(&args),
            r#""C:\Program Files\x" "a\"b" "a\\\"b" "C:\dir\\" "\$HOME" "it's" "-DMSG='hello'" "*.rs" "a;b" plain_-.%+,:=/@"#
        );
    }

    #[test]
    #[cfg(unix)]
    fn displayed_arguments_come_back_unchanged_from_the_shell() {
        let args = [
            "plain",
            "",
            "with space",
            "it's",
            "-DMSG='hello'",
            "*.rs",
            "a;b",
            "a|b",
            "a&b",
            "a>b",
            "a(b)",
            "~home",
            "#comment",
            "a{b,c}",
            "$HOME",
            "`id`",
            "a\"b",
            r"C:\Program Files\x",
            r"C:\dir\",
            "backslash\\\nbefore a newline",
            "tab\there",
            "héllo",
        ]
        .map(String::from);
        let script = format!(
            "for a in {}; do printf '%s\\n##END##\\n' \"$a\"; done",
            display_args(&args)
        );
        let mut cmd = shell_command(&script);
        let out =
            run_command(&mut cmd, "sh", "A shell is required").expect("sh should be available");
        assert!(out.status.success(), "{}", out.stderr);
        let mut expected = String::new();
        for arg in &args {
            expected.push_str(arg);
            expected.push_str("\n##END##\n");
        }
        assert_eq!(out.stdout, expected);
    }

    #[test]
    #[cfg(unix)]
    fn captures_stdout_and_exit_status() {
        let mut cmd = shell_command("echo hello");
        let out =
            run_command(&mut cmd, "sh", "A shell is required").expect("sh should be available");
        assert!(out.status.success());
        assert!(out.stdout.contains("hello"));
    }

    #[test]
    #[cfg(unix)]
    fn returns_despite_lingering_grandchild() {
        let mut cmd = shell_command("echo started; sleep 30 &");
        let start = std::time::Instant::now();
        let out = run_command_with_grace(
            &mut cmd,
            "sh",
            "A shell is required",
            Duration::from_millis(300),
        )
        .expect("sh should be available");
        assert!(out.status.success());
        assert!(out.stdout.contains("started"));
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    #[cfg(unix)]
    fn keeps_reading_after_invalid_utf8() {
        let mut cmd =
            shell_command("printf 'ok\\377\\n'; head -c 200000 /dev/zero; printf '\\nafter\\n'");
        let out =
            run_command(&mut cmd, "sh", "A shell is required").expect("sh should be available");
        assert!(out.status.success());
        assert!(out.stdout.starts_with("ok\u{FFFD}\n"));
        assert!(out.stdout.ends_with("\nafter\n"));
        assert_eq!(
            out.stdout.len(),
            "ok\u{FFFD}\n".len() + 200000 + "\nafter\n".len()
        );
    }

    #[test]
    #[cfg(unix)]
    fn invalid_utf8_on_stderr_does_not_fail_the_command() {
        let mut cmd = shell_command("printf 'bad\\377byte\\n' >&2; echo done");
        let out =
            run_command(&mut cmd, "sh", "A shell is required").expect("sh should be available");
        assert!(out.status.success());
        assert_eq!(out.stdout, "done\n");
        assert_eq!(out.stderr, "bad\u{FFFD}byte\n");
    }

    #[test]
    fn missing_tool_maps_to_tool_not_found() {
        let mut cmd = Command::new("must-definitely-not-a-real-tool-42");
        match run_command(&mut cmd, "must-definitely-not-a-real-tool-42", "nope") {
            Err(Error::ToolNotFound { .. }) => {}
            Err(e) => panic!("expected ToolNotFound, got {e:?}"),
            Ok(_) => panic!("expected ToolNotFound, got Ok"),
        }
    }
}
