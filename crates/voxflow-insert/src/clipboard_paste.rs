use crate::{InsertError, InsertMethod, InsertResult, TextInserter};
use arboard::Clipboard;
use async_trait::async_trait;
#[cfg(not(target_os = "macos"))]
use enigo::{Direction, Enigo, Key, Keyboard, Settings};
#[cfg(not(target_os = "macos"))]
use std::time::Duration;

/// Cross-platform clipboard + simulated-paste inserter. This is the primary
/// reliable insertion path on both macOS and Windows for MVP — direct
/// Accessibility (macOS) / UI Automation (Windows) insertion is a Phase 1
/// enhancement layered in front of this fallback, not a replacement for it.
#[cfg_attr(target_os = "macos", derive(Default))]
pub struct ClipboardPasteInserter {
    #[cfg(not(target_os = "macos"))]
    restore_delay: Duration,
}

#[cfg(not(target_os = "macos"))]
impl Default for ClipboardPasteInserter {
    fn default() -> Self {
        Self {
            #[cfg(not(target_os = "macos"))]
            restore_delay: Duration::from_millis(500),
        }
    }
}

#[async_trait]
impl TextInserter for ClipboardPasteInserter {
    async fn insert(
        &self,
        text: &str,
        restore_clipboard: bool,
    ) -> Result<InsertResult, InsertError> {
        self.insert_with_dispatch(text, restore_clipboard, Box::new(|| {}))
            .await
    }

    async fn insert_with_dispatch(
        &self,
        text: &str,
        restore_clipboard: bool,
        on_dispatched: Box<dyn FnOnce() + Send>,
    ) -> Result<InsertResult, InsertError> {
        if text.trim().is_empty() {
            return Err(InsertError::EmptyText);
        }

        #[cfg(target_os = "macos")]
        {
            voxflow_apple_speech::paste_native(text, restore_clipboard)
                .map_err(InsertError::PasteFailed)?;
            on_dispatched();
            return Ok(InsertResult {
                success: true,
                method: InsertMethod::ClipboardPaste,
                restored_clipboard: false,
            });
        }
        #[cfg(not(target_os = "macos"))]
        {
            let mut clipboard =
                Clipboard::new().map_err(|e| InsertError::PasteFailed(e.to_string()))?;
            let previous = if restore_clipboard {
                clipboard.get_text().ok()
            } else {
                None
            };

            clipboard
                .set_text(text.to_string())
                .map_err(|e| InsertError::PasteFailed(e.to_string()))?;

            simulate_paste().map_err(|e| InsertError::PasteFailed(e.to_string()))?;
            on_dispatched();

            let restored_clipboard = if let Some(prev) = previous {
                tokio::time::sleep(self.restore_delay).await;
                clipboard.set_text(prev).is_ok()
            } else {
                false
            };

            Ok(InsertResult {
                success: true,
                method: InsertMethod::ClipboardPaste,
                restored_clipboard,
            })
        }
    }

    async fn copy_only(&self, text: &str) -> Result<(), InsertError> {
        let mut clipboard =
            Clipboard::new().map_err(|e| InsertError::PasteFailed(e.to_string()))?;
        clipboard
            .set_text(text.to_string())
            .map_err(|e| InsertError::PasteFailed(e.to_string()))
    }
}

/// `kVK_ANSI_V`. On macOS, `Key::Unicode('v')` resolves the keycode through the
/// Text Services Manager (`TSMGetInputSourceProperty`), which asserts it is on
/// the main thread and raises SIGTRAP anywhere else. Insertion runs on the
/// dictation thread, so address the physical key directly instead — Cmd+V is
/// bound by key position on macOS regardless of layout.
#[cfg(not(target_os = "macos"))]
const PASTE_KEY: Key = Key::Unicode('v');

#[cfg(not(target_os = "macos"))]
fn simulate_paste() -> Result<(), String> {
    let mut enigo = Enigo::new(&Settings::default()).map_err(|e| e.to_string())?;

    #[cfg(target_os = "macos")]
    let modifier = Key::Meta;
    #[cfg(not(target_os = "macos"))]
    let modifier = Key::Control;

    enigo
        .key(modifier, Direction::Press)
        .map_err(|e| e.to_string())?;
    enigo
        .key(PASTE_KEY, Direction::Click)
        .map_err(|e| e.to_string())?;
    enigo
        .key(modifier, Direction::Release)
        .map_err(|e| e.to_string())?;
    Ok(())
}
