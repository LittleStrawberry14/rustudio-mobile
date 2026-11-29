//! Native file dialogs that don't block the UI thread (and an in-app file
//! picker modal on Android where `rfd` is unavailable).
//!
//! rfd's blocking `FileDialog` stalls the event loop for as long as the
//! dialog is open, so the window stops answering the compositor's pings and
//! the desktop offers to kill rustudio ("rustudio is not responding:
//! Terminate / Wait"). Here the dialog is rfd's `AsyncFileDialog`, created
//! on the UI thread (macOS needs that) and awaited on a worker thread; the
//! app keeps drawing and picks the answer up with [`Dialogs::poll`].

use std::path::{Path, PathBuf};
#[cfg(not(target_os = "android"))]
use std::sync::mpsc::channel;
use std::sync::mpsc::{Receiver, TryRecvError};

use rbx_dom_weak::types::Ref;

/// Platform-neutral file dialog builder matching the subset of
/// `rfd::AsyncFileDialog` used across the editor.
#[derive(Clone, Debug, Default)]
pub struct FileDialog {
    pub title: Option<String>,
    pub file_name: Option<String>,
    pub directory: Option<PathBuf>,
    pub filters: Vec<(String, Vec<String>)>,
}

impl FileDialog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn set_file_name(mut self, file_name: impl Into<String>) -> Self {
        self.file_name = Some(file_name.into());
        self
    }

    pub fn set_directory(mut self, path: impl AsRef<Path>) -> Self {
        self.directory = Some(path.as_ref().to_path_buf());
        self
    }

    pub fn add_filter(mut self, name: impl Into<String>, extensions: &[impl AsRef<str>]) -> Self {
        self.filters.push((
            name.into(),
            extensions.iter().map(|e| e.as_ref().to_string()).collect(),
        ));
        self
    }

    #[cfg(not(target_os = "android"))]
    pub(crate) fn into_rfd(self) -> rfd::AsyncFileDialog {
        let mut d = rfd::AsyncFileDialog::new();
        if let Some(title) = self.title {
            d = d.set_title(title);
        }
        if let Some(name) = self.file_name {
            d = d.set_file_name(name);
        }
        if let Some(dir) = self.directory {
            d = d.set_directory(dir);
        }
        for (name, exts) in &self.filters {
            let refs: Vec<&str> = exts.iter().map(String::as_str).collect();
            d = d.add_filter(name, &refs);
        }
        d
    }
}

/// What the chosen path is for.
#[derive(Clone, Debug, PartialEq)]
pub enum Purpose {
    OpenPlace,
    OpenFolder,
    SaveAs,
    InsertModel,
    /// The selection when the dialog opened.
    SaveSelection(Vec<Ref>),
    /// Plugins > Save as Local Plugin: the selection when the dialog opened.
    SaveLocalPlugin(Vec<Ref>),
    /// Save as Project Folder: the "Create in" folder.
    ProjectParent,
    /// Terrain Editor > Import: a heightmap (true) or colormap image.
    TerrainImage { height: bool },
    /// File Sync: the project to attach.
    FileSyncProject,
    /// Asset Manager > Import: one or more local files to import/upload.
    AssetManagerImport,
    /// Start Page > Open a Template > Edit: a place file to add as a template.
    TemplateAdd,
    /// … an image for one of the person's templates (by key).
    TemplateThumb(String),
    /// … another place file for one of the person's templates.
    TemplateReplace(String),
    /// A modular native plugin's file picker / save dialog (routed back to
    /// `NativePlugin::on_file_dialog(tag, path, ctx)`).
    NativePlugin { plugin_id: String, tag: String },
    /// Experience Settings > Basic Info > Upload Game Icon.
    GameSettingsIcon,
    /// Experience Settings > Basic Info > Add Screenshot.
    GameSettingsThumbnail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    PickFile,
    PickFolder,
    SaveFile,
}

#[cfg(target_os = "android")]
struct AndroidModal {
    purpose: Purpose,
    kind: Kind,
    multi: bool,
    title: String,
    dir: PathBuf,
    file_name: String,
    exts: Vec<String>,
    selected: Vec<PathBuf>,
}

#[derive(Default)]
pub struct Dialogs {
    pending: Option<(Purpose, Receiver<Option<PathBuf>>)>,
    pending_multi: Option<(Purpose, Receiver<Vec<PathBuf>>)>,
    #[cfg(target_os = "android")]
    modal: Option<AndroidModal>,
    #[cfg(target_os = "android")]
    completed: Option<(Purpose, Option<PathBuf>)>,
    #[cfg(target_os = "android")]
    completed_multi: Option<(Purpose, Vec<PathBuf>)>,
    /// Repainted when a dialog closes (the UI may be idle meanwhile).
    pub ctx: Option<egui::Context>,
}

impl Dialogs {
    pub fn new(ctx: egui::Context) -> Self {
        Self {
            pending: None,
            pending_multi: None,
            #[cfg(target_os = "android")]
            modal: None,
            #[cfg(target_os = "android")]
            completed: None,
            #[cfg(target_os = "android")]
            completed_multi: None,
            ctx: Some(ctx),
        }
    }

    /// A dialog is open.
    pub fn busy(&self) -> bool {
        #[cfg(target_os = "android")]
        if self.modal.is_some() {
            return true;
        }
        self.pending.is_some() || self.pending_multi.is_some()
    }

    /// Opens `dialog`; false (and nothing happens) while another is open.
    pub fn start(&mut self, purpose: Purpose, dialog: FileDialog, kind: Kind) -> bool {
        if self.busy() {
            return false;
        }
        #[cfg(target_os = "android")]
        {
            self.open_android_modal(purpose, dialog, kind, false);
            return true;
        }
        #[cfg(not(target_os = "android"))]
        {
            let (tx, rx) = channel();
            let ctx = self.ctx.clone();
            let dialog = dialog.into_rfd();
            type Fut = std::pin::Pin<Box<dyn std::future::Future<Output = Option<rfd::FileHandle>> + Send>>;
            let fut: Fut = match kind {
                Kind::PickFile => Box::pin(dialog.pick_file()),
                Kind::PickFolder => Box::pin(dialog.pick_folder()),
                Kind::SaveFile => Box::pin(dialog.save_file()),
            };
            let spawned = std::thread::Builder::new().name("file-dialog".into()).spawn(move || {
                let path = pollster::block_on(fut).map(|h| h.path().to_path_buf());
                let _ = tx.send(path);
                if let Some(c) = ctx {
                    c.request_repaint();
                }
            });
            if spawned.is_err() {
                return false;
            }
            self.pending = Some((purpose, rx));
            true
        }
    }

    /// Opens a multi-file picker dialog.
    pub fn start_multi(&mut self, purpose: Purpose, dialog: FileDialog) -> bool {
        if self.busy() {
            return false;
        }
        #[cfg(target_os = "android")]
        {
            self.open_android_modal(purpose, dialog, Kind::PickFile, true);
            return true;
        }
        #[cfg(not(target_os = "android"))]
        {
            let (tx, rx) = channel();
            let ctx = self.ctx.clone();
            let dialog = dialog.into_rfd();
            let spawned = std::thread::Builder::new().name("file-dialog-multi".into()).spawn(move || {
                let paths = pollster::block_on(dialog.pick_files())
                    .map(|hs| hs.into_iter().map(|h| h.path().to_path_buf()).collect())
                    .unwrap_or_default();
                let _ = tx.send(paths);
                if let Some(c) = ctx {
                    c.request_repaint();
                }
            });
            if spawned.is_err() {
                return false;
            }
            self.pending_multi = Some((purpose, rx));
            true
        }
    }

    #[cfg(target_os = "android")]
    fn open_android_modal(&mut self, purpose: Purpose, dialog: FileDialog, kind: Kind, multi: bool) {
        let default_dir = rustudio_core::paths::android_external_dir().join("Places");
        let _ = std::fs::create_dir_all(&default_dir);
        let dir = dialog
            .directory
            .filter(|d| d.is_dir())
            .unwrap_or(default_dir);
        let title = dialog.title.unwrap_or_else(|| match kind {
            Kind::PickFile => "Open File".into(),
            Kind::PickFolder => "Choose Folder".into(),
            Kind::SaveFile => "Save File".into(),
        });
        let exts = dialog
            .filters
            .into_iter()
            .flat_map(|(_, e)| e)
            .map(|e| e.to_ascii_lowercase())
            .collect();
        self.modal = Some(AndroidModal {
            purpose,
            kind,
            multi,
            title,
            dir,
            file_name: dialog.file_name.unwrap_or_default(),
            exts,
            selected: Vec::new(),
        });
    }

    /// Draws the in-app Android file picker modal when open (no-op on desktop).
    pub fn show_ui(&mut self, ctx: &egui::Context) {
        #[cfg(not(target_os = "android"))]
        {
            let _ = ctx;
        }
        #[cfg(target_os = "android")]
        {
            let Some(mut modal) = self.modal.take() else {
                return;
            };
            let mut finish: Option<Option<Vec<PathBuf>>> = None;

            if let Some(saf_pick) = crate::android_bridge::take_saf_result() {
                if let Some(p) = saf_pick {
                    finish = Some(Some(vec![p]));
                }
            }

            let screen = ctx.content_rect();
            let ime_h = crate::android_bridge::ime_height_dp(ctx.pixels_per_point());
            let max_w = (screen.width() - 24.0).max(260.0);
            let max_h = (screen.height() - ime_h - 36.0).max(220.0);
            let size = egui::vec2(
                max_w.clamp(280.0, 580.0),
                max_h.clamp(240.0, 440.0),
            );
            let def_pos = egui::pos2(
                (screen.center().x - size.x * 0.5).max(screen.min.x + 12.0),
                (screen.center().y - size.y * 0.5 - ime_h * 0.35).max(screen.min.y + 18.0),
            );
            let mut win_open = true;
            egui::Window::new(&modal.title)
                .id(egui::Id::new("android_file_picker_modal"))
                .order(egui::Order::Foreground)
                .open(&mut win_open)
                .collapsible(false)
                .resizable(true)
                .default_size(size)
                .default_pos(def_pos)
                .min_size(egui::vec2(260.0f32.min(max_w), 210.0f32.min(max_h)))
                .max_size(egui::vec2(max_w, max_h))
                .constrain_to(screen)
                .show(ctx, |ui| {
                    let nav_btn = |ui: &mut egui::Ui, label: &str| {
                        ui.add(
                            egui::Button::new(egui::RichText::new(label).size(13.0))
                                .min_size(egui::vec2(0.0, 32.0))
                                .corner_radius(6.0),
                        )
                        .clicked()
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                        let places_dir = rustudio_core::paths::android_external_dir().join("Places");
                        let internal = rustudio_core::paths::android_internal_dir();
                        if nav_btn(ui, "Places") {
                            let _ = std::fs::create_dir_all(&places_dir);
                            modal.dir = places_dir;
                        }
                        if nav_btn(ui, "App Files") {
                            modal.dir = internal;
                        }
                        if modal.kind == Kind::PickFile && nav_btn(ui, "Device Files…") {
                            crate::android_bridge::open_saf_picker();
                        }
                        if let Some(parent) = modal.dir.parent().map(Path::to_path_buf) {
                            if nav_btn(ui, "Up") {
                                modal.dir = parent;
                            }
                        }
                    });
                    ui.add_space(2.0);
                    ui.label(egui::RichText::new(modal.dir.display().to_string()).size(11.5).weak());
                    ui.separator();

                    let mut entries: Vec<(bool, String, PathBuf)> = std::fs::read_dir(&modal.dir)
                        .ok()
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter_map(|e| {
                            let path = e.path();
                            let is_dir = path.is_dir();
                            let name = e.file_name().to_string_lossy().to_string();
                            if !is_dir && modal.kind == Kind::PickFolder {
                                return None;
                            }
                            if !is_dir && !modal.exts.is_empty() {
                                let ext = path
                                    .extension()
                                    .and_then(|s| s.to_str())
                                    .map(|s| s.to_ascii_lowercase())
                                    .unwrap_or_default();
                                if !modal.exts.iter().any(|allowed| allowed == "*" || allowed == &ext) {
                                    return None;
                                }
                            }
                            Some((is_dir, name, path))
                        })
                        .collect();
                    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));

                    let list_h = (ui.available_height() - if modal.kind == Kind::SaveFile { 96.0 } else { 54.0 }).max(80.0);
                    egui::ScrollArea::vertical().max_height(list_h).show(ui, |ui| {
                        if entries.is_empty() {
                            ui.label(egui::RichText::new("(empty folder)").size(13.0).weak());
                        }
                        for (is_dir, name, path) in entries {
                            let label = if is_dir { format!("[DIR] {name}") } else { name.clone() };
                            let is_sel = modal.selected.contains(&path);
                            if ui
                                .add_sized(
                                    [ui.available_width(), 32.0],
                                    egui::Button::selectable(is_sel, egui::RichText::new(label).size(13.5)),
                                )
                                .clicked()
                            {
                                if is_dir {
                                    modal.dir = path;
                                    modal.selected.clear();
                                } else if modal.kind == Kind::SaveFile {
                                    modal.file_name = name;
                                } else if modal.multi {
                                    if let Some(i) = modal.selected.iter().position(|p| p == &path) {
                                        modal.selected.remove(i);
                                    } else {
                                        modal.selected.push(path);
                                    }
                                } else {
                                    finish = Some(Some(vec![path]));
                                }
                            }
                        }
                    });

                    ui.separator();
                    if modal.kind == Kind::SaveFile {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Name:").size(13.5));
                            ui.add_sized(
                                [ui.available_width().max(120.0), 30.0],
                                egui::TextEdit::singleline(&mut modal.file_name).font(egui::FontId::proportional(13.5)),
                            );
                        });
                        ui.add_space(4.0);
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                        match modal.kind {
                            Kind::SaveFile => {
                                let save_btn = egui::Button::new(egui::RichText::new("Save").size(13.5).strong())
                                    .min_size(egui::vec2(76.0, 34.0))
                                    .corner_radius(6.0);
                                if ui.add(save_btn).clicked() && !modal.file_name.trim().is_empty() {
                                    finish = Some(Some(vec![modal.dir.join(modal.file_name.trim())]));
                                }
                            }
                            Kind::PickFolder => {
                                let pick_btn = egui::Button::new(egui::RichText::new("Use This Folder").size(13.5).strong())
                                    .min_size(egui::vec2(120.0, 34.0))
                                    .corner_radius(6.0);
                                if ui.add(pick_btn).clicked() {
                                    finish = Some(Some(vec![modal.dir.clone()]));
                                }
                            }
                            Kind::PickFile if modal.multi => {
                                let imp_btn = egui::Button::new(egui::RichText::new("Import Selected").size(13.5).strong())
                                    .min_size(egui::vec2(120.0, 34.0))
                                    .corner_radius(6.0);
                                if ui.add_enabled(!modal.selected.is_empty(), imp_btn).clicked() {
                                    finish = Some(Some(std::mem::take(&mut modal.selected)));
                                }
                            }
                            Kind::PickFile => {}
                        }
                        let cancel_btn = egui::Button::new(egui::RichText::new("Cancel").size(13.5))
                            .min_size(egui::vec2(76.0, 34.0))
                            .corner_radius(6.0);
                        if ui.add(cancel_btn).clicked() {
                            finish = Some(None);
                        }
                    });
                });
            if !win_open && finish.is_none() {
                finish = Some(None);
            }

            if let Some(result) = finish {
                if modal.multi {
                    self.completed_multi = Some((modal.purpose, result.unwrap_or_default()));
                } else {
                    self.completed = Some((modal.purpose, result.and_then(|mut v| v.pop())));
                }
            } else {
                self.modal = Some(modal);
            }
        }
    }

    /// The finished dialog's purpose and path (None: cancelled).
    pub fn poll(&mut self) -> Option<(Purpose, Option<PathBuf>)> {
        #[cfg(target_os = "android")]
        if let Some(done) = self.completed.take() {
            return Some(done);
        }
        let (_, rx) = self.pending.as_ref()?;
        let path = match rx.try_recv() {
            Ok(p) => p,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => None,
        };
        self.pending.take().map(|(purpose, _)| (purpose, path))
    }

    /// The finished multi-file dialog's purpose and chosen paths (empty: cancelled).
    pub fn poll_multi(&mut self) -> Option<(Purpose, Vec<PathBuf>)> {
        #[cfg(target_os = "android")]
        if let Some(done) = self.completed_multi.take() {
            return Some(done);
        }
        let (_, rx) = self.pending_multi.as_ref()?;
        let paths = match rx.try_recv() {
            Ok(p) => p,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Vec::new(),
        };
        self.pending_multi.take().map(|(purpose, _)| (purpose, paths))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_hands_back_purpose_and_path_once() {
        let mut d = Dialogs::default();
        let (tx, rx) = channel();
        d.pending = Some((Purpose::SaveAs, rx));
        assert!(d.busy() && d.poll().is_none(), "still open");
        tx.send(Some(PathBuf::from("/tmp/x.rbxl"))).unwrap();
        assert_eq!(d.poll(), Some((Purpose::SaveAs, Some(PathBuf::from("/tmp/x.rbxl")))));
        assert!(!d.busy() && d.poll().is_none());
        // A worker that died counts as cancelled.
        let (tx, rx) = channel::<Option<PathBuf>>();
        d.pending = Some((Purpose::OpenPlace, rx));
        drop(tx);
        assert_eq!(d.poll(), Some((Purpose::OpenPlace, None)));
    }
}
