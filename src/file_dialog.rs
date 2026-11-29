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
    show_hidden: bool,
    new_folder: Option<String>,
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
            show_hidden: false,
            new_folder: None,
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
            use egui::{Color32, CornerRadius, FontId, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2};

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
            let max_w = (screen.width() - 28.0).max(280.0);
            let max_h = (screen.height() - ime_h - 32.0).max(220.0);
            let size = egui::vec2(
                max_w.clamp(300.0, 560.0),
                max_h.clamp(240.0, 440.0),
            );
            let pos = egui::pos2(
                (screen.center().x - size.x * 0.5).max(screen.min.x + 14.0),
                screen.min.y + ((screen.height() - ime_h - size.y) * 0.5).max(16.0),
            );

            // Dim scrim behind the modal; tapping outside dismisses.
            egui::Area::new(egui::Id::new("android_file_picker_scrim"))
                .order(egui::Order::Foreground)
                .fixed_pos(screen.min)
                .interactable(true)
                .show(ctx, |ui| {
                    let (r, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                    ui.painter().rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(8, 10, 14, 155));
                    if resp.clicked() {
                        finish = Some(None);
                    }
                });

            let bg_card = Color32::from_rgb(24, 26, 32);
            let bg_surface = Color32::from_rgb(32, 35, 43);
            let bg_row_hover = Color32::from_rgb(42, 46, 58);
            let border = Color32::from_rgb(54, 58, 70);
            let accent = Color32::from_rgb(59, 123, 246);
            let folder_amber = Color32::from_rgb(235, 179, 76);
            let text_main = Color32::from_rgb(238, 240, 246);
            let text_dim = Color32::from_rgb(148, 154, 170);

            let places_dir = rustudio_core::paths::android_external_dir().join("Places");
            let internal_dir = rustudio_core::paths::android_internal_dir();

            let icon_pill = |ui: &mut egui::Ui, icon: &str, label: &str, active: bool| -> bool {
                let fill = if active {
                    Color32::from_rgba_unmultiplied(59, 123, 246, 52)
                } else {
                    bg_surface
                };
                let stroke = if active {
                    Stroke::new(1.0, accent)
                } else {
                    Stroke::new(1.0, border)
                };
                let fg = if active { Color32::WHITE } else { text_main };
                let font = FontId::proportional(12.5);
                let galley = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font, fg));
                let w = 10.0 + 15.0 + 6.0 + galley.size().x + 11.0;
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
                let p = ui.painter_at(rect);
                p.rect_filled(rect, CornerRadius::same(8), if resp.hovered() && !active { bg_row_hover } else { fill });
                p.rect_stroke(rect, CornerRadius::same(8), stroke, egui::StrokeKind::Inside);
                let ir = Rect::from_center_size(Pos2::new(rect.min.x + 17.5, rect.center().y), Vec2::splat(15.0));
                rustudio_engine::ti::paint(&p, ir, icon, if active { accent } else { text_dim });
                p.galley(Pos2::new(rect.min.x + 30.0, rect.center().y - galley.size().y * 0.5), galley, fg);
                resp.clicked()
            };

            let format_size = |bytes: u64| -> String {
                if bytes >= 1024 * 1024 {
                    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
                } else if bytes >= 1024 {
                    format!("{:.0} KB", bytes as f64 / 1024.0)
                } else {
                    format!("{bytes} B")
                }
            };

            let file_icon_and_color = |path: &Path| -> (&'static str, Color32) {
                let ext = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default();
                match ext.as_str() {
                    "rbxl" | "rbxlx" | "rbxm" | "rbxmx" => ("box", Color32::from_rgb(104, 174, 255)),
                    "lua" | "luau" | "json" | "toml" => ("file-code", Color32::from_rgb(122, 210, 152)),
                    "png" | "jpg" | "jpeg" | "webp" | "bmp" => ("photo", Color32::from_rgb(208, 146, 245)),
                    _ => ("file", text_dim),
                }
            };

            egui::Area::new(egui::Id::new("android_file_picker_modal"))
                .order(egui::Order::Foreground)
                .fixed_pos(pos)
                .show(ctx, |ui| {
                    egui::Frame::NONE
                        .fill(bg_card)
                        .stroke(Stroke::new(1.0, border))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::same(14))
                        .show(ui, |ui| {
                            ui.set_width(size.x - 28.0);
                            ui.set_min_height(size.y - 28.0);
                            ui.set_max_height(size.y - 28.0);

                            // Header bar: icon + title on left, hidden-toggle & close on right.
                            ui.horizontal(|ui| {
                                let hdr_icon = match modal.kind {
                                    Kind::PickFolder => "folder-open",
                                    Kind::SaveFile => "device-floppy",
                                    Kind::PickFile => "file",
                                };
                                let (ir, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                                rustudio_engine::ti::paint(ui.painter(), ir, hdr_icon, accent);
                                ui.add_space(4.0);
                                ui.label(RichText::new(&modal.title).size(16.0).strong().color(text_main));

                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let (cr, cresp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                                    ui.painter().rect_filled(
                                        cr,
                                        CornerRadius::same(8),
                                        if cresp.hovered() { bg_row_hover } else { bg_surface },
                                    );
                                    rustudio_engine::ti::paint(ui.painter(), cr.shrink(6.0), "x", text_dim);
                                    if cresp.clicked() {
                                        finish = Some(None);
                                    }

                                    let (hr, hresp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                                    ui.painter().rect_filled(
                                        hr,
                                        CornerRadius::same(8),
                                        if modal.show_hidden {
                                            Color32::from_rgba_unmultiplied(59, 123, 246, 52)
                                        } else if hresp.hovered() {
                                            bg_row_hover
                                        } else {
                                            bg_surface
                                        },
                                    );
                                    rustudio_engine::ti::paint(
                                        ui.painter(),
                                        hr.shrink(6.0),
                                        if modal.show_hidden { "eye" } else { "eye-off" },
                                        if modal.show_hidden { accent } else { text_dim },
                                    );
                                    if hresp.clicked() {
                                        modal.show_hidden = !modal.show_hidden;
                                    }
                                });
                            });

                            ui.add_space(8.0);

                            // Quick location pills.
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                                let in_places = modal.dir.starts_with(&places_dir);
                                let in_internal = !in_places && modal.dir.starts_with(&internal_dir);
                                if icon_pill(ui, "home", "Places", in_places) {
                                    let _ = std::fs::create_dir_all(&places_dir);
                                    modal.dir = places_dir.clone();
                                    modal.selected.clear();
                                }
                                if icon_pill(ui, "folder", "App Files", in_internal) {
                                    modal.dir = internal_dir.clone();
                                    modal.selected.clear();
                                }
                                if modal.kind == Kind::PickFile && icon_pill(ui, "device-mobile", "Device Files", false) {
                                    crate::android_bridge::open_saf_picker();
                                }
                                if icon_pill(ui, "folder-plus", "New Folder", modal.new_folder.is_some()) {
                                    if modal.new_folder.is_some() {
                                        modal.new_folder = None;
                                    } else {
                                        modal.new_folder = Some(String::new());
                                        crate::android_bridge::show_keyboard_now();
                                    }
                                }
                            });

                            ui.add_space(6.0);

                            // Breadcrumb bar with Up button.
                            egui::Frame::NONE
                                .fill(Color32::from_rgb(18, 20, 26))
                                .stroke(Stroke::new(1.0, Color32::from_rgb(42, 46, 56)))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::symmetric(8, 5))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing = Vec2::new(4.0, 0.0);
                                        let can_up = modal.dir.parent().is_some();
                                        let (ur, uresp) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
                                        if can_up && uresp.hovered() {
                                            ui.painter().rect_filled(ur, CornerRadius::same(5), bg_row_hover);
                                        }
                                        rustudio_engine::ti::paint(
                                            ui.painter(),
                                            ur.shrink(3.0),
                                            "arrow-up",
                                            if can_up { text_main } else { Color32::from_rgb(72, 76, 90) },
                                        );
                                        if can_up && uresp.clicked() {
                                            if let Some(parent) = modal.dir.parent().map(Path::to_path_buf) {
                                                modal.dir = parent;
                                                modal.selected.clear();
                                            }
                                        }

                                        // Build friendly breadcrumb segments.
                                        let (root_label, root_path, rel_opt) = if let Ok(rel) = modal.dir.strip_prefix(&places_dir) {
                                            ("Places", places_dir.clone(), Some(rel.to_path_buf()))
                                        } else if let Ok(rel) = modal.dir.strip_prefix(&internal_dir) {
                                            ("App Files", internal_dir.clone(), Some(rel.to_path_buf()))
                                        } else {
                                            ("/", PathBuf::from("/"), None)
                                        };
                                        let mut crumbs: Vec<(String, PathBuf)> = vec![(root_label.to_string(), root_path.clone())];
                                        if let Some(rel) = rel_opt {
                                            let mut acc = root_path;
                                            for comp in rel.components() {
                                                let s = comp.as_os_str().to_string_lossy().to_string();
                                                if !s.is_empty() {
                                                    acc = acc.join(&s);
                                                    crumbs.push((s, acc.clone()));
                                                }
                                            }
                                        } else {
                                            let mut acc = PathBuf::from("/");
                                            for comp in modal.dir.components() {
                                                if let std::path::Component::Normal(n) = comp {
                                                    let s = n.to_string_lossy().to_string();
                                                    acc = acc.join(&s);
                                                    crumbs.push((s, acc.clone()));
                                                }
                                            }
                                        }
                                        let start = crumbs.len().saturating_sub(4);
                                        if start > 0 {
                                            ui.label(RichText::new("…").size(12.0).color(text_dim));
                                        }
                                        for (idx, (label, path)) in crumbs.iter().enumerate().skip(start) {
                                            if idx > start {
                                                let (sr, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                                                rustudio_engine::ti::paint(ui.painter(), sr, "chevron-right", text_dim);
                                            }
                                            let is_last = idx + 1 == crumbs.len();
                                            let col = if is_last { text_main } else { text_dim };
                                            let resp = ui.add(
                                                egui::Button::new(RichText::new(label).size(12.0).color(col))
                                                    .frame(false),
                                            );
                                            if !is_last && resp.clicked() {
                                                modal.dir = path.clone();
                                                modal.selected.clear();
                                            }
                                        }
                                    });
                                });

                            // Optional inline "New Folder" creation row.
                            if let Some(mut nf) = modal.new_folder.take() {
                                ui.add_space(6.0);
                                let mut keep = true;
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 0.0);
                                    let edit = ui.add_sized(
                                        [(ui.available_width() - 108.0).max(100.0), 30.0],
                                        egui::TextEdit::singleline(&mut nf)
                                            .hint_text("New folder name")
                                            .font(FontId::proportional(13.0)),
                                    );
                                    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                    let create_clicked = ui
                                        .add_enabled(
                                            !nf.trim().is_empty(),
                                            egui::Button::new(RichText::new("Create").size(12.5).strong().color(Color32::WHITE))
                                                .fill(accent)
                                                .corner_radius(CornerRadius::same(7))
                                                .min_size(Vec2::new(66.0, 30.0)),
                                        )
                                        .clicked();
                                    if (enter || create_clicked) && !nf.trim().is_empty() {
                                        let target = modal.dir.join(nf.trim());
                                        if std::fs::create_dir_all(&target).is_ok() {
                                            modal.dir = target;
                                            modal.selected.clear();
                                        }
                                        keep = false;
                                    }
                                    let (xr, xresp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                                    ui.painter().rect_filled(xr, CornerRadius::same(7), bg_surface);
                                    rustudio_engine::ti::paint(ui.painter(), xr.shrink(6.0), "x", text_dim);
                                    if xresp.clicked() {
                                        keep = false;
                                    }
                                });
                                if keep {
                                    modal.new_folder = Some(nf);
                                }
                            }

                            ui.add_space(6.0);

                            // Directory listing.
                            let mut entries: Vec<(bool, String, PathBuf, Option<u64>)> = std::fs::read_dir(&modal.dir)
                                .ok()
                                .into_iter()
                                .flatten()
                                .flatten()
                                .filter_map(|e| {
                                    let path = e.path();
                                    let is_dir = path.is_dir();
                                    let name = e.file_name().to_string_lossy().to_string();
                                    if !modal.show_hidden && name.starts_with('.') {
                                        return None;
                                    }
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
                                    let meta_val = if is_dir {
                                        None
                                    } else {
                                        e.metadata().ok().map(|m| m.len())
                                    };
                                    Some((is_dir, name, path, meta_val))
                                })
                                .collect();
                            entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));

                            let footer_h = if modal.kind == Kind::SaveFile { 86.0 } else { 48.0 };
                            let list_h = (ui.available_height() - footer_h).max(80.0);

                            egui::Frame::NONE
                                .fill(Color32::from_rgb(18, 20, 26))
                                .stroke(Stroke::new(1.0, Color32::from_rgb(42, 46, 56)))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::same(6))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    egui::ScrollArea::vertical()
                                        .id_salt("android_file_picker_scroll")
                                        .auto_shrink([false, false])
                                        .max_height((list_h - 12.0).max(64.0))
                                        .show(ui, |ui| {
                                            ui.spacing_mut().item_spacing.y = 3.0;
                                            if entries.is_empty() {
                                                let empty_h = (list_h - 24.0).max(70.0);
                                                let (er, _) = ui.allocate_exact_size(
                                                    Vec2::new(ui.available_width(), empty_h),
                                                    Sense::hover(),
                                                );
                                                let ir = Rect::from_center_size(
                                                    Pos2::new(er.center().x, er.center().y - 12.0),
                                                    Vec2::splat(26.0),
                                                );
                                                rustudio_engine::ti::paint(ui.painter(), ir, "folder-open", Color32::from_rgb(86, 92, 108));
                                                ui.painter().text(
                                                    Pos2::new(er.center().x, er.center().y + 14.0),
                                                    egui::Align2::CENTER_CENTER,
                                                    if modal.kind == Kind::PickFolder {
                                                        "No subfolders here"
                                                    } else {
                                                        "This folder is empty"
                                                    },
                                                    FontId::proportional(13.0),
                                                    text_dim,
                                                );
                                            }
                                            for (is_dir, name, path, file_bytes) in entries {
                                                let is_sel = modal.selected.contains(&path);
                                                let row_w = ui.available_width();
                                                let (rect, resp) = ui.allocate_exact_size(Vec2::new(row_w, 36.0), Sense::click());
                                                let p = ui.painter_at(rect);
                                                let row_bg = if is_sel {
                                                    Color32::from_rgba_unmultiplied(59, 123, 246, 56)
                                                } else if resp.hovered() {
                                                    bg_row_hover
                                                } else {
                                                    Color32::TRANSPARENT
                                                };
                                                if row_bg != Color32::TRANSPARENT {
                                                    p.rect_filled(rect, CornerRadius::same(8), row_bg);
                                                }
                                                if is_sel {
                                                    p.rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, accent), egui::StrokeKind::Inside);
                                                }

                                                let icon_box = Rect::from_center_size(
                                                    Pos2::new(rect.min.x + 20.0, rect.center().y),
                                                    Vec2::splat(26.0),
                                                );
                                                let (glyph, gcol) = if is_dir {
                                                    ("folder", folder_amber)
                                                } else {
                                                    file_icon_and_color(&path)
                                                };
                                                p.rect_filled(
                                                    icon_box,
                                                    CornerRadius::same(6),
                                                    Color32::from_rgba_unmultiplied(gcol.r(), gcol.g(), gcol.b(), 26),
                                                );
                                                rustudio_engine::ti::paint(&p, icon_box.shrink(5.0), glyph, gcol);

                                                p.text(
                                                    Pos2::new(rect.min.x + 42.0, rect.center().y),
                                                    egui::Align2::LEFT_CENTER,
                                                    &name,
                                                    FontId::proportional(13.5),
                                                    text_main,
                                                );

                                                if is_dir {
                                                    let cr = Rect::from_center_size(
                                                        Pos2::new(rect.max.x - 14.0, rect.center().y),
                                                        Vec2::splat(15.0),
                                                    );
                                                    rustudio_engine::ti::paint(&p, cr, "chevron-right", text_dim);
                                                } else if let Some(sz) = file_bytes {
                                                    p.text(
                                                        Pos2::new(rect.max.x - 10.0, rect.center().y),
                                                        egui::Align2::RIGHT_CENTER,
                                                        format_size(sz),
                                                        FontId::proportional(11.5),
                                                        text_dim,
                                                    );
                                                }

                                                if resp.clicked() {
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
                                });

                            ui.add_space(8.0);

                            if modal.kind == Kind::SaveFile {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Name").size(13.0).color(text_dim));
                                    ui.add_sized(
                                        [ui.available_width().max(120.0), 32.0],
                                        egui::TextEdit::singleline(&mut modal.file_name)
                                            .font(FontId::proportional(13.5)),
                                    );
                                });
                                ui.add_space(6.0);
                            }

                            // Action footer (primary button right-aligned, Cancel beside it).
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
                                match modal.kind {
                                    Kind::SaveFile => {
                                        let ok = !modal.file_name.trim().is_empty();
                                        let save_btn = egui::Button::new(
                                            RichText::new("Save").size(13.5).strong().color(Color32::WHITE),
                                        )
                                        .fill(accent)
                                        .min_size(Vec2::new(84.0, 34.0))
                                        .corner_radius(CornerRadius::same(8));
                                        if ui.add_enabled(ok, save_btn).clicked() {
                                            finish = Some(Some(vec![modal.dir.join(modal.file_name.trim())]));
                                        }
                                    }
                                    Kind::PickFolder => {
                                        let pick_btn = egui::Button::new(
                                            RichText::new("Use This Folder").size(13.5).strong().color(Color32::WHITE),
                                        )
                                        .fill(accent)
                                        .min_size(Vec2::new(136.0, 34.0))
                                        .corner_radius(CornerRadius::same(8));
                                        if ui.add(pick_btn).clicked() {
                                            finish = Some(Some(vec![modal.dir.clone()]));
                                        }
                                    }
                                    Kind::PickFile if modal.multi => {
                                        let label = if modal.selected.is_empty() {
                                            "Import Selected".to_string()
                                        } else {
                                            format!("Import ({})", modal.selected.len())
                                        };
                                        let imp_btn = egui::Button::new(
                                            RichText::new(label).size(13.5).strong().color(Color32::WHITE),
                                        )
                                        .fill(accent)
                                        .min_size(Vec2::new(124.0, 34.0))
                                        .corner_radius(CornerRadius::same(8));
                                        if ui.add_enabled(!modal.selected.is_empty(), imp_btn).clicked() {
                                            finish = Some(Some(std::mem::take(&mut modal.selected)));
                                        }
                                    }
                                    Kind::PickFile => {}
                                }
                                let cancel_btn = egui::Button::new(
                                    RichText::new("Cancel").size(13.5).color(text_main),
                                )
                                .fill(bg_surface)
                                .stroke(Stroke::new(1.0, border))
                                .min_size(Vec2::new(80.0, 34.0))
                                .corner_radius(CornerRadius::same(8));
                                if ui.add(cancel_btn).clicked() {
                                    finish = Some(None);
                                }
                            });
                        });
                });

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
