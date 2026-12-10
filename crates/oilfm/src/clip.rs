//! Where `gy` puts text. GPUI's Wayland clipboard serves the selection from inside oilfm, so it
//! empties the moment oilfm exits: copy a path, quit, paste, and nothing comes. On Wayland the
//! text goes to `wl-copy` instead, which forks a server that outlives oilfm.

use std::io::Write as _;
use std::process::{Command, Stdio};

/// How the text was copied.
#[derive(Debug, PartialEq, Eq)]
pub enum Copied {
    /// By `wl-copy`: it stays on the clipboard after oilfm exits.
    Kept,
    /// Only by the window's own clipboard, which lasts while oilfm runs; the reason why.
    WhileOpen(String),
}

/// Copies `text` with `wl-copy` when on Wayland, returning [`Copied::WhileOpen`] when the caller
/// should fall back to the window's clipboard. Unit tests never reach a real clipboard.
pub fn copy(text: &str) -> Copied {
    if cfg!(test) {
        return Copied::WhileOpen("tests stay off the real clipboard".into());
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_none_or(|d| d.is_empty()) {
        return Copied::WhileOpen("not on Wayland".into());
    }
    match wl_copy("wl-copy", text) {
        Ok(()) => Copied::Kept,
        Err(e) => Copied::WhileOpen(e),
    }
}

/// Runs `program` (`wl-copy`) with `text` on stdin. It forks its server and the parent exits once
/// the selection is set, so waiting is short.
fn wl_copy(program: &str, text: &str) -> Result<(), String> {
    let mut child = Command::new(program)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{program}: {e}"))?;
    child.stdin.take().expect("piped stdin").write_all(text.as_bytes()).map_err(|e| format!("{program}: {e}"))?;
    let status = child.wait().map_err(|e| format!("{program}: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("{program} failed ({status})")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_wl_copy_is_reported() {
        let err = wl_copy("oilfm-no-such-wl-copy", "x").unwrap_err();
        assert!(err.starts_with("oilfm-no-such-wl-copy: "), "{err}");
    }

    #[test]
    fn the_text_reaches_the_program_and_a_failure_is_reported() {
        assert_eq!(wl_copy("true", "/a/b"), Ok(()));
        assert!(wl_copy("false", "/a/b").unwrap_err().starts_with("false failed"));
    }

    #[test]
    fn tests_never_touch_the_real_clipboard() {
        assert!(matches!(copy("/a"), Copied::WhileOpen(_)));
    }
}
