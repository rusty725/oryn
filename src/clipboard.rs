//! Copy text to the clipboard from inside the terminal UI.
//!
//! A clipboard tool is used when one is installed for the running desktop
//! (`wl-copy` on Wayland, `xclip` or `xsel` on X11, `pbcopy` on macOS);
//! otherwise the text goes to the terminal as an OSC 52 escape, which most
//! current terminals (kitty, foot, WezTerm, Alacritty, Konsole, iTerm2,
//! Windows Terminal, xterm with allowWindowOps) put on the clipboard, also
//! over SSH.

use std::io::Write;
use std::process::{Command, Stdio};

/// How the text was copied, for the footer message.
pub enum Via {
    Tool(&'static str),
    Terminal,
}

/// Copy `text`; Err only when nothing could be tried.
pub fn copy(text: &str) -> std::io::Result<Via> {
    for (tool, args) in tools() {
        if pipe_to(tool, args, text) {
            return Ok(Via::Tool(tool));
        }
    }
    let mut out = std::io::stdout().lock();
    out.write_all(osc52(text).as_bytes())?;
    out.flush()?;
    Ok(Via::Terminal)
}

/// Clipboard tools worth trying here, best first.
fn tools() -> Vec<(&'static str, &'static [&'static str])> {
    let set = |v: &str| std::env::var_os(v).is_some_and(|s| !s.is_empty());
    let mut t: Vec<(&'static str, &'static [&'static str])> = Vec::new();
    if cfg!(target_os = "macos") {
        t.push(("pbcopy", &[]));
    }
    if set("WAYLAND_DISPLAY") {
        t.push(("wl-copy", &[]));
    }
    if set("DISPLAY") {
        t.push(("xclip", &["-selection", "clipboard"]));
        t.push(("xsel", &["--clipboard", "--input"]));
    }
    t
}

/// Run `tool args`, feed it `text` and report whether it took it. The tools
/// keep serving the clipboard from a background child of their own, so the
/// one started here exits right away; its output is discarded so nothing
/// lands on the UI.
fn pipe_to(tool: &str, args: &[&str], text: &str) -> bool {
    let Ok(mut child) =
        Command::new(tool).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
    else {
        return false;
    };
    let wrote = child.stdin.take().is_some_and(|mut i| i.write_all(text.as_bytes()).is_ok());
    child.wait().is_ok_and(|s| s.success()) && wrote
}

/// The OSC 52 "set clipboard" escape for `text`.
fn osc52(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", base64(text.as_bytes()))
}

/// Standard base64 with padding.
fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        s.push(A[(n >> 18) as usize & 63] as char);
        s.push(A[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { A[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { A[n as usize & 63] as char } else { '=' });
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648() {
        for (i, o) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("foobar", "Zm9vYmFy")]
        {
            assert_eq!(base64(i.as_bytes()), o);
        }
        assert_eq!(base64("CPU: 5.50 GHz ·".as_bytes()), "Q1BVOiA1LjUwIEdIeiDCtw==");
    }

    #[test]
    fn osc52_escape() {
        assert_eq!(osc52("hi"), "\x1b]52;c;aGk=\x07");
    }
}
