//! Finding CLI binaries: user override, then PATH, then known install folders.
//! GUI apps (especially on macOS) often get a short PATH, so the known
//! folders matter.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::process;

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

fn on_path(names: &[&str]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for n in names {
            let p = dir.join(n);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn first_existing(cands: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    cands.into_iter().find(|p| p.is_file())
}

fn unix_dirs() -> Vec<PathBuf> {
    let mut v = vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
    ];
    if let Some(h) = home() {
        v.extend([
            h.join(".local/bin"),
            h.join(".npm-global/bin"),
            h.join(".bun/bin"),
            h.join(".claude/local"),
        ]);
    }
    v
}

pub fn find_claude(override_path: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = override_path.map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    if cfg!(windows) {
        on_path(&["claude.exe"])
            .or_else(|| {
                let h = home()?;
                first_existing([
                    h.join(".local\\bin\\claude.exe"),
                    h.join(".claude\\local\\claude.exe"),
                ])
            })
            .or_else(|| on_path(&["claude.cmd"]))
            .or_else(|| {
                first_existing(
                    [PathBuf::from(std::env::var_os("APPDATA")?).join("npm\\claude.cmd")],
                )
            })
    } else {
        on_path(&["claude"])
            .or_else(|| first_existing(unix_dirs().into_iter().map(|d| d.join("claude"))))
    }
}

/// npm installs Codex as a JS shim plus a native exe; prefer the exe so we
/// avoid a cmd.exe/node layer (cleaner cancel, no console quoting).
fn codex_npm_exe(npm_root: &Path) -> Option<PathBuf> {
    let mut cands = Vec::new();
    for triple in ["x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc"] {
        let pkg = if triple.starts_with("x86") {
            "codex-win32-x64"
        } else {
            "codex-win32-arm64"
        };
        for base in [
            npm_root
                .join("@openai/codex/node_modules/@openai")
                .join(pkg),
            npm_root.join("@openai").join(pkg),
        ] {
            for sub in ["bin", "codex"] {
                cands.push(base.join("vendor").join(triple).join(sub).join("codex.exe"));
            }
        }
    }
    first_existing(cands)
}

pub fn find_codex(override_path: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = override_path.map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    if cfg!(windows) {
        on_path(&["codex.exe"])
            .or_else(|| {
                codex_npm_exe(
                    &PathBuf::from(std::env::var_os("APPDATA")?).join("npm\\node_modules"),
                )
            })
            .or_else(|| on_path(&["codex.cmd"]))
    } else {
        on_path(&["codex"])
            .or_else(|| first_existing(unix_dirs().into_iter().map(|d| d.join("codex"))))
    }
}

/// GitHub Copilot CLI: WinGet installs a native `copilot.exe` (on PATH via
/// WinGet\Links); npm installs a `copilot.cmd` shim.
pub fn find_copilot(override_path: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = override_path.map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    if cfg!(windows) {
        on_path(&["copilot.exe"])
            .or_else(|| {
                first_existing([PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
                    .join("Microsoft\\WinGet\\Links\\copilot.exe")])
            })
            .or_else(|| on_path(&["copilot.cmd"]))
            .or_else(|| {
                first_existing([
                    PathBuf::from(std::env::var_os("APPDATA")?).join("npm\\copilot.cmd")
                ])
            })
    } else {
        on_path(&["copilot"])
            .or_else(|| first_existing(unix_dirs().into_iter().map(|d| d.join("copilot"))))
    }
}

/// `<bin> --version`, first line, or None if it does not run.
pub fn version(bin: &Path) -> Option<String> {
    let mut cmd = process::command(bin);
    cmd.arg("--version");
    let dir = std::env::temp_dir();
    let out = process::run(cmd, &dir, b"", Duration::from_secs(20), &Default::default()).ok()?;
    if out.killed.is_some() || out.code != Some(0) {
        return None;
    }
    out.stdout
        .lines()
        .next()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
}

/// Parse "codex-cli 0.164.0" / "2.1.310 (Claude Code)" into (major, minor, patch).
pub fn parse_semver(s: &str) -> Option<(u64, u64, u64)> {
    let word = s
        .split_whitespace()
        .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()))?;
    let mut it = word.split('.').map(|p| {
        p.chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse::<u64>()
            .ok()
    });
    Some((it.next()??, it.next()??, it.next().flatten().unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_versions() {
        assert_eq!(parse_semver("codex-cli 0.164.0"), Some((0, 164, 0)));
        assert_eq!(parse_semver("2.1.310 (Claude Code)"), Some((2, 1, 310)));
        assert_eq!(parse_semver("nonsense"), None);
    }

    #[test]
    fn finds_vendored_codex_exe() {
        let root = tempfile::tempdir().unwrap();
        let exe = root.path().join("@openai/codex/node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin/codex.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"").unwrap();
        assert_eq!(codex_npm_exe(root.path()), Some(exe));
    }
}
