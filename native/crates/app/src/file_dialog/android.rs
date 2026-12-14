//! Android Storage Access Framework (SAF) file & folder picker bridge for `file_dialog`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use futures::channel::oneshot;
use gpui::App;

use super::{FileDialog, default_location};

/// Mode passed to Android `MainActivity.openSystemFilePicker`:
/// `0` = Open File (`ACTION_OPEN_DOCUMENT`),
/// `1` = Open Folder (`ACTION_OPEN_DOCUMENT_TREE`),
/// `2` = Save File (`ACTION_CREATE_DOCUMENT`).
pub type AndroidFilePickerHandler =
    Arc<dyn Fn(i64, i32, bool, &str) -> Result<(), String> + Send + Sync>;

static FILE_PICKER_HANDLER: OnceLock<AndroidFilePickerHandler> = OnceLock::new();
static NEXT_REQUEST_ID: AtomicI64 = AtomicI64::new(1);
static PENDING: OnceLock<Mutex<HashMap<i64, oneshot::Sender<Vec<PathBuf>>>>> = OnceLock::new();

fn pending() -> &'static Mutex<HashMap<i64, oneshot::Sender<Vec<PathBuf>>>> {
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Registers the Android JNI handler that launches SAF pickers on `MainActivity`.
pub fn set_android_file_picker_handler(handler: AndroidFilePickerHandler) {
    let _ = FILE_PICKER_HANDLER.set(handler);
}

/// Delivers resolved filesystem paths from Android's `ActivityResultLauncher` back to RSCode.
pub fn resolve_android_file_dialog(request_id: i64, paths: Vec<PathBuf>) {
    if let Ok(mut map) = pending().lock()
        && let Some(sender) = map.remove(&request_id)
    {
        let _ = sender.send(paths);
    }
}

fn start_picker(mode: i32, multiple: bool, suggested_name: &str, cx: &App) -> oneshot::Receiver<Vec<PathBuf>> {
    let (raw_tx, raw_rx) = oneshot::channel();
    let Some(handler) = FILE_PICKER_HANDLER.get() else {
        let _ = raw_tx.send(Vec::new());
        return raw_rx;
    };
    let request_id = NEXT_REQUEST_ID.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut map) = pending().lock() {
        map.insert(request_id, raw_tx);
    }
    if let Err(err) = handler(request_id, mode, multiple, suggested_name) {
        log::error!("Android system file picker launch failed: {err}");
        resolve_android_file_dialog(request_id, Vec::new());
    }
    let (out_tx, out_rx) = oneshot::channel();
    let open = crate::dialog::OpenDialog::new();
    cx.foreground_executor()
        .spawn(async move {
            let paths = raw_rx.await.unwrap_or_default();
            drop(open);
            let _ = out_tx.send(paths);
        })
        .detach();
    out_rx
}

pub(super) fn show_open_dialog(dialog: FileDialog, cx: &App) -> oneshot::Receiver<Vec<PathBuf>> {
    let mode = if dialog.folders && !dialog.files { 1 } else { 0 };
    start_picker(mode, dialog.multiple, "", cx)
}

pub(super) fn show_save_dialog(dialog: FileDialog, cx: &App) -> oneshot::Receiver<Option<PathBuf>> {
    let (_, suggested) = default_location(dialog.default_path.as_deref());
    let rx = start_picker(2, false, suggested.as_deref().unwrap_or("untitled.txt"), cx);
    let (tx, out) = oneshot::channel();
    cx.foreground_executor()
        .spawn(async move {
            let picked = rx.await.ok().and_then(|mut paths| paths.drain(..).next());
            let _ = tx.send(picked);
        })
        .detach();
    out
}
