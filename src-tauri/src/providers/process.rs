//! Child-process runner for CLI providers: stdin, capped stdout/stderr,
//! timeout and cancellation that kill the whole process tree.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

pub const MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Killed {
    Timeout,
    Cancelled,
    OutputCap,
}

#[derive(Debug)]
pub struct ProcOutput {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub killed: Option<Killed>,
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // A GUI app must not flash a console window for each run.
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Own process group so we can kill the whole tree.
        cmd.process_group(0);
    }
    cmd
}

fn kill_tree(child: &mut std::process::Child) {
    let pid = child.id();
    #[cfg(windows)]
    {
        let mut k = command(Path::new("taskkill"));
        let _ = k
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-KILL", &format!("-{pid}")])
            .status();
    }
    let _ = child.kill();
}

fn reader<R: Read + Send + 'static>(
    mut r: R,
    over: Arc<AtomicBool>,
) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut out = Vec::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out.len() + n > MAX_OUTPUT_BYTES {
                        over.store(true, Ordering::SeqCst);
                        break;
                    }
                    out.extend_from_slice(&buf[..n]);
                }
            }
        }
        out
    })
}

/// Run to completion, or until timeout/cancel/output cap, then kill the tree.
pub fn run(
    mut cmd: Command,
    cwd: &Path,
    stdin: &[u8],
    timeout: Duration,
    cancel: &AtomicBool,
) -> std::io::Result<ProcOutput> {
    let mut child = cmd
        .current_dir(cwd)
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let over = Arc::new(AtomicBool::new(false));
    let out_h = reader(child.stdout.take().expect("stdout"), over.clone());
    let err_h = reader(child.stderr.take().expect("stderr"), over.clone());
    if let Some(mut si) = child.stdin.take() {
        let data = stdin.to_vec();
        // Write on a thread so a child that does not read stdin cannot block us.
        thread::spawn(move || {
            let _ = si.write_all(&data);
        });
    }

    let start = Instant::now();
    let mut killed = None;
    let code = loop {
        if let Some(status) = child.try_wait()? {
            break status.code();
        }
        let why = if cancel.load(Ordering::SeqCst) {
            Some(Killed::Cancelled)
        } else if over.load(Ordering::SeqCst) {
            Some(Killed::OutputCap)
        } else if start.elapsed() > timeout {
            Some(Killed::Timeout)
        } else {
            None
        };
        if let Some(w) = why {
            killed = Some(w);
            kill_tree(&mut child);
            break child.wait().ok().and_then(|s| s.code());
        }
        thread::sleep(Duration::from_millis(100));
    };

    // Always decode as UTF-8 bytes; never trust the console code page.
    let stdout = String::from_utf8_lossy(&out_h.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err_h.join().unwrap_or_default()).into_owned();
    if killed.is_none() && over.load(Ordering::SeqCst) {
        killed = Some(Killed::OutputCap);
    }
    Ok(ProcOutput {
        code,
        stdout,
        stderr,
        killed,
    })
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn ping(seconds: u32) -> Command {
        let mut c = command(Path::new("ping"));
        c.args(["-n", &(seconds + 1).to_string(), "127.0.0.1"]);
        c
    }

    #[test]
    fn captures_utf8_stdout() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("t.txt"), "ဗုဒ္ဓ ဓမ္မ\n").unwrap();
        // `type` copies the file's bytes to stdout untouched.
        let mut c = command(Path::new("cmd"));
        c.args(["/d", "/c", "type", "t.txt"]);
        let out = run(
            c,
            dir.path(),
            b"",
            Duration::from_secs(20),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(out.stdout.contains("ဗုဒ္ဓ ဓမ္မ"), "{:?}", out.stdout);
        assert_eq!(out.killed, None);
    }

    #[test]
    fn timeout_kills_the_tree() {
        let dir = tempfile::tempdir().unwrap();
        let t = Instant::now();
        let out = run(
            ping(30),
            dir.path(),
            b"",
            Duration::from_millis(500),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(out.killed, Some(Killed::Timeout));
        assert!(t.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn cancel_kills_the_tree() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let c2 = cancel.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            c2.store(true, Ordering::SeqCst);
        });
        let out = run(ping(30), dir.path(), b"", Duration::from_secs(60), &cancel).unwrap();
        assert_eq!(out.killed, Some(Killed::Cancelled));
    }
}
