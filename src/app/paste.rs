//! Clipboard-paste faces of [`App`]: the pending-image chips, the capture
//! write, and the paste pipeline's vision gate. Split from `app/mod.rs` by
//! responsibility; send sites and render sites keep their old paths through
//! the re-exports in [`super`].
//!
//! Every paste outcome is traced here — one `tui: paste image` line per
//! attempt — so a refused paste (silent on screen except for a notice) is
//! still readable in `session.log`.

use super::App;

/// One pasted screenshot waiting in the composer: its capture file under the
/// session's `captures/` dir plus the header-read dimensions for the chip.
/// Sent with the next submit as a user-message image attachment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingImage {
    /// The capture file the attachment reads at send time.
    pub path: std::path::PathBuf,
    /// Header dimensions (no pixel decode) — chip label only.
    pub width: u32,
    /// Header dimensions (no pixel decode) — chip label only.
    pub height: u32,
}

/// What a Ctrl+V did — the caller's only follow-up is [`Self::NoImage`]
/// (fall back to a text paste); the other outcomes are already answered
/// with a chip or an error line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteOutcome {
    /// A screenshot landed on the chip row.
    Attached,
    /// The clipboard holds no image — try text paste.
    NoImage,
    /// Nothing was pasted; the reason is on screen (notice / error line).
    Rejected,
}

/// Write pasted bytes into the session's `captures/` dir as a typed capture
/// file. The magic bytes decide PNG vs JPEG; anything else is refused before
/// any write.
pub(crate) fn save_capture(
    bytes: &[u8],
    session_dir: &std::path::Path,
) -> Result<PendingImage, String> {
    let mime = phi_agent::image_ops::sniff_mime(bytes)
        .ok_or_else(|| "clipboard content is not a PNG/JPEG image".to_string())?;
    let (width, height) = phi_agent::image_ops::header_dimensions(bytes)
        .ok_or_else(|| "unreadable image header".to_string())?;
    let ext = if mime == "image/png" { "png" } else { "jpg" };
    let dir = session_dir.join("captures");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let path = dir.join(format!("paste-{stamp}-{width}x{height}.{ext}"));
    std::fs::write(&path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(PendingImage {
        path,
        width,
        height,
    })
}

impl App {
    /// Chip labels for the renderer: one per pending image.
    pub fn pending_image_labels(&self) -> Vec<String> {
        self.pending_images
            .iter()
            .map(|img| format!("📷 {}x{}", img.width, img.height))
            .collect()
    }

    /// Consume every pending image (submit site) — the chips clear with the
    /// send.
    pub fn take_pending_images(&mut self) -> Vec<PendingImage> {
        std::mem::take(&mut self.pending_images)
    }

    /// Drop the last pending image (Backspace on an empty composer).
    pub fn pop_pending_image(&mut self) -> Option<PendingImage> {
        self.pending_images.pop()
    }

    /// Store pasted clipboard bytes as a session capture and queue the chip.
    /// Captures land under `session_dir/captures/` (created on first paste);
    /// the type comes from the magic bytes, never the name.
    pub fn paste_image_bytes(
        &mut self,
        bytes: &[u8],
        session_dir: &std::path::Path,
    ) -> Result<PendingImage, String> {
        let pending = save_capture(bytes, session_dir)?;
        self.pending_images.push(pending.clone());
        Ok(pending)
    }

    /// The whole Ctrl+V face: the vision gate, the grab outcome, the chip or
    /// the error line. [`PasteOutcome::NoImage`] is the caller's cue to fall
    /// back to a plain text paste — everything else has been answered here.
    /// Every outcome lands one `tui: paste image` line in the session log
    /// (the on-screen notice alone left refused pastes untraceable).
    pub fn apply_pasted_image(
        &mut self,
        grabbed: Result<Option<Vec<u8>>, String>,
        session_dir: &std::path::Path,
    ) -> PasteOutcome {
        // Gate first: a model that cannot see pictures gets words and a
        // /model pointer — and no capture is written.
        if self.vision_sees_images() == Some(false) {
            tracing::info!(
                outcome = "rejected",
                reason = "model_without_vision",
                "tui: paste image"
            );
            self.set_notice("this model cannot see images - switch to a vision model with /model");
            return PasteOutcome::Rejected;
        }
        match grabbed {
            Ok(Some(bytes)) => match self.paste_image_bytes(&bytes, session_dir) {
                Ok(img) => {
                    tracing::info!(
                        outcome = "attached",
                        width = img.width,
                        height = img.height,
                        path = %img.path.display(),
                        "tui: paste image"
                    );
                    self.set_notice(format!("📷 {}x{} attached", img.width, img.height));
                    PasteOutcome::Attached
                }
                Err(e) => {
                    tracing::warn!(
                        outcome = "rejected",
                        reason = "capture_failed",
                        error = %e,
                        "tui: paste image"
                    );
                    self.push_error_line(&format!("paste failed: {e}"));
                    PasteOutcome::Rejected
                }
            },
            Ok(None) => {
                tracing::info!(outcome = "no_image", "tui: paste image");
                PasteOutcome::NoImage
            }
            Err(e) => {
                // The helper's failure is shown, never swallowed into
                // "no image".
                tracing::warn!(
                    outcome = "rejected",
                    reason = "grab_failed",
                    error = %e,
                    "tui: paste image"
                );
                self.push_error_line(&format!("clipboard image: {e}"));
                PasteOutcome::Rejected
            }
        }
    }
}
