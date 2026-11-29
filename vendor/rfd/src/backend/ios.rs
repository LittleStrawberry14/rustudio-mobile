//! iOS backend (rustudio patch).
//!
//! rfd has no iOS backend upstream. The async file dialogs are real:
//! they present a `UIDocumentPickerViewController` through the small
//! Objective-C glue in `ios_picker.m` (compiled by `build.rs`). File
//! picks come back as copies inside the app container, folder picks and
//! save destinations as security-scoped paths whose access the glue
//! holds for the session, so every returned path behaves like a normal
//! one for the caller.
//!
//! The blocking `FileDialog` API and message dialogs stay "cancelled"
//! stubs: rustudio drives all of its dialogs through `AsyncFileDialog`
//! (see `src/file_dialog.rs` in the app), and a blocking dialog on iOS
//! could not be dismissed from the thread that would be blocked.

use crate::backend::{
    AsyncFilePickerDialogImpl, AsyncFileSaveDialogImpl, AsyncFolderPickerDialogImpl,
    AsyncMessageDialogImpl, DialogFutureType, FilePickerDialogImpl, FileSaveDialogImpl,
    FolderPickerDialogImpl, MessageDialogImpl,
};
use crate::file_dialog::FileDialog;
use crate::message_dialog::{MessageDialog, MessageDialogResult};
use crate::oneshot;
use crate::FileHandle;
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::PathBuf;

type PickResult = Option<Vec<PathBuf>>;

extern "C" {
    fn rfd_ios_pick(
        extensions_csv: *const c_char,
        multiple: i32,
        folders: i32,
        ctx: *mut c_void,
        cb: extern "C" fn(*mut c_void, *const c_char),
    );
    fn rfd_ios_save(
        file_name: *const c_char,
        ctx: *mut c_void,
        cb: extern "C" fn(*mut c_void, *const c_char),
    );
}

/// The picker's answer, ferried from the main queue (where the delegate
/// fires) to the awaiting dialog future. A null `paths` means cancelled;
/// otherwise it is the picked paths joined by newlines.
extern "C" fn pick_callback(ctx: *mut c_void, paths: *const c_char) {
    let sender = unsafe { Box::from_raw(ctx as *mut oneshot::Sender<PickResult>) };
    let result = if paths.is_null() {
        None
    } else {
        let text = unsafe { CStr::from_ptr(paths) }.to_string_lossy();
        Some(
            text.lines()
                .filter(|l| !l.is_empty())
                .map(PathBuf::from)
                .collect(),
        )
    };
    let _ = sender.send(result);
}

fn extensions_csv(dialog: &FileDialog) -> CString {
    let mut exts: Vec<&str> = Vec::new();
    for filter in &dialog.filters {
        for ext in &filter.extensions {
            exts.push(ext.as_str());
        }
    }
    CString::new(exts.join(",")).unwrap_or_else(|_| CString::new("").unwrap())
}

fn pick_async(dialog: &FileDialog, multiple: bool, folders: bool) -> DialogFutureType<PickResult> {
    let csv = extensions_csv(dialog);
    let (tx, rx) = oneshot::channel::<PickResult>();
    let ctx = Box::into_raw(Box::new(tx)) as *mut c_void;
    unsafe {
        rfd_ios_pick(
            csv.as_ptr(),
            multiple as i32,
            folders as i32,
            ctx,
            pick_callback,
        );
    }
    Box::pin(async move { rx.await.ok().flatten() })
}

fn save_async(dialog: &FileDialog) -> DialogFutureType<PickResult> {
    let name = CString::new(dialog.file_name.clone().unwrap_or_else(|| "untitled".into()))
        .unwrap_or_else(|_| CString::new("untitled").unwrap());
    let (tx, rx) = oneshot::channel::<PickResult>();
    let ctx = Box::into_raw(Box::new(tx)) as *mut c_void;
    unsafe {
        rfd_ios_save(name.as_ptr(), ctx, pick_callback);
    }
    Box::pin(async move { rx.await.ok().flatten() })
}

impl AsyncFilePickerDialogImpl for FileDialog {
    fn pick_file_async(self) -> DialogFutureType<Option<FileHandle>> {
        let fut = pick_async(&self, false, false);
        Box::pin(async move { fut.await.and_then(|v| v.into_iter().next()).map(FileHandle::wrap) })
    }

    fn pick_files_async(self) -> DialogFutureType<Option<Vec<FileHandle>>> {
        let fut = pick_async(&self, true, false);
        Box::pin(async move {
            fut.await
                .map(|v| v.into_iter().map(FileHandle::wrap).collect())
        })
    }
}

impl AsyncFolderPickerDialogImpl for FileDialog {
    fn pick_folder_async(self) -> DialogFutureType<Option<FileHandle>> {
        let fut = pick_async(&self, false, true);
        Box::pin(async move { fut.await.and_then(|v| v.into_iter().next()).map(FileHandle::wrap) })
    }

    fn pick_folders_async(self) -> DialogFutureType<Option<Vec<FileHandle>>> {
        let fut = pick_async(&self, true, true);
        Box::pin(async move {
            fut.await
                .map(|v| v.into_iter().map(FileHandle::wrap).collect())
        })
    }
}

impl AsyncFileSaveDialogImpl for FileDialog {
    fn save_file_async(self) -> DialogFutureType<Option<FileHandle>> {
        let fut = save_async(&self);
        Box::pin(async move { fut.await.and_then(|v| v.into_iter().next()).map(FileHandle::wrap) })
    }
}

impl FilePickerDialogImpl for FileDialog {
    fn pick_file(self) -> Option<PathBuf> {
        None
    }

    fn pick_files(self) -> Option<Vec<PathBuf>> {
        None
    }
}

impl FolderPickerDialogImpl for FileDialog {
    fn pick_folder(self) -> Option<PathBuf> {
        None
    }

    fn pick_folders(self) -> Option<Vec<PathBuf>> {
        None
    }
}

impl FileSaveDialogImpl for FileDialog {
    fn save_file(self) -> Option<PathBuf> {
        None
    }
}

impl MessageDialogImpl for MessageDialog {
    fn show(self) -> MessageDialogResult {
        MessageDialogResult::Cancel
    }
}

impl AsyncMessageDialogImpl for MessageDialog {
    fn show_async(self) -> DialogFutureType<MessageDialogResult> {
        Box::pin(async { MessageDialogResult::Cancel })
    }
}
