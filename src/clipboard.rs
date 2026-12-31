//! Clipboard: the local one first, the terminal's second.
//!
//! Copying through `arboard` needs a clipboard daemon — X11, Wayland, the
//! macOS pasteboard, the Windows clipboard. Headless boxes and SSH sessions
//! have none, and there `Clipboard::new()` simply fails. The user's copy
//! then dies with "clipboard unavailable" even though the terminal in front
//! of them *can* hold text.
//!
//! OSC 52 is the escape sequence for that: the terminal itself takes the
//! text and puts it in its own clipboard. It crosses SSH (the sequence
//! travels the wire like any other output) and works in iTerm2, kitty,
//! WezTerm, Windows Terminal, and most other modern terminals.
//!
//! The policy is deliberately narrow:
//!
//! - `auto` (the default) — try the local clipboard, fall back to OSC 52
//!   only when the local one is *unavailable*. A local clipboard that exists
//!   but errors is still an error: the terminal path would silently work
//!   where the user expected their own clipboard, which is a worse
//!   surprise than a failed copy.
//! - `on` — always use OSC 52, never touch the local clipboard.
//! - `off` — never use OSC 52; a copy without a local clipboard fails with
//!   the plain "clipboard unavailable" message.
//!
//! Some terminals disable OSC 52 (tmux with `set -g allow-passthrough off`
//! is the usual culprit). The mode lets those users turn it off, and the
//! status bar always says which path was taken.

use serde::{Deserialize, Serialize};

/// How the copy path reaches the clipboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Osc52Mode {
    /// Try the local clipboard; use OSC 52 only when there is none.
    #[default]
    Auto,
    /// Always use OSC 52; never touch the local clipboard.
    On,
    /// Never use OSC 52.
    Off,
}

/// The clipboard the copy action reached, and how it got there.
///
/// The status bar reports this: a user who copies over SSH needs to know
/// the text went to the *terminal's* clipboard, not their desktop's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardPath {
    /// The local clipboard took it.
    Local,
    /// The terminal took it, via OSC 52.
    Osc52,
}

/// What a copy attempt did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyOutcome {
    /// The text reached a clipboard.
    Copied(ClipboardPath),
    /// There was no local clipboard and OSC 52 is off (or not permitted).
    Unavailable,
    /// The clipboard was reachable but refused the text.
    Failed(String),
}

/// Copy `text` to the clipboard, falling back to OSC 52 when the local
/// clipboard does not exist.
///
/// `local` is the already-opened local clipboard (`None` when opening it
/// failed — the headless / SSH case this module exists for).
pub fn copy_with_fallback(
    local: Option<&mut arboard::Clipboard>,
    text: &str,
    mode: Osc52Mode,
) -> CopyOutcome {
    match mode {
        Osc52Mode::Off => match local {
            Some(cb) => copy_local(cb, text),
            None => CopyOutcome::Unavailable,
        },
        Osc52Mode::On => copy_osc52(text),
        Osc52Mode::Auto => match local {
            Some(cb) => copy_local(cb, text),
            // No local clipboard at all: the terminal may still take it.
            None => copy_osc52(text),
        },
    }
}

/// The local path: hand the text to `arboard`.
fn copy_local(cb: &mut arboard::Clipboard, text: &str) -> CopyOutcome {
    match cb.set_text(text.to_string()) {
        Ok(()) => CopyOutcome::Copied(ClipboardPath::Local),
        Err(e) => CopyOutcome::Failed(e.to_string()),
    }
}

/// The terminal path: emit the OSC 52 sequence on stdout.
///
/// The sequence is `ESC ] 52 ; c ; <base64> BEL`. The `c` selector is the
/// clipboard to set (`c` = the system clipboard). The payload is base64 so
/// the text survives the terminal's parser no matter what bytes it holds.
fn copy_osc52(text: &str) -> CopyOutcome {
    let encoded = base64_encode(text.as_bytes());
    // Write the whole sequence in one call: a partial sequence would leave
    // the terminal's parser waiting for more, and the escape bytes would
    // land in the transcript as garbage. Through the emission ledger —
    // the clipboard is a pen on the same terminal and must be accounted
    // like every other byte (see `emission::tty_write`).
    let sequence = format!("\x1b]52;c;{encoded}\x07");
    match crate::emission::tty_write(sequence.as_bytes()) {
        Ok(()) => CopyOutcome::Copied(ClipboardPath::Osc52),
        Err(e) => CopyOutcome::Failed(e.to_string()),
    }
}

/// Standard base64 (RFC 4648), with padding.
///
/// Hand-rolled rather than pulled in as a dependency: the encoder is twenty
/// lines, and `arboard` is already the only clipboard dependency this crate
/// carries.
fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        // The chunk is padded to three bytes so the bit arithmetic is the
        // same for every length.
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(ALPHABET[((triple >> 18) & 0x3F) as usize] as char);
        out.push(ALPHABET[((triple >> 12) & 0x3F) as usize] as char);
        // A missing second byte contributes no bits: the character is "=".
        out.push(if chunk.len() > 1 {
            ALPHABET[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// protects: the base64 encoder matches the standard alphabet and
    /// padding — a terminal that cannot decode the payload silently drops
    /// the copy, and the user sees nothing. fails_when: the encoder emits
    /// the URL-safe alphabet (`-_`), skips the padding, or mis-pads the
    /// tail. no_claim: that the terminal accepts the sequence.
    #[test]
    fn the_base64_encoder_matches_the_standard_alphabet() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        // The bytes that decide the alphabet's edges.
        assert_eq!(base64_encode(&[0x00]), "AA==");
        assert_eq!(base64_encode(&[0xff]), "/w==");
        assert_eq!(base64_encode(&[0xfb, 0xef, 0xbe]), "++++");
    }

    /// protects: the encoder handles the multi-byte text the product is
    /// China-first about — a CJK reply encodes to its UTF-8 bytes, not to
    /// its character count. fails_when: the encoder works on `chars()` and
    /// a CJK payload reaches the terminal as fewer bytes than it should.
    /// no_claim: the round-trip through a real terminal.
    #[test]
    fn the_encoder_takes_utf8_bytes() {
        // "你好" is six UTF-8 bytes.
        assert_eq!(base64_encode("你好".as_bytes()), "5L2g5aW9");
        assert_eq!(base64_encode("你好".as_bytes()).len(), 8);
    }

    /// protects: `off` never reaches the terminal path — a user who turned
    /// OSC 52 off because their terminal mangles it must not get it
    /// anyway. fails_when: the `Off` arm falls through to OSC 52 when
    /// there is no local clipboard. no_claim: what the local clipboard does
    /// (it needs a display).
    #[test]
    fn the_off_mode_never_reaches_the_terminal() {
        // No local clipboard: nothing to copy to, and OSC 52 is off.
        assert_eq!(
            copy_with_fallback(None, "hello", Osc52Mode::Off),
            CopyOutcome::Unavailable
        );
    }

    /// protects: the mode's serde names are the three the config documents
    /// (`auto` / `on` / `off`) — a typo in the config file names the knob
    /// instead of silently defaulting. fails_when: a mode name stops
    /// parsing, or an unknown name is accepted. no_claim: the config
    /// surface itself (the product owns that).
    #[test]
    fn the_mode_parses_the_documented_names() {
        for (text, expected) in [
            ("auto", Osc52Mode::Auto),
            ("on", Osc52Mode::On),
            ("off", Osc52Mode::Off),
        ] {
            let parsed: Osc52Mode = serde_json::from_str(&format!("\"{text}\"")).unwrap();
            assert_eq!(parsed, expected, "`{text}` must parse as {expected:?}");
        }

        assert!(
            serde_json::from_str::<Osc52Mode>("\"maybe\"").is_err(),
            "an unknown mode never parses"
        );
    }

    /// protects: `auto` is the default — a product that says nothing about
    /// OSC 52 gets the fallback, not a silent failure. fails_when: the
    /// default flips to `off` and every headless copy dies. no_claim: the
    /// product's choice of default.
    #[test]
    fn the_default_mode_is_auto() {
        assert_eq!(Osc52Mode::default(), Osc52Mode::Auto);
    }
}
