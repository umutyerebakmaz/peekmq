//! Asking where to save a file and writing it.

use std::path::PathBuf;

use gpui_kit::component::{WindowExt as _, notification::Notification};
use gpui_kit::*;
use rust_i18n::t;

/// Where a file dialog starts: the home folder when there is one.
pub(super) fn start_folder() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Asks for a place, starting from `name`, and writes `contents` there.
/// Says where it went, or why it could not be written.
pub(super) fn save_file(name: &str, contents: Vec<u8>, window: &mut Window, cx: &mut App) {
    let target = cx.prompt_for_new_path(&start_folder(), Some(name));
    window
        .spawn(cx, async move |cx| {
            let note = match target.await {
                Ok(Ok(Some(path))) => {
                    let shown = path.display().to_string();
                    let written = cx
                        .background_executor()
                        .spawn(async move { std::fs::write(&path, contents) })
                        .await;
                    match written {
                        Ok(()) => Notification::success(t!("save.done", path = shown)),
                        Err(err) => Notification::error(t!("save.failed", reason = err)),
                    }
                }
                Ok(Ok(None)) | Err(_) => return, // cancelled
                Ok(Err(err)) => Notification::error(t!("definitions.dialog_failed", reason = err)),
            };
            let _ = cx.update(|window, cx| window.push_notification(note, cx));
        })
        .detach();
}
