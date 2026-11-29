//! Opt-in touch-first, fully customizable Mobile Studio UI + Edit-mode dynamic fly pad.
//!
//! Features:
//! - Layout-driven floating HUD (`MobileLayoutConfig`) with independent Landscape
//!   & Portrait placements, per-widget scale/opacity/visibility, custom bars, and
//!   user-created custom dropdown menus.
//! - Direct-manipulation visual HUD Customizer ("Customize UI"): drag widgets anywhere
//!   with 8dp grid & center-snap guides, drag corner handles to scale, drag the joystick's
//!   outer capture handle to resize its touch zone, edit items & dropdowns visually,
//!   switch starter presets, and safely export/share/import `RSTUI1:...` share codes or JSON.
//! - Multi-select Box Select mode + tap-to-add toggle, Double-Tap to Focus, and
//!   Long-Press Quick Context Popover (part actions or empty-space Insert Here).
//! - Native Android haptic feedback (`Tick`, `Click`, `Heavy`, `Double`).

use std::collections::HashMap;

use egui::{
    Align2, Color32, CornerRadius, FontId, Frame, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2,
};
use glam::Vec3;
use rbx_dom_weak::types::Ref;
use rustudio_core::mobile_layout::{
    ImportPreview, LayoutPreset, MenuItem, MobileAction, MobileLayoutConfig, WidgetKind,
    WidgetPlacement, ALLOWED_CUSTOM_ICONS,
};

use crate::android_bridge::{self, HapticKind};
use crate::app::{Editor, Tool};
use rustudio_engine::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MobileDrawer {
    Explorer,
    Properties,
    Output,
    Toolbox,
    Terrain,
    Scripts,
    Plugins,
}

impl MobileDrawer {
    pub const ALL: [Self; 7] = [
        Self::Explorer,
        Self::Properties,
        Self::Output,
        Self::Toolbox,
        Self::Terrain,
        Self::Scripts,
        Self::Plugins,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Explorer => "Explorer",
            Self::Properties => "Props",
            Self::Output => "Output",
            Self::Toolbox => "Toolbox",
            Self::Terrain => "Terrain",
            Self::Scripts => "Scripts",
            Self::Plugins => "Plugins",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Explorer => "Explorer",
            Self::Properties => "Properties",
            Self::Output => "Output & Command Bar",
            Self::Toolbox => "Toolbox",
            Self::Terrain => "Terrain Editor",
            Self::Scripts => "Script Editor",
            Self::Plugins => "Plugins",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Explorer => "list-tree",
            Self::Properties => "list-details",
            Self::Output => "terminal",
            Self::Toolbox => "package",
            Self::Terrain => "mountain",
            Self::Scripts => "file-code",
            Self::Plugins => "puzzle",
        }
    }

    fn from_action(a: MobileAction) -> Option<Self> {
        match a {
            MobileAction::DrawerExplorer => Some(Self::Explorer),
            MobileAction::DrawerProps => Some(Self::Properties),
            MobileAction::DrawerOutput => Some(Self::Output),
            MobileAction::DrawerToolbox => Some(Self::Toolbox),
            MobileAction::DrawerTerrain => Some(Self::Terrain),
            MobileAction::DrawerScripts => Some(Self::Scripts),
            MobileAction::DrawerPlugins => Some(Self::Plugins),
            _ => None,
        }
    }
}

/// Quick popover shown when long-pressing the 3D viewport on touchscreens.
#[derive(Debug, Clone)]
pub struct TouchContextPopover {
    pub screen_pos: Pos2,
    pub hit_part: Option<Ref>,
    pub world_pos: Vec3,
}

/// Lifecycle of a single touch hold gesture for the Quick Context Popover.
/// Once a touch drifts >12dp or enters multi-touch/drag, it transitions to
/// `Cancelled` until lifted so pausing mid-camera-drag never re-arms the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LongPressPhase {
    Pending,
    Fired,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditDragKind {
    Move,
    Scale,
    JoystickTouchPad,
}

#[derive(Debug, Clone)]
struct HudDragEdit {
    widget_id: String,
    kind: EditDragKind,
    start_pointer: Pos2,
    start_rect: Rect,
    start_scale: f32,
    start_param: f32,
    snapped_center_x: bool,
    snapped_center_y: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MobileMenuTab {
    #[default]
    Place,
    Controls,
    Display,
}

#[derive(Debug, Clone)]
struct MobileAnims {
    menu: f32,
    insert: f32,
    drawer: f32,
    last_drawer: Option<MobileDrawer>,
    dropdown: f32,
    last_dropdown: Option<(String, Pos2)>,
    context: f32,
    last_context: Option<TouchContextPopover>,
    box_select: f32,
    selection_bar: f32,
    customizer: f32,
    menu_tab_pos: f32,
    toggle_haptics: f32,
    toggle_double_tap: f32,
    toggle_long_press: f32,
}

impl MobileAnims {
    fn new(layout: &MobileLayoutConfig) -> Self {
        Self {
            menu: 0.0,
            insert: 0.0,
            drawer: 0.0,
            last_drawer: None,
            dropdown: 0.0,
            last_dropdown: None,
            context: 0.0,
            last_context: None,
            box_select: 0.0,
            selection_bar: 0.0,
            customizer: 0.0,
            menu_tab_pos: 0.0,
            toggle_haptics: if layout.haptics_enabled { 1.0 } else { 0.0 },
            toggle_double_tap: if layout.double_tap_focus { 1.0 } else { 0.0 },
            toggle_long_press: if layout.long_press_menu { 1.0 } else { 0.0 },
        }
    }
}

#[inline]
fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    1.0 - inv * inv * inv
}

#[inline]
fn step_anim(val: &mut f32, open: bool, dt: f32, open_dur: f32, close_dur: f32) -> bool {
    let target = if open { 1.0 } else { 0.0 };
    let dur = if open { open_dur } else { close_dur }.max(0.01);
    let diff = target - *val;
    if diff.abs() <= 0.004 {
        *val = target;
        return false;
    }
    let step = (dt / dur).min(1.0);
    if diff > 0.0 {
        *val = (*val + step).min(1.0);
    } else {
        *val = (*val - step).max(0.0);
    }
    (*val - target).abs() > 0.004
}

#[inline]
fn damp_anim(val: &mut f32, target: f32, dt: f32, speed: f32) -> bool {
    let diff = target - *val;
    if diff.abs() <= 0.003 {
        *val = target;
        return false;
    }
    let k = 1.0 - (-speed * dt).exp();
    *val += diff * k;
    (target - *val).abs() > 0.003
}

#[inline]
fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let u = |x: u8, y: u8| ((x as f32) + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgba_unmultiplied(u(a.r(), b.r()), u(a.g(), b.g()), u(a.b(), b.b()), u(a.a(), b.a()))
}

pub struct MobileUiState {
    pub layout: MobileLayoutConfig,
    pub layout_undo: Option<MobileLayoutConfig>,
    pub open_drawer: Option<MobileDrawer>,
    pub menu_open: bool,
    pub menu_tab: MobileMenuTab,
    pub insert_open: bool,
    pub show_fly_pad: bool,
    /// Camera fly movement vector this frame (x = right, y = up, z = forward).
    pub fly_vec: Vec3,
    /// True while a finger is dragging the fly pad so the viewport doesn't also orbit.
    pub joystick_active: bool,
    /// Active touch finger currently steering the fly joystick (id, dynamic anchor center, last position).
    pub joystick_touch: Option<(egui::TouchId, Pos2, Pos2)>,
    /// Mouse/single-pointer dynamic anchor while dragging the joystick without raw Touch events.
    pub joystick_mouse_origin: Option<Pos2>,
    /// Active touch finger currently holding an Up/Down altitude button (id + +1/-1).
    pub altitude_touch: Option<(egui::TouchId, f32)>,
    /// Secondary touch finger looking around the viewport while the fly pad is held.
    pub look_touch: Option<(egui::TouchId, Pos2)>,
    /// Expanded interactive touch zone of the left-thumb dynamic fly joystick.
    pub joystick_zone_rect: Rect,
    /// Expanded interactive touch zone of the right-thumb Up/Down altitude buttons.
    pub altitude_zone_rect: Rect,
    /// Multi-select touch mode: dragging in viewport draws a marquee selection box.
    pub box_select_mode: bool,
    /// When true, tapping parts or dragging a marquee adds/toggles selection.
    pub multi_select_add: bool,
    /// Tracks last single tap for double-tap-to-focus.
    pub last_tap: Option<(std::time::Instant, Pos2, Option<Ref>)>,
    /// Tracks stationary touch hold for long-press quick context menu.
    pub long_press: Option<(std::time::Instant, Pos2, LongPressPhase)>,
    /// Currently visible long-press quick action / insert popover.
    pub context_popover: Option<TouchContextPopover>,
    /// Currently open custom dropdown `(dropdown_id, anchor_pos)`.
    pub open_dropdown: Option<(String, Pos2)>,
    /// Interactive direct-manipulation HUD customizer state.
    pub customize_mode: bool,
    pub selected_widget_id: Option<String>,
    pub editing_items_widget_id: Option<String>,
    pub editing_dropdown_id: Option<String>,
    pub show_presets_modal: bool,
    pub show_share_modal: bool,
    pub share_import_text: String,
    pub share_preview: Option<Result<ImportPreview, String>>,
    pub share_status: Option<String>,
    pub new_dd_name: String,
    pub new_dd_icon_idx: usize,
    pub add_action_category: usize,
    /// Last rendered screen rects of each widget (used by Customize Mode overlay).
    widget_rects: HashMap<String, Rect>,
    drag_edit: Option<HudDragEdit>,
    pub cmd_input: String,
    pub open_scripts: Vec<Ref>,
    pub active_script: Option<Ref>,
    pub scripts_fullscreen: bool,
    anims: MobileAnims,
}

impl MobileUiState {
    /// Smoothed `[0, 1]` slide progress for the active drawer (used to glide
    /// the ViewCube, altitude rocker, and right-edge widgets smoothly in sync).
    pub fn drawer_slide(&self) -> f32 {
        ease_out_cubic(self.anims.drawer)
    }
}

impl Default for MobileUiState {
    fn default() -> Self {
        let layout = MobileLayoutConfig::load_or_default();
        android_bridge::set_haptics_enabled(layout.haptics_enabled);
        let anims = MobileAnims::new(&layout);
        Self {
            layout,
            layout_undo: None,
            open_drawer: None,
            menu_open: false,
            menu_tab: MobileMenuTab::Place,
            insert_open: false,
            show_fly_pad: true,
            fly_vec: Vec3::ZERO,
            joystick_active: false,
            joystick_touch: None,
            joystick_mouse_origin: None,
            altitude_touch: None,
            look_touch: None,
            joystick_zone_rect: Rect::NOTHING,
            altitude_zone_rect: Rect::NOTHING,
            box_select_mode: false,
            multi_select_add: false,
            last_tap: None,
            long_press: None,
            context_popover: None,
            open_dropdown: None,
            customize_mode: false,
            selected_widget_id: None,
            editing_items_widget_id: None,
            editing_dropdown_id: None,
            show_presets_modal: false,
            show_share_modal: false,
            share_import_text: String::new(),
            share_preview: None,
            share_status: None,
            new_dd_name: "Custom".into(),
            new_dd_icon_idx: 0,
            add_action_category: 0,
            widget_rects: HashMap::new(),
            drag_edit: None,
            cmd_input: String::new(),
            open_scripts: Vec::new(),
            active_script: None,
            scripts_fullscreen: false,
            anims,
        }
    }
}

fn glass_bg_alpha(opacity: f32) -> Color32 {
    let a = (opacity.clamp(0.35, 1.0) * 245.0).round() as u8;
    Color32::from_rgba_unmultiplied(20, 23, 30, a)
}

fn glass_border() -> Stroke {
    Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 30))
}

fn glass_frame(margin: Margin, rounding: u8, opacity: f32) -> Frame {
    Frame::new()
        .fill(glass_bg_alpha(opacity))
        .stroke(glass_border())
        .corner_radius(CornerRadius::same(rounding))
        .inner_margin(margin)
}

fn icon_pill(
    ui: &mut egui::Ui,
    icon: &str,
    size: f32,
    active: bool,
    tint: Color32,
    tip: &str,
) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let bg = if active {
        theme::ACCENT
    } else if resp.hovered() {
        Color32::from_rgba_unmultiplied(255, 255, 255, 24)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(r, 8.0, bg);
    let col = if active { Color32::WHITE } else { tint };
    rustudio_engine::ti::paint(ui.painter(), r.shrink(size * 0.24), icon, col);
    resp.on_hover_text(tip)
}

fn icon_labeled_pill(
    ui: &mut egui::Ui,
    icon: &str,
    label: &str,
    width: f32,
    height: f32,
    active: bool,
    tint: Color32,
    tip: &str,
) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let bg = if active {
        theme::ACCENT
    } else if resp.hovered() {
        Color32::from_rgba_unmultiplied(255, 255, 255, 24)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(r, 8.0, bg);
    let col = if active { Color32::WHITE } else { tint };
    let icon_sz = (height * 0.44).clamp(13.0, 20.0);
    let icon_r = Rect::from_center_size(
        Pos2::new(r.center().x, r.min.y + height * 0.34),
        Vec2::splat(icon_sz),
    );
    rustudio_engine::ti::paint(ui.painter(), icon_r, icon, col);
    let lbl_col = if active {
        Color32::WHITE
    } else {
        Color32::from_rgba_unmultiplied(214, 222, 238, 225)
    };
    ui.painter().text(
        Pos2::new(r.center().x, r.max.y - 6.5),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional((height * 0.23).clamp(8.5, 10.5)),
        lbl_col,
    );
    resp.on_hover_text(tip)
}

fn safe_bounds(screen: Rect, insets: [f32; 4], right_reserved: f32) -> [f32; 4] {
    [
        screen.min.x + insets[0].max(4.0),
        screen.min.y + insets[1].max(4.0),
        (screen.max.x - insets[2].max(4.0) - right_reserved).max(screen.min.x + 180.0),
        screen.max.y - insets[3].max(4.0),
    ]
}

const SNAP_STEPS: &[f32] = &[0.25, 0.5, 1.0, 2.0, 4.0];

impl Editor {
    /// Resets per-frame touch fly state and draws the Edit-mode dynamic fly
    /// joystick + right-thumb Up/Down altitude buttons.
    /// Used in both Mobile UI (layout-driven) and Android Desktop UI.
    pub fn draw_edit_fly_pad(&mut self, ctx: &egui::Context) {
        self.mobile_ui.fly_vec = Vec3::ZERO;
        self.mobile_ui.joystick_active = false;
        self.mobile_ui.joystick_zone_rect = Rect::NOTHING;
        self.mobile_ui.altitude_zone_rect = Rect::NOTHING;

        let mobile_on = rustudio_core::rustudio_settings::mobile_ui();
        if !cfg!(target_os = "android") && !mobile_on {
            return;
        }
        let customizing = mobile_on && self.mobile_ui.customize_mode;
        if self.game.is_playing() || (!self.mobile_ui.show_fly_pad && !customizing) {
            self.mobile_ui.joystick_touch = None;
            self.mobile_ui.joystick_mouse_origin = None;
            self.mobile_ui.altitude_touch = None;
            return;
        }
        if self.start.visible
            || self.mobile_ui.menu_open
            || self.mobile_ui.insert_open
            || self.mobile_ui.open_dropdown.is_some()
            || self.ui.studio_settings.open
            || self.cloud.settings_open
            || self.plugin_store.ui.open
            || self.game.account.open
            || (self.mobile_ui.open_drawer == Some(MobileDrawer::Scripts) && self.mobile_ui.scripts_fullscreen)
        {
            self.mobile_ui.joystick_touch = None;
            self.mobile_ui.joystick_mouse_origin = None;
            self.mobile_ui.altitude_touch = None;
            return;
        }
        let rect = self.game.viewport_rect;
        if !rect.is_positive() || rect.width() < 260.0 || rect.height() < 180.0 {
            return;
        }
        let screen = ctx.content_rect();
        let portrait = screen.height() > screen.width();
        if mobile_on && portrait && self.mobile_ui.open_drawer.is_some() && !customizing {
            self.mobile_ui.joystick_touch = None;
            self.mobile_ui.joystick_mouse_origin = None;
            self.mobile_ui.altitude_touch = None;
            return;
        }

        let insets = crate::android_bridge::safe_insets_dp(ctx.pixels_per_point());
        let compact = portrait || screen.height() < 420.0;
        let drawer_slide = if mobile_on && !portrait && !customizing {
            self.mobile_ui.drawer_slide()
        } else {
            0.0
        };
        let drawer_w = if drawer_slide > 0.005 {
            ((screen.width() * 0.38).clamp(250.0, 360.0) + 8.0) * drawer_slide
        } else {
            0.0
        };
        let bounds = safe_bounds(screen, insets, drawer_w);

        // Read Joystick config from layout.
        let (j_vis, j_pl, j_rad, j_hit, j_dyn, j_op) = self
            .mobile_ui
            .layout
            .widget("joystick")
            .map(|w| {
                let pl = *w.placement(portrait);
                let (r, h, d) = match w.kind {
                    WidgetKind::Joystick { radius, touch_pad, dynamic } => (radius, touch_pad, dynamic),
                    _ => (56.0, 91.0, true),
                };
                (pl.visible, pl, r, h, d, w.opacity)
            })
            .unwrap_or((true, WidgetPlacement::new(rustudio_core::mobile_layout::AnchorH::Left, rustudio_core::mobile_layout::AnchorV::Bottom, 71.0, 62.0), 56.0, 91.0, true, 0.88));

        // Read Altitude Pad config from layout.
        let (a_vis, a_pl, a_sz, a_horiz, a_op) = self
            .mobile_ui
            .layout
            .widget("altitude")
            .map(|w| {
                let pl = *w.placement(portrait);
                let (s, hz) = match w.kind {
                    WidgetKind::AltitudePad { button_size, horizontal } => (button_size, horizontal),
                    _ => (46.0, false),
                };
                (pl.visible, pl, s, hz, w.opacity)
            })
            .unwrap_or((true, WidgetPlacement::new(rustudio_core::mobile_layout::AnchorH::Right, rustudio_core::mobile_layout::AnchorV::Bottom, 56.0, 62.0), 46.0, false, 0.88));

        let pad_r = (j_rad * j_pl.scale * if compact { 0.86 } else { 1.0 }).clamp(34.0, 88.0);
        let knob_r = (pad_r * 0.41).clamp(14.0, 34.0);
        let hit_pad = (j_hit * if compact { 0.72 } else { 1.0 }).clamp(16.0, 120.0);

        let ring_size = [pad_r * 2.0, pad_r * 2.0];
        let [jx, jy] = j_pl.resolve_top_left(bounds, ring_size);
        let rest_center = Pos2::new(jx + pad_r, jy + pad_r);
        let ring_rect = Rect::from_center_size(rest_center, Vec2::splat(pad_r * 2.0));
        self.mobile_ui.widget_rects.insert("joystick".into(), ring_rect);

        let stick_zone = Rect::from_min_max(
            Pos2::new((rest_center.x - pad_r - hit_pad).max(rect.min.x + 2.0), (rest_center.y - pad_r - hit_pad).max(rect.min.y + 52.0)),
            Pos2::new((rest_center.x + pad_r + hit_pad).min(rect.max.x - 2.0), (rest_center.y + pad_r + (hit_pad * 0.6).min(48.0)).min(rect.max.y - 2.0)),
        );

        let alt_btn_sz = (a_sz * a_pl.scale * if compact { 0.91 } else { 1.0 }).clamp(34.0, 72.0);
        // Connected rocker capsule: Up and Down touch seamlessly at the center divider.
        let alt_size = if a_horiz {
            [alt_btn_sz * 2.0, alt_btn_sz]
        } else {
            [alt_btn_sz, alt_btn_sz * 2.0]
        };
        let [ax, ay] = a_pl.resolve_top_left(bounds, alt_size);
        let up_r = Rect::from_min_size(Pos2::new(ax, ay), Vec2::splat(alt_btn_sz));
        let dn_r = if a_horiz {
            Rect::from_min_size(Pos2::new(ax + alt_btn_sz, ay), Vec2::splat(alt_btn_sz))
        } else {
            Rect::from_min_size(Pos2::new(ax, ay + alt_btn_sz), Vec2::splat(alt_btn_sz))
        };
        let alt_rect = up_r.union(dn_r);
        let alt_zone = alt_rect.expand(8.0);
        self.mobile_ui.widget_rects.insert("altitude".into(), alt_rect);

        // Continuous signed altitude velocity (-1.0..=1.0) from touch position relative
        // to the rocker midpoint so sliding cleanly switches Up <-> Down even if the
        // thumb drifts slightly sideways.
        let alt_vel_at = |pos: Pos2| -> f32 {
            let delta = if a_horiz {
                alt_rect.center().x - pos.x
            } else {
                alt_rect.center().y - pos.y
            };
            if delta.abs() < 3.0 {
                0.0
            } else {
                let t = ((delta.abs() - 3.0) / (alt_btn_sz * 0.72)).clamp(0.0, 1.0);
                let mag = 0.38 + 0.62 * t;
                delta.signum() * mag
            }
        };

        if j_vis || customizing {
            if !customizing {
                self.mobile_ui.joystick_zone_rect = stick_zone;
            }
            egui::Area::new(egui::Id::new("edit_fly_joystick_area"))
                .order(egui::Order::Middle)
                .fixed_pos(stick_zone.min)
                .interactable(!customizing)
                .show(ctx, |ui| {
                    let (zone_r, stick_resp) = ui.allocate_exact_size(
                        stick_zone.size(),
                        if customizing { Sense::hover() } else { Sense::click_and_drag() },
                    );
                    let clamp_anchor = |p: Pos2| {
                        Pos2::new(
                            p.x.clamp(zone_r.min.x + pad_r * 0.7, zone_r.max.x - pad_r * 0.7),
                            p.y.clamp(zone_r.min.y + pad_r * 0.7, zone_r.max.y - pad_r * 0.7),
                        )
                    };

                    if !customizing {
                        let modal_open = ctx.memory(|m| m.top_modal_layer()).is_some();
                        let joy_layer = ui.layer_id();
                        let alt_layer = egui::LayerId::new(egui::Order::Middle, egui::Id::new("edit_fly_altitude_area"));
                        let can_start_at = |pos: Pos2, allow_alt: bool| -> bool {
                            if modal_open {
                                return false;
                            }
                            match ctx.layer_id_at(pos) {
                                None => true,
                                Some(l) => {
                                    l == joy_layer
                                        || (allow_alt && l == alt_layer)
                                        || l.order == egui::Order::Background
                                }
                            }
                        };
                        // Copy touch events out of `ctx.input` first — calling
                        // `ctx.layer_id_at` inside `ctx.input` deadlocks egui's RwLock.
                        let (no_touches, touch_events) = ctx.input(|i| {
                            let no_t = !i.any_touches() && !i.pointer.primary_down();
                            let evs: Vec<(egui::TouchId, egui::TouchPhase, Pos2)> = i
                                .events
                                .iter()
                                .filter_map(|ev| match *ev {
                                    egui::Event::Touch { id, phase, pos, .. } => Some((id, phase, pos)),
                                    _ => None,
                                })
                                .collect();
                            (no_t, evs)
                        });
                        if modal_open || no_touches {
                            self.mobile_ui.joystick_touch = None;
                            self.mobile_ui.joystick_mouse_origin = None;
                            self.mobile_ui.altitude_touch = None;
                        }
                        for (id, phase, pos) in touch_events {
                            match phase {
                                egui::TouchPhase::Start => {
                                    if a_vis
                                        && self.mobile_ui.altitude_touch.is_none()
                                        && alt_rect.expand(10.0).contains(pos)
                                        && can_start_at(pos, true)
                                    {
                                        let v = alt_vel_at(pos);
                                        let init = if v == 0.0 {
                                            if up_r.contains(pos) { 0.5 } else { -0.5 }
                                        } else {
                                            v
                                        };
                                        self.mobile_ui.altitude_touch = Some((id, init));
                                        android_bridge::haptic(HapticKind::Tick);
                                    } else if self.mobile_ui.joystick_touch.is_none()
                                        && zone_r.contains(pos)
                                        && can_start_at(pos, false)
                                    {
                                        let anchor = if j_dyn { clamp_anchor(pos) } else { rest_center };
                                        self.mobile_ui.joystick_touch = Some((id, anchor, pos));
                                    }
                                }
                                egui::TouchPhase::Move => {
                                    if let Some((jid, _, jpos)) = &mut self.mobile_ui.joystick_touch {
                                        if *jid == id {
                                            *jpos = pos;
                                        }
                                    }
                                    if let Some((aid, y_dir)) = &mut self.mobile_ui.altitude_touch {
                                        if *aid == id {
                                            let next = alt_vel_at(pos);
                                            if next != 0.0 && *y_dir != 0.0 && next.signum() != y_dir.signum() {
                                                android_bridge::haptic(HapticKind::Tick);
                                            }
                                            *y_dir = next;
                                        }
                                    }
                                }
                                egui::TouchPhase::End | egui::TouchPhase::Cancel => {
                                    if self.mobile_ui.joystick_touch.is_some_and(|(jid, _, _)| jid == id) {
                                        self.mobile_ui.joystick_touch = None;
                                    }
                                    if self.mobile_ui.altitude_touch.is_some_and(|(aid, _)| aid == id) {
                                        self.mobile_ui.altitude_touch = None;
                                    }
                                }
                            }
                        }
                    }

                    let mut active_center = rest_center;
                    let mut active_pos: Option<Pos2> = None;
                    if !customizing {
                        if let Some((_, anchor, pos)) = self.mobile_ui.joystick_touch {
                            active_center = anchor;
                            active_pos = Some(pos);
                        } else if stick_resp.dragged() || stick_resp.is_pointer_button_down_on() {
                            if let Some(p) = ctx.input(|i| i.pointer.interact_pos()) {
                                let origin = *self.mobile_ui.joystick_mouse_origin.get_or_insert_with(|| {
                                    if j_dyn {
                                        let press = ctx.input(|i| i.pointer.press_origin()).unwrap_or(p);
                                        clamp_anchor(press)
                                    } else {
                                        rest_center
                                    }
                                });
                                active_center = origin;
                                active_pos = Some(p);
                            }
                        } else {
                            self.mobile_ui.joystick_mouse_origin = None;
                        }
                    }

                    let mut knob_off = Vec2::ZERO;
                    let mut turbo = false;
                    if let Some(p) = active_pos {
                        let d = p - active_center;
                        let len = d.length();
                        let raw = len / pad_r.max(1.0);
                        let max_vis = pad_r * 1.14;
                        knob_off = if len > max_vis { d * (max_vis / len) } else { d };
                        if raw > 0.08 && len > 1e-4 {
                            let mag = if raw <= 1.0 {
                                let t = (raw - 0.08) / 0.92;
                                0.12 + 0.88 * t * t
                            } else {
                                turbo = true;
                                let bt = ((raw - 1.0) / 0.50).clamp(0.0, 1.0);
                                1.0 + 1.5 * bt
                            };
                            let ux = d.x / len;
                            let uz = -d.y / len;
                            self.mobile_ui.fly_vec.x = ux * mag;
                            self.mobile_ui.fly_vec.z = uz * mag;
                        }
                        self.mobile_ui.joystick_active = true;
                        ctx.request_repaint();
                    }

                    let p = ui.painter();
                    let vis_mul = if j_vis { j_op } else { 0.30 };
                    let ring_a = ((if self.mobile_ui.joystick_active { 165.0 } else { 120.0 }) * vis_mul) as u8;
                    let stroke_a = ((if self.mobile_ui.joystick_active { 145.0 } else { 85.0 }) * vis_mul) as u8;
                    let ring_stroke = if turbo {
                        Stroke::new(2.2, Color32::from_rgb(56, 189, 248))
                    } else {
                        Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 255, 255, stroke_a))
                    };
                    p.circle_filled(active_center, pad_r + 6.0, Color32::from_rgba_unmultiplied(18, 22, 30, (44.0 * vis_mul) as u8));
                    p.circle_filled(active_center, pad_r, Color32::from_rgba_unmultiplied(18, 22, 30, ring_a));
                    p.circle_stroke(active_center, pad_r, ring_stroke);
                    let tick = Color32::from_rgba_unmultiplied(255, 255, 255, (52.0 * vis_mul) as u8);
                    p.line_segment([active_center + Vec2::new(-11.0, 0.0), active_center + Vec2::new(11.0, 0.0)], Stroke::new(1.0, tick));
                    p.line_segment([active_center + Vec2::new(0.0, -11.0), active_center + Vec2::new(0.0, 11.0)], Stroke::new(1.0, tick));
                    p.circle_filled(
                        active_center + knob_off,
                        knob_r,
                        if turbo {
                            Color32::from_rgb(56, 189, 248)
                        } else if self.mobile_ui.joystick_active {
                            theme::ACCENT.gamma_multiply(0.95)
                        } else {
                            Color32::from_rgba_unmultiplied(225, 232, 245, (195.0 * vis_mul) as u8)
                        },
                    );
                });
        }

        if a_vis || customizing {
            if !customizing {
                self.mobile_ui.altitude_zone_rect = alt_zone;
            }
            let alt_touch_y = self.mobile_ui.altitude_touch.map_or(0.0, |(_, y)| y);
            egui::Area::new(egui::Id::new("edit_fly_altitude_area"))
                .order(egui::Order::Middle)
                .fixed_pos(alt_zone.min)
                .interactable(!customizing)
                .show(ctx, |ui| {
                    let _ = ui.allocate_exact_size(alt_zone.size(), Sense::hover());
                    let rocker_resp = ui.interact(
                        alt_rect.expand(6.0),
                        ui.id().with("fly_alt_rocker"),
                        if customizing { Sense::hover() } else { Sense::click_and_drag() },
                    );
                    let mut active_y = if !customizing && self.mobile_ui.altitude_touch.is_some() {
                        alt_touch_y
                    } else if !customizing && (rocker_resp.is_pointer_button_down_on() || rocker_resp.dragged()) {
                        ctx.input(|i| i.pointer.interact_pos())
                            .map(&alt_vel_at)
                            .unwrap_or(0.0)
                    } else {
                        0.0
                    };
                    if active_y != 0.0 {
                        self.mobile_ui.fly_vec.y = active_y;
                        self.mobile_ui.joystick_active = true;
                        ctx.request_repaint();
                    } else if !customizing && (self.mobile_ui.altitude_touch.is_some() || rocker_resp.is_pointer_button_down_on()) {
                        self.mobile_ui.joystick_active = true;
                        ctx.request_repaint();
                        active_y = 0.0;
                    }

                    let p = ui.painter();
                    let vis_mul = if a_vis { a_op } else { 0.30 };
                    let rad = (alt_btn_sz * 0.5).round().clamp(8.0, 48.0) as u8;
                    let pill_cr = CornerRadius::same(rad);
                    p.rect_filled(
                        alt_rect,
                        pill_cr,
                        Color32::from_rgba_unmultiplied(18, 22, 30, (165.0 * vis_mul) as u8),
                    );
                    if active_y > 0.0 {
                        let up_cr = if a_horiz {
                            CornerRadius { nw: rad, sw: rad, ne: 0, se: 0 }
                        } else {
                            CornerRadius { nw: rad, ne: rad, sw: 0, se: 0 }
                        };
                        p.rect_filled(up_r, up_cr, theme::ACCENT.gamma_multiply(0.55 + 0.40 * active_y.abs()));
                    } else if active_y < 0.0 {
                        let dn_cr = if a_horiz {
                            CornerRadius { nw: 0, sw: 0, ne: rad, se: rad }
                        } else {
                            CornerRadius { nw: 0, ne: 0, sw: rad, se: rad }
                        };
                        p.rect_filled(dn_r, dn_cr, theme::ACCENT.gamma_multiply(0.55 + 0.40 * active_y.abs()));
                    }
                    let div_col = Color32::from_rgba_unmultiplied(255, 255, 255, (60.0 * vis_mul) as u8);
                    if a_horiz {
                        let mx = alt_rect.center().x;
                        p.line_segment(
                            [Pos2::new(mx, alt_rect.min.y + 6.0), Pos2::new(mx, alt_rect.max.y - 6.0)],
                            Stroke::new(1.0, div_col),
                        );
                    } else {
                        let my = alt_rect.center().y;
                        p.line_segment(
                            [Pos2::new(alt_rect.min.x + 6.0, my), Pos2::new(alt_rect.max.x - 6.0, my)],
                            Stroke::new(1.0, div_col),
                        );
                    }
                    p.rect_stroke(
                        alt_rect,
                        pill_cr,
                        Stroke::new(1.25, Color32::from_rgba_unmultiplied(255, 255, 255, (90.0 * vis_mul) as u8)),
                        egui::StrokeKind::Inside,
                    );
                    let ic_sz = Vec2::splat((alt_btn_sz * 0.48).clamp(16.0, 30.0));
                    rustudio_engine::ti::paint(
                        p,
                        Rect::from_center_size(up_r.center(), ic_sz),
                        "chevron-up",
                        if active_y > 0.0 { Color32::WHITE } else { Color32::from_rgba_unmultiplied(235, 240, 250, (220.0 * vis_mul) as u8) },
                    );
                    rustudio_engine::ti::paint(
                        p,
                        Rect::from_center_size(dn_r.center(), ic_sz),
                        "chevron-down",
                        if active_y < 0.0 { Color32::WHITE } else { Color32::from_rgba_unmultiplied(235, 240, 250, (220.0 * vis_mul) as u8) },
                    );
                });
        }
    }

    /// Handles Android Back button press when running Mobile UI (returns true if consumed).
    pub fn mobile_handle_back(&mut self) -> bool {
        if self.plugin_store.ui.open {
            self.plugin_store.ui.open = false;
            return true;
        }
        if self.mobile_ui.editing_dropdown_id.take().is_some() {
            return true;
        }
        if self.mobile_ui.editing_items_widget_id.take().is_some() {
            return true;
        }
        if self.mobile_ui.show_share_modal {
            self.mobile_ui.show_share_modal = false;
            return true;
        }
        if self.mobile_ui.show_presets_modal {
            self.mobile_ui.show_presets_modal = false;
            return true;
        }
        if self.mobile_ui.customize_mode {
            self.mobile_ui.customize_mode = false;
            self.mobile_ui.selected_widget_id = None;
            self.mobile_ui.drag_edit = None;
            self.mobile_ui.layout.save_to_disk();
            return true;
        }
        if self.mobile_ui.context_popover.take().is_some() {
            return true;
        }
        if self.mobile_ui.open_dropdown.take().is_some() {
            return true;
        }
        if self.mobile_ui.box_select_mode {
            self.mobile_ui.box_select_mode = false;
            self.mobile_ui.multi_select_add = false;
            return true;
        }
        if self.mobile_ui.menu_open {
            self.mobile_ui.menu_open = false;
            return true;
        }
        if self.mobile_ui.insert_open {
            self.mobile_ui.insert_open = false;
            return true;
        }
        if self.mobile_ui.open_drawer.is_some() {
            self.mobile_ui.open_drawer = None;
            return true;
        }
        false
    }

    /// Full touch-first, customizable Mobile Studio UI frame.
    pub fn mobile_editor_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        for r in std::mem::take(&mut self.open_script) {
            if !self.mobile_ui.open_scripts.contains(&r) {
                self.mobile_ui.open_scripts.push(r);
            }
            self.mobile_ui.active_script = Some(r);
            self.mobile_ui.open_drawer = Some(MobileDrawer::Scripts);
        }
        for r in std::mem::take(&mut self.close_script) {
            self.mobile_ui.open_scripts.retain(|x| *x != r);
            if self.mobile_ui.active_script == Some(r) {
                self.mobile_ui.active_script = self.mobile_ui.open_scripts.first().copied();
            }
        }
        self.mobile_ui.open_scripts.retain(|r| self.game.doc.exists(*r));
        if self.mobile_ui.active_script.is_some_and(|r| !self.game.doc.exists(r)) {
            self.mobile_ui.active_script = self.mobile_ui.open_scripts.first().copied();
        }
        if std::mem::take(&mut self.switch_to_viewport) {
            self.mobile_ui.open_drawer = None;
            self.mobile_ui.menu_open = false;
            self.mobile_ui.insert_open = false;
            self.mobile_ui.open_dropdown = None;
            self.mobile_ui.context_popover = None;
            self.mobile_ui.customize_mode = false;
        }

        let playing = self.game.is_playing();
        let screen = ctx.content_rect();
        let portrait = screen.height() > screen.width();
        let insets = crate::android_bridge::safe_insets_dp(ctx.pixels_per_point());
        let ime_h = crate::android_bridge::ime_height_dp(ctx.pixels_per_point());

        // Advance smooth Mobile UI animations (only requests repaint while moving).
        {
            let dt = ctx.input(|i| i.unstable_dt).clamp(0.001, 0.05);
            let m = &mut self.mobile_ui;
            let not_custom = !m.customize_mode && !playing;
            if let Some(d) = m.open_drawer {
                m.anims.last_drawer = Some(d);
            }
            if let Some(ref dd) = m.open_dropdown {
                m.anims.last_dropdown = Some(dd.clone());
            }
            if let Some(ref pop) = m.context_popover {
                m.anims.last_context = Some(pop.clone());
            }
            let has_sel = !self.game.doc.selection.is_empty();
            let sel_show = has_sel && !(portrait && m.open_drawer.is_some()) && not_custom;
            let tab_target = match m.menu_tab {
                MobileMenuTab::Place => 0.0,
                MobileMenuTab::Controls => 1.0,
                MobileMenuTab::Display => 2.0,
            };
            let mut moving = false;
            moving |= step_anim(&mut m.anims.menu, m.menu_open && not_custom, dt, 0.18, 0.13);
            moving |= step_anim(&mut m.anims.insert, m.insert_open && not_custom, dt, 0.17, 0.13);
            moving |= step_anim(&mut m.anims.drawer, m.open_drawer.is_some() && not_custom, dt, 0.21, 0.16);
            moving |= step_anim(&mut m.anims.dropdown, m.open_dropdown.is_some() && not_custom, dt, 0.16, 0.12);
            moving |= step_anim(&mut m.anims.context, m.context_popover.is_some() && not_custom, dt, 0.16, 0.12);
            moving |= step_anim(&mut m.anims.box_select, m.box_select_mode && not_custom, dt, 0.16, 0.12);
            moving |= step_anim(&mut m.anims.selection_bar, sel_show, dt, 0.17, 0.13);
            moving |= step_anim(&mut m.anims.customizer, m.customize_mode && !playing, dt, 0.18, 0.13);
            moving |= damp_anim(&mut m.anims.menu_tab_pos, tab_target, dt, 22.0);
            moving |= damp_anim(&mut m.anims.toggle_haptics, if m.layout.haptics_enabled { 1.0 } else { 0.0 }, dt, 22.0);
            moving |= damp_anim(&mut m.anims.toggle_double_tap, if m.layout.double_tap_focus { 1.0 } else { 0.0 }, dt, 22.0);
            moving |= damp_anim(&mut m.anims.toggle_long_press, if m.layout.long_press_menu { 1.0 } else { 0.0 }, dt, 22.0);
            if m.anims.drawer <= 0.004 && m.open_drawer.is_none() {
                m.anims.last_drawer = None;
            }
            if m.anims.dropdown <= 0.004 && m.open_dropdown.is_none() {
                m.anims.last_dropdown = None;
            }
            if m.anims.context <= 0.004 && m.context_popover.is_none() {
                m.anims.last_context = None;
            }
            if moving {
                ctx.request_repaint();
            }
        }

        // 1. Full-bleed 3D viewport!
        egui::CentralPanel::default()
            .frame(Frame::new().fill(theme::BG))
            .show(ui, |ui| {
                self.viewport_ui(ui);
            });
        self.hud.status_drawn = true;

        if playing {
            self.mobile_play_top_pill(ctx, screen, insets);
            return;
        }

        // Record live ViewCube rect for Customize Mode overlay.
        let vc_rect = self.view_selector_rect(ctx, self.game.viewport_rect);
        self.mobile_ui.widget_rects.insert("view_cube".into(), vc_rect);

        // 2. Render all layout-driven HUD widgets (Bars, Play Pill, Joystick, Altitude).
        self.render_customizable_hud(ctx, screen, insets, portrait);
        self.draw_edit_fly_pad(ctx);

        // 3. Active Drawer & popovers (rendered while open or animating closed).
        if !self.mobile_ui.customize_mode {
            if self.mobile_ui.open_drawer.is_some() || self.mobile_ui.anims.drawer > 0.005 {
                self.mobile_active_drawer(ctx, screen, insets, ime_h, portrait);
            }
            if self.mobile_ui.box_select_mode || self.mobile_ui.anims.box_select > 0.005 {
                self.mobile_box_select_banner(ctx, screen, insets);
            }
            if self.mobile_ui.open_dropdown.is_some() || self.mobile_ui.anims.dropdown > 0.005 {
                self.mobile_open_dropdown_popover(ctx, screen, insets);
            }
            if self.mobile_ui.context_popover.is_some() || self.mobile_ui.anims.context > 0.005 {
                self.mobile_touch_context_popover(ctx, screen, insets);
            }
            if self.mobile_ui.menu_open || self.mobile_ui.anims.menu > 0.005 {
                self.mobile_menu_sheet(ctx, screen, insets);
            }
            if self.mobile_ui.insert_open || self.mobile_ui.anims.insert > 0.005 {
                self.mobile_insert_sheet(ctx, screen, insets);
            }
        } else {
            // 4. Direct-manipulation visual HUD Customizer overlay & modals!
            self.mobile_customizer_overlay(ctx, screen, insets, portrait);
            if self.mobile_ui.editing_items_widget_id.is_some() {
                self.mobile_items_editor_modal(ctx, screen, insets);
            }
            if self.mobile_ui.show_presets_modal {
                self.mobile_presets_modal(ctx, screen, insets);
            }
            if self.mobile_ui.show_share_modal {
                self.mobile_share_modal(ctx, screen, insets);
            }
        }
    }

    fn mobile_play_top_pill(&mut self, ctx: &egui::Context, screen: Rect, insets: [f32; 4]) {
        let portrait = screen.height() > screen.width();
        // In portrait, tuck into the top-right corner beside the center
        // camera cutout on the exact same row as Roblox's top-left Unibar so
        // it never overlaps SettingsHub's tabs below.
        let top_y = screen.min.y + if portrait { 10.0 } else { insets[1].max(6.0) };
        let right_pad = insets[2].max(8.0);
        let mode = self.game.play.as_ref().map(|p| p.mode);
        let showing = self
            .game
            .play
            .as_ref()
            .filter(|p| p.mode == rustudio_engine::runtime::RunMode::Play)
            .map(|p| p.showing);
        // Anchor top-right in the topbar row so it stays completely clear of
        // Roblox's top-left Chrome Unibar AND never overlaps SettingsHub's tabs.
        let stop_w = if portrait { 58.0 } else { 66.0 };
        let side_w = if portrait { 48.0 } else { 54.0 };
        let btn_h = if portrait { 24.0 } else { 26.0 };
        let stop_fs = if portrait { 11.5 } else { 12.5 };
        let sub_fs = if portrait { 10.5 } else { 11.5 };
        egui::Area::new(egui::Id::new("mobile_play_top_pill"))
            .order(egui::Order::Middle)
            .anchor(Align2::RIGHT_TOP, Vec2::new(-right_pad, top_y))
            .show(ctx, |ui| {
                glass_frame(Margin::symmetric(if portrait { 6 } else { 8 }, 4), 18, 0.88).show(ui, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(if portrait { 5.0 } else { 6.0 }, 0.0);
                        let stop_btn = egui::Button::new(
                            RichText::new("■ Stop").size(stop_fs).color(Color32::WHITE).strong(),
                        )
                        .fill(Color32::from_rgb(200, 56, 56))
                        .corner_radius(12.0);
                        if ui.add_sized([stop_w, btn_h], stop_btn).clicked() && mode.is_some() {
                            android_bridge::haptic(HapticKind::Double);
                            self.stop_play();
                        }
                        if let Some(side) = showing {
                            use rustudio_engine::runtime::Side;
                            let is_srv = side == Side::Server;
                            let lbl = if is_srv { "Server" } else { "Client" };
                            let fill = if is_srv {
                                Color32::from_rgb(38, 128, 72)
                            } else {
                                Color32::from_rgba_unmultiplied(255, 255, 255, 22)
                            };
                            let btn = egui::Button::new(RichText::new(lbl).size(sub_fs).color(Color32::WHITE))
                                .fill(fill)
                                .corner_radius(12.0);
                            if ui.add_sized([side_w, btn_h], btn).clicked() {
                                android_bridge::haptic(HapticKind::Tick);
                                self.show_play_side(if is_srv { Side::Client } else { Side::Server });
                            }
                        }
                        let fps_w = if portrait { 42.0 } else { 48.0 };
                        let (fr, _) = ui.allocate_exact_size(Vec2::new(fps_w, btn_h), Sense::hover());
                        ui.painter().text(
                            fr.center(),
                            Align2::CENTER_CENTER,
                            format!("{:.0} fps", self.fps),
                            FontId::monospace(sub_fs),
                            theme::TEXT_DIM,
                        );
                    });
                });
            });
    }

    fn execute_mobile_action(&mut self, ctx: &egui::Context, action: MobileAction) {
        match action {
            MobileAction::Menu => {
                android_bridge::haptic(HapticKind::Tick);
                self.mobile_ui.menu_open = !self.mobile_ui.menu_open;
                self.mobile_ui.insert_open = false;
                self.mobile_ui.open_dropdown = None;
            }
            MobileAction::Undo => {
                android_bridge::haptic(HapticKind::Tick);
                self.ui_action(ctx, "undo");
            }
            MobileAction::Redo => {
                android_bridge::haptic(HapticKind::Tick);
                self.ui_action(ctx, "redo");
            }
            MobileAction::Insert => {
                android_bridge::haptic(HapticKind::Tick);
                self.mobile_ui.insert_open = !self.mobile_ui.insert_open;
                self.mobile_ui.menu_open = false;
                self.mobile_ui.open_dropdown = None;
            }
            MobileAction::Account => {
                android_bridge::haptic(HapticKind::Tick);
                self.game.account.open = !self.game.account.open;
                self.game.account.adding = false;
            }
            MobileAction::ToolSelect => {
                android_bridge::haptic(HapticKind::Tick);
                self.mobile_ui.box_select_mode = false;
                self.ui_action(ctx, "tool_select");
            }
            MobileAction::ToolMove => {
                android_bridge::haptic(HapticKind::Tick);
                self.mobile_ui.box_select_mode = false;
                self.ui_action(ctx, "tool_move");
            }
            MobileAction::ToolScale => {
                android_bridge::haptic(HapticKind::Tick);
                self.mobile_ui.box_select_mode = false;
                self.ui_action(ctx, "tool_scale");
            }
            MobileAction::ToolRotate => {
                android_bridge::haptic(HapticKind::Tick);
                self.mobile_ui.box_select_mode = false;
                self.ui_action(ctx, "tool_rotate");
            }
            MobileAction::ToolTransform => {
                android_bridge::haptic(HapticKind::Tick);
                self.mobile_ui.box_select_mode = false;
                self.ui_action(ctx, "transform");
            }
            MobileAction::BoxSelect => {
                android_bridge::haptic(HapticKind::Click);
                self.mobile_ui.box_select_mode = !self.mobile_ui.box_select_mode;
                if !self.mobile_ui.box_select_mode {
                    self.mobile_ui.multi_select_add = false;
                }
            }
            MobileAction::MultiSelectAdd => {
                android_bridge::haptic(HapticKind::Tick);
                self.mobile_ui.multi_select_add = !self.mobile_ui.multi_select_add;
            }
            MobileAction::GridSnap => {
                android_bridge::haptic(HapticKind::Tick);
                self.game.snap_move = !self.game.snap_move;
                self.game.snap_rotate = self.game.snap_move;
            }
            MobileAction::CycleSnapStep => {
                android_bridge::haptic(HapticKind::Tick);
                let idx = SNAP_STEPS
                    .iter()
                    .position(|&s| (s - self.game.move_inc).abs() < 0.05)
                    .map_or(0, |i| (i + 1) % SNAP_STEPS.len());
                self.game.move_inc = SNAP_STEPS[idx];
                self.game.snap_move = true;
            }
            MobileAction::Focus => {
                android_bridge::haptic(HapticKind::Click);
                self.focus_selection();
            }
            MobileAction::ToggleFlyPad => {
                android_bridge::haptic(HapticKind::Tick);
                self.mobile_ui.show_fly_pad = !self.mobile_ui.show_fly_pad;
            }
            MobileAction::Duplicate => {
                android_bridge::haptic(HapticKind::Click);
                self.ui_action(ctx, "duplicate");
            }
            MobileAction::Delete => {
                android_bridge::haptic(HapticKind::Heavy);
                self.ui_action(ctx, "delete");
            }
            MobileAction::Anchor => {
                android_bridge::haptic(HapticKind::Tick);
                self.ui_action(ctx, "anchor");
            }
            MobileAction::Lock => {
                android_bridge::haptic(HapticKind::Tick);
                self.ui_action(ctx, "lock");
            }
            MobileAction::Group => {
                android_bridge::haptic(HapticKind::Click);
                self.ui_action(ctx, "group");
            }
            MobileAction::Ungroup => {
                android_bridge::haptic(HapticKind::Click);
                self.ui_action(ctx, "ungroup");
            }
            MobileAction::DrawerExplorer
            | MobileAction::DrawerProps
            | MobileAction::DrawerOutput
            | MobileAction::DrawerToolbox
            | MobileAction::DrawerTerrain
            | MobileAction::DrawerScripts
            | MobileAction::DrawerPlugins => {
                if let Some(d) = MobileDrawer::from_action(action) {
                    android_bridge::haptic(HapticKind::Tick);
                    self.mobile_ui.open_drawer = if self.mobile_ui.open_drawer == Some(d) {
                        None
                    } else {
                        Some(d)
                    };
                }
            }
            MobileAction::ManagePlugins => {
                android_bridge::haptic(HapticKind::Tick);
                self.ui_action(ctx, "manage_plugins");
            }
            MobileAction::ToggleGrid => {
                android_bridge::haptic(HapticKind::Tick);
                self.show_grid = !self.show_grid;
            }
            MobileAction::CustomizeUi => {
                android_bridge::haptic(HapticKind::Heavy);
                self.enter_customize_mode();
            }
            MobileAction::Save => {
                android_bridge::haptic(HapticKind::Click);
                self.ui_action(ctx, "save");
            }
            MobileAction::OpenLocal => {
                android_bridge::haptic(HapticKind::Tick);
                self.ui_action(ctx, "open");
            }
            MobileAction::OpenRoblox => {
                android_bridge::haptic(HapticKind::Tick);
                self.ui_action(ctx, "open_roblox");
            }
            MobileAction::SwitchDesktopUi => {
                android_bridge::haptic(HapticKind::Click);
                rustudio_core::rustudio_settings::set_mobile_ui(false);
            }
        }
    }

    fn is_mobile_action_active(&self, action: MobileAction) -> bool {
        match action {
            MobileAction::Menu => self.mobile_ui.menu_open,
            MobileAction::Insert => self.mobile_ui.insert_open,
            MobileAction::Account => self.game.account.signed_in(),
            MobileAction::ToolSelect => self.tool == Tool::Select && !self.mobile_ui.box_select_mode,
            MobileAction::ToolMove => self.tool == Tool::Move && !self.mobile_ui.box_select_mode,
            MobileAction::ToolScale => self.tool == Tool::Scale && !self.mobile_ui.box_select_mode,
            MobileAction::ToolRotate => self.tool == Tool::Rotate && !self.mobile_ui.box_select_mode,
            MobileAction::ToolTransform => self.tool == Tool::Transform && !self.mobile_ui.box_select_mode,
            MobileAction::BoxSelect => self.mobile_ui.box_select_mode,
            MobileAction::MultiSelectAdd => self.mobile_ui.multi_select_add,
            MobileAction::GridSnap => self.game.snap_move,
            MobileAction::ToggleFlyPad => self.mobile_ui.show_fly_pad,
            MobileAction::Anchor => self.action_state("anchor").1 == Some(true),
            MobileAction::Lock => self.action_state("lock").1 == Some(true),
            MobileAction::ToggleGrid => self.show_grid,
            MobileAction::CustomizeUi => self.mobile_ui.customize_mode,
            MobileAction::ManagePlugins => self.plugin_store.ui.open,
            other => MobileDrawer::from_action(other).is_some_and(|d| self.mobile_ui.open_drawer == Some(d)),
        }
    }

    fn enter_customize_mode(&mut self) {
        self.mobile_ui.customize_mode = true;
        self.mobile_ui.menu_open = false;
        self.mobile_ui.insert_open = false;
        self.mobile_ui.open_drawer = None;
        self.mobile_ui.open_dropdown = None;
        self.mobile_ui.context_popover = None;
        self.mobile_ui.box_select_mode = false;
        self.mobile_ui.selected_widget_id = Some("joystick".into());
        self.mobile_ui.layout_undo = Some(self.mobile_ui.layout.clone());
    }

    fn render_customizable_hud(&mut self, ctx: &egui::Context, screen: Rect, insets: [f32; 4], portrait: bool) {
        let customizing = self.mobile_ui.customize_mode;
        let drawer_slide = if !portrait && !customizing {
            self.mobile_ui.drawer_slide()
        } else {
            0.0
        };
        let drawer_w = if drawer_slide > 0.005 {
            ((screen.width() * 0.38).clamp(250.0, 360.0) + 8.0) * drawer_slide
        } else {
            0.0
        };
        let bounds = safe_bounds(screen, insets, drawer_w);
        let full_bounds = safe_bounds(screen, insets, 0.0);
        let has_sel = !self.game.doc.selection.is_empty();
        let sel_ease = ease_out_cubic(self.mobile_ui.anims.selection_bar);
        let compact_top = portrait && screen.width() < 370.0;

        // Clone widget metadata list so we can mutate `self` when an action fires.
        let widgets = self.mobile_ui.layout.widgets.clone();
        let mut pending_action: Option<MobileAction> = None;
        let mut pending_dropdown: Option<(String, Pos2)> = None;
        let mut pending_play = false;

        for w in &widgets {
            let pl = w.placement(portrait);
            if !pl.visible && !customizing {
                continue;
            }
            let effective_op = if pl.visible { w.opacity } else { 0.30 };

            match &w.kind {
                WidgetKind::Joystick { .. } | WidgetKind::AltitudePad { .. } | WidgetKind::ViewCube { .. } => {
                    // Rendered by draw_edit_fly_pad / draw_viewport_hud.
                }
                WidgetKind::PlayPill => {
                    let est = self
                        .mobile_ui
                        .widget_rects
                        .get(&w.id)
                        .map(|r| [r.width(), r.height()])
                        .unwrap_or([118.0 * pl.scale, 36.0 * pl.scale]);
                    let b = if w.id == "play_pill" && !portrait { full_bounds } else { bounds };
                    let [x, y] = pl.resolve_top_left(b, est);
                    let resp = egui::Area::new(egui::Id::new(("mob_w", &w.id)))
                        .order(egui::Order::Middle)
                        .fixed_pos(Pos2::new(x, y))
                        .interactable(!customizing)
                        .show(ctx, |ui| {
                            glass_frame(Margin::symmetric(6, 4), 16, effective_op).show(ui, |ui| {
                                let play_w = (if compact_top { 62.0 } else { 70.0 }) * pl.scale;
                                let play_h = (if compact_top { 26.0 } else { 28.0 }) * pl.scale;
                                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    ui.set_min_height(play_h);
                                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 0.0);
                                    let play_btn = egui::Button::new(
                                        RichText::new("▶ Play").size(12.5 * pl.scale.clamp(0.85, 1.25)).color(Color32::WHITE).strong(),
                                    )
                                    .fill(theme::ACCENT)
                                    .corner_radius(12.0);
                                    if ui.add_sized([play_w, play_h], play_btn).clicked() {
                                        pending_play = true;
                                    }
                                    if !portrait || screen.width() > 380.0 {
                                        let fps_w = 48.0 * pl.scale.clamp(0.85, 1.25);
                                        let (fr, _) = ui.allocate_exact_size(Vec2::new(fps_w, play_h), Sense::hover());
                                        ui.painter().text(
                                            fr.center(),
                                            Align2::CENTER_CENTER,
                                            format!("{:.0} fps", self.fps),
                                            FontId::monospace(11.0 * pl.scale.clamp(0.85, 1.2)),
                                            theme::TEXT_DIM,
                                        );
                                    }
                                });
                            });
                        });
                    self.mobile_ui.widget_rects.insert(w.id.clone(), resp.response.rect);
                }
                WidgetKind::Bar {
                    horizontal_landscape,
                    horizontal_portrait,
                    show_labels_portrait,
                    only_when_selected,
                    items,
                } => {
                    let sel_anim = if *only_when_selected && !customizing { sel_ease } else { 1.0 };
                    if *only_when_selected && !customizing && sel_anim <= 0.005 {
                        continue;
                    }
                    let horizontal = if portrait { *horizontal_portrait } else { *horizontal_landscape };
                    let use_labels = portrait && *show_labels_portrait && horizontal;
                    let use_icon_labels = !use_labels
                        && self.mobile_ui.layout.show_tool_labels
                        && (w.id == "tools" || w.id == "drawers" || *only_when_selected)
                        && (!portrait || screen.width() >= 340.0)
                        && (portrait || screen.width() >= 730.0 || !horizontal);
                    let base_btn = if *only_when_selected {
                        28.0
                    } else if compact_top {
                        27.0
                    } else if portrait || screen.height() < 430.0 {
                        30.0
                    } else {
                        32.0
                    };
                    let btn_sz = (base_btn * pl.scale).clamp(24.0, 52.0);
                    let tile_w = if use_icon_labels {
                        if horizontal {
                            (btn_sz + 8.0).clamp(36.0, 52.0)
                        } else {
                            (btn_sz + 10.0).clamp(40.0, 52.0)
                        }
                    } else {
                        btn_sz
                    };
                    let tile_h = if use_icon_labels {
                        if horizontal {
                            (btn_sz + 7.0).clamp(35.0, 50.0)
                        } else {
                            (btn_sz + 4.0).clamp(34.0, 48.0)
                        }
                    } else {
                        btn_sz
                    };
                    let est = self
                        .mobile_ui
                        .widget_rects
                        .get(&w.id)
                        .filter(|r| items.len() <= 1 || (r.width() >= r.height()) == horizontal)
                        .map(|r| [r.width(), r.height()])
                        .unwrap_or_else(|| {
                            let n = items.len().max(1) as f32;
                            if horizontal {
                                [n * (tile_w + 3.0) + 12.0, tile_h + 10.0]
                            } else {
                                [tile_w + 10.0, n * (tile_h + 3.0) + 12.0]
                            }
                        });
                    // Keep top-row bars aligned across the full top width (never shoved over by a drawer).
                    let use_bounds = if w.id == "top_left" || w.id == "top_right" || w.id == "tools" {
                        full_bounds
                    } else {
                        bounds
                    };
                    let [x, y] = pl.resolve_top_left(use_bounds, est);

                    let sel_label = if *only_when_selected {
                        let n = self.game.doc.selection.len();
                        if n == 0 {
                            Some("Selection".to_string())
                        } else if n == 1 {
                            self.game
                                .doc
                                .dom
                                .get_by_ref(self.game.doc.selection[0])
                                .map(|i| {
                                    if i.name.chars().count() > 12 {
                                        i.name.chars().take(11).collect::<String>() + "…"
                                    } else {
                                        i.name.clone()
                                    }
                                })
                                .or_else(|| Some("1 sel".into()))
                        } else {
                            Some(format!("{n} sel"))
                        }
                    } else {
                        None
                    };

                    let anim_dy = if *only_when_selected && !customizing {
                        (1.0 - sel_anim) * 12.0
                    } else {
                        0.0
                    };
                    let bar_interact = !customizing && (!*only_when_selected || (has_sel && !(portrait && self.mobile_ui.open_drawer.is_some())));
                    let resp = egui::Area::new(egui::Id::new(("mob_w", &w.id, horizontal)))
                        .order(egui::Order::Middle)
                        .fixed_pos(Pos2::new(x, y + anim_dy))
                        .interactable(bar_interact)
                        .show(ctx, |ui| {
                            if sel_anim < 0.999 {
                                ui.multiply_opacity(sel_anim);
                            }
                            let margin = if horizontal { Margin::symmetric(6, 4) } else { Margin::symmetric(4, 6) };
                            glass_frame(margin, 14, effective_op).show(ui, |ui| {
                                let mut render_items = |ui: &mut egui::Ui| {
                                    if let Some(ref lbl) = sel_label {
                                        if horizontal {
                                            ui.add_space(4.0);
                                        }
                                        ui.label(
                                            RichText::new(lbl)
                                                .size(12.0 * pl.scale.clamp(0.85, 1.2))
                                                .color(theme::TEXT)
                                                .strong(),
                                        );
                                        if horizontal {
                                            ui.add_space(3.0);
                                        }
                                        let sep = ui.allocate_exact_size(
                                            if horizontal { Vec2::new(1.0, btn_sz * 0.58) } else { Vec2::new(btn_sz * 0.58, 1.0) },
                                            Sense::hover(),
                                        ).0;
                                        ui.painter().rect_filled(sep, 0.0, Color32::from_rgba_unmultiplied(255, 255, 255, 36));
                                        if horizontal {
                                            ui.add_space(2.0);
                                        }
                                    }
                                    if items.is_empty() {
                                        ui.label(RichText::new(&w.name).size(11.0).weak());
                                    }
                                    for item in items {
                                        match item {
                                            MenuItem::Separator => {
                                                let sz = if horizontal {
                                                    Vec2::new(1.0, (btn_sz - 8.0).max(12.0))
                                                } else {
                                                    Vec2::new((btn_sz - 8.0).max(12.0), 1.0)
                                                };
                                                let sep = ui.allocate_exact_size(sz, Sense::hover()).0;
                                                ui.painter().rect_filled(sep, 0.0, Color32::from_rgba_unmultiplied(255, 255, 255, 34));
                                            }
                                            MenuItem::Action { action } => {
                                                let active = self.is_mobile_action_active(*action);
                                                if use_labels {
                                                    let avail_w = (screen.width() - insets[0] - insets[2] - 24.0).max(240.0);
                                                    let n = items.len().max(1) as f32;
                                                    let tab_w = ((avail_w - (n - 1.0) * 3.0 - 12.0) / n).clamp(38.0, 66.0);
                                                    let font_sz = if tab_w < 46.0 { 9.5 } else if tab_w < 54.0 { 10.5 } else { 11.5 };
                                                    let bg = if active { theme::ACCENT } else { Color32::TRANSPARENT };
                                                    let btn = egui::Button::new(
                                                        RichText::new(action.short_label())
                                                            .size(font_sz)
                                                            .color(if active { Color32::WHITE } else { theme::TEXT }),
                                                    )
                                                    .fill(bg)
                                                    .corner_radius(10.0);
                                                    if ui.add_sized([tab_w, 30.0 * pl.scale.clamp(0.85, 1.25)], btn).clicked() {
                                                        pending_action = Some(*action);
                                                    }
                                                } else if *action == MobileAction::Account {
                                                    let (r, bresp) = ui.allocate_exact_size(Vec2::splat(btn_sz), Sense::click());
                                                    self.ui_rects.insert("account", r);
                                                    let head_r = r.shrink((btn_sz * 0.08).max(1.5));
                                                    if let (true, Some(uid)) = (self.game.account.signed_in(), self.game.account.active_id()) {
                                                        let name = self
                                                            .game
                                                            .account
                                                            .profile()
                                                            .map(|p| p.name.as_str())
                                                            .unwrap_or("");
                                                        self.game.account.paint_head(ui, head_r, uid, name);
                                                        if self.game.account.open {
                                                            ui.painter().circle_stroke(
                                                                head_r.center(),
                                                                head_r.width() * 0.5 + 1.0,
                                                                Stroke::new(2.0, theme::ACCENT),
                                                            );
                                                        }
                                                    } else {
                                                        let fill = if self.game.account.open { theme::ACCENT } else { theme::PANEL_ALT };
                                                        ui.painter().circle_filled(r.center(), btn_sz * 0.42, fill);
                                                        rustudio_engine::ti::paint(ui.painter(), r.shrink(btn_sz * 0.23), "user", Color32::WHITE);
                                                    }
                                                    if bresp.on_hover_text(self.game.account.status_short()).clicked() {
                                                        pending_action = Some(*action);
                                                    }
                                                } else if *action == MobileAction::CycleSnapStep {
                                                    let lbl = if self.game.move_inc < 1.0 {
                                                        format!("{:.2}", self.game.move_inc)
                                                    } else {
                                                        format!("{:.0}s", self.game.move_inc)
                                                    };
                                                    let btn = egui::Button::new(
                                                        RichText::new(lbl).size(11.0 * pl.scale.clamp(0.85, 1.2)).color(theme::TEXT).strong(),
                                                    )
                                                    .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 16))
                                                    .corner_radius(8.0);
                                                    if ui.add_sized([btn_sz + 4.0, btn_sz], btn).on_hover_text("Cycle Grid Snap Size").clicked() {
                                                        pending_action = Some(*action);
                                                    }
                                                } else {
                                                    let tint = if *action == MobileAction::Delete {
                                                        Color32::from_rgb(245, 104, 98)
                                                    } else {
                                                        theme::TEXT
                                                    };
                                                    let clicked = if use_icon_labels {
                                                        icon_labeled_pill(
                                                            ui,
                                                            action.icon(),
                                                            action.short_label(),
                                                            tile_w,
                                                            tile_h,
                                                            active,
                                                            tint,
                                                            action.label(),
                                                        )
                                                        .clicked()
                                                    } else {
                                                        icon_pill(ui, action.icon(), btn_sz, active, tint, action.label()).clicked()
                                                    };
                                                    if clicked {
                                                        pending_action = Some(*action);
                                                    }
                                                }
                                            }
                                            MenuItem::Dropdown { id, label, icon, .. } => {
                                                let open = self.mobile_ui.open_dropdown.as_ref().is_some_and(|(oid, _)| oid == id);
                                                let pill_w = if horizontal { btn_sz + 14.0 } else { btn_sz };
                                                let (r, bresp) = ui.allocate_exact_size(Vec2::new(pill_w, btn_sz), Sense::click());
                                                let bg = if open {
                                                    theme::ACCENT
                                                } else if bresp.hovered() {
                                                    Color32::from_rgba_unmultiplied(255, 255, 255, 24)
                                                } else {
                                                    Color32::from_rgba_unmultiplied(255, 255, 255, 12)
                                                };
                                                ui.painter().rect_filled(r, 8.0, bg);
                                                let icon_r = Rect::from_min_size(r.min, Vec2::splat(btn_sz)).shrink(btn_sz * 0.24);
                                                rustudio_engine::ti::paint(
                                                    ui.painter(),
                                                    icon_r,
                                                    icon,
                                                    if open { Color32::WHITE } else { theme::TEXT },
                                                );
                                                if horizontal {
                                                    let chev_r = Rect::from_center_size(
                                                        Pos2::new(r.max.x - 7.5, r.center().y),
                                                        Vec2::splat(12.0),
                                                    );
                                                    rustudio_engine::ti::paint(
                                                        ui.painter(),
                                                        chev_r,
                                                        "chevron-down",
                                                        if open { Color32::WHITE } else { theme::TEXT_DIM },
                                                    );
                                                }
                                                if bresp.on_hover_text(label.as_str()).clicked() {
                                                    pending_dropdown = Some((id.clone(), Pos2::new(r.min.x, r.max.y + 4.0)));
                                                }
                                            }
                                        }
                                    }
                                };

                                if horizontal {
                                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                        ui.set_min_height(tile_h);
                                        ui.spacing_mut().item_spacing = Vec2::new(if use_icon_labels { 2.0 } else { 3.0 }, 0.0);
                                        render_items(ui);
                                    });
                                } else {
                                    ui.vertical(|ui| {
                                        ui.set_max_width(tile_w + 8.0);
                                        ui.spacing_mut().item_spacing = Vec2::new(0.0, if use_icon_labels { 2.0 } else { 4.0 });
                                        render_items(ui);
                                    });
                                }
                            });
                        });
                    self.mobile_ui.widget_rects.insert(w.id.clone(), resp.response.rect);
                }
            }
        }

        if pending_play {
            android_bridge::haptic(HapticKind::Double);
            self.ui_action(ctx, "test");
        }
        if let Some((dd_id, pos)) = pending_dropdown {
            android_bridge::haptic(HapticKind::Tick);
            if self.mobile_ui.open_dropdown.as_ref().is_some_and(|(oid, _)| *oid == dd_id) {
                self.mobile_ui.open_dropdown = None;
            } else {
                self.mobile_ui.open_dropdown = Some((dd_id, pos));
                self.mobile_ui.menu_open = false;
                self.mobile_ui.insert_open = false;
            }
        }
        if let Some(act) = pending_action {
            self.execute_mobile_action(ctx, act);
        }
    }

    fn mobile_box_select_banner(&mut self, ctx: &egui::Context, screen: Rect, insets: [f32; 4]) {
        let ease = ease_out_cubic(self.mobile_ui.anims.box_select);
        if ease <= 0.005 {
            return;
        }
        let portrait = screen.height() > screen.width();
        let base_y = if portrait { 90.0 } else { 52.0 };
        let top_y = screen.min.y + insets[1].max(6.0) + base_y - (1.0 - ease) * 14.0;
        egui::Area::new(egui::Id::new("mobile_box_select_banner"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0, top_y))
            .interactable(self.mobile_ui.box_select_mode)
            .show(ctx, |ui| {
                ui.multiply_opacity(ease);
                glass_frame(Margin::symmetric(12, 6), 16, 0.94).show(ui, |ui| {
                    let btn_h = 28.0;
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.set_min_height(btn_h);
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
                        ui.spacing_mut().button_padding = Vec2::new(12.0, 4.0);
                        ui.label(RichText::new("Box Select: drag to select").size(12.5).color(theme::TEXT).strong());
                        let add_btn = egui::Button::new(
                            RichText::new(if self.mobile_ui.multi_select_add { "+ Add: ON" } else { "+ Add" })
                                .size(12.0)
                                .color(Color32::WHITE)
                                .strong(),
                        )
                        .fill(if self.mobile_ui.multi_select_add {
                            theme::ACCENT
                        } else {
                            Color32::from_rgba_unmultiplied(255, 255, 255, 20)
                        })
                        .corner_radius(11.0)
                        .min_size(Vec2::new(68.0, btn_h));
                        if ui.add(add_btn).clicked() {
                            android_bridge::haptic(HapticKind::Tick);
                            self.mobile_ui.multi_select_add = !self.mobile_ui.multi_select_add;
                        }
                        let done_btn = egui::Button::new(RichText::new("Done").size(12.0).color(Color32::WHITE).strong())
                            .fill(Color32::from_rgb(46, 138, 86))
                            .corner_radius(11.0)
                            .min_size(Vec2::new(56.0, btn_h));
                        if ui.add(done_btn).clicked() {
                            android_bridge::haptic(HapticKind::Tick);
                            self.mobile_ui.box_select_mode = false;
                            self.mobile_ui.multi_select_add = false;
                        }
                    });
                });
            });
    }

    fn mobile_open_dropdown_popover(&mut self, ctx: &egui::Context, screen: Rect, insets: [f32; 4]) {
        let ease = ease_out_cubic(self.mobile_ui.anims.dropdown);
        let Some((dd_id, anchor)) = self
            .mobile_ui
            .open_dropdown
            .clone()
            .or_else(|| self.mobile_ui.anims.last_dropdown.clone())
        else {
            return;
        };
        if ease <= 0.005 {
            return;
        }
        let found = self.mobile_ui.layout.widgets.iter().find_map(|w| {
            let WidgetKind::Bar { items, .. } = &w.kind else { return None };
            items.iter().find_map(|it| match it {
                MenuItem::Dropdown { id, label, items, .. } if *id == dd_id => {
                    Some((label.clone(), items.clone()))
                }
                _ => None,
            })
        });
        let Some((label, items)) = found else {
            self.mobile_ui.open_dropdown = None;
            return;
        };

        let w = 186.0;
        let est_h = (items.len().max(1) as f32 * 34.0 + 44.0).min(300.0);
        let x = anchor.x.clamp(screen.min.x + insets[0].max(6.0), (screen.max.x - insets[2].max(6.0) - w).max(screen.min.x + 6.0));
        let y = if anchor.y + est_h > screen.max.y - insets[3].max(8.0) {
            (anchor.y - est_h - 42.0).max(screen.min.y + insets[1].max(6.0))
        } else {
            anchor.y
        };

        let mut picked: Option<MobileAction> = None;
        let mut close = false;
        egui::Area::new(egui::Id::new("mobile_custom_dropdown_popover"))
            .order(egui::Order::Tooltip)
            .fixed_pos(Pos2::new(x, y - (1.0 - ease) * 12.0))
            .interactable(self.mobile_ui.open_dropdown.is_some())
            .show(ctx, |ui| {
                ui.multiply_opacity(ease);
                glass_frame(Margin::same(8), 14, 0.96).show(ui, |ui| {
                    ui.set_width(w - 16.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&label).size(12.5).strong().color(theme::TEXT));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icon_pill(ui, "x", 24.0, false, theme::TEXT, "Close").clicked() {
                                close = true;
                            }
                        });
                    });
                    ui.separator();
                    egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                        if items.is_empty() {
                            ui.weak("Empty dropdown — edit in Customize UI.");
                        }
                        for act in &items {
                            let active = self.is_mobile_action_active(*act);
                            let (r, resp) = ui.allocate_exact_size(Vec2::new(w - 20.0, 30.0), Sense::click());
                            let bg = if active {
                                theme::ACCENT.gamma_multiply(0.85)
                            } else if resp.hovered() {
                                Color32::from_rgba_unmultiplied(255, 255, 255, 18)
                            } else {
                                Color32::from_rgba_unmultiplied(255, 255, 255, 8)
                            };
                            ui.painter().rect_filled(r, 8.0, bg);
                            let icon_r = Rect::from_min_size(Pos2::new(r.min.x + 6.0, r.center().y - 9.0), Vec2::splat(18.0));
                            rustudio_engine::ti::paint(ui.painter(), icon_r, act.icon(), Color32::WHITE);
                            ui.painter().text(
                                Pos2::new(r.min.x + 30.0, r.center().y),
                                Align2::LEFT_CENTER,
                                act.label(),
                                FontId::proportional(12.5),
                                Color32::WHITE,
                            );
                            if resp.clicked() {
                                picked = Some(*act);
                                close = true;
                            }
                            ui.add_space(3.0);
                        }
                    });
                });
            });
        if let Some(act) = picked {
            self.execute_mobile_action(ctx, act);
        }
        if close {
            self.mobile_ui.open_dropdown = None;
        }
    }

    fn mobile_touch_context_popover(&mut self, ctx: &egui::Context, screen: Rect, insets: [f32; 4]) {
        let ease = ease_out_cubic(self.mobile_ui.anims.context);
        let Some(pop) = self
            .mobile_ui
            .context_popover
            .clone()
            .or_else(|| self.mobile_ui.anims.last_context.clone())
        else {
            return;
        };
        if ease <= 0.005 {
            return;
        }
        let w = 236.0;
        let est_h = 160.0;
        // Position safely ABOVE the thumb so the user's finger doesn't occlude the menu.
        let x = (pop.screen_pos.x - w * 0.5)
            .clamp(screen.min.x + insets[0].max(8.0), (screen.max.x - insets[2].max(8.0) - w).max(screen.min.x + 8.0));
        let y = (pop.screen_pos.y - est_h - 28.0)
            .clamp(screen.min.y + insets[1].max(8.0) + 46.0, (screen.max.y - insets[3].max(8.0) - est_h).max(screen.min.y + 52.0));

        let mut close = false;
        let mut run_act: Option<MobileAction> = None;
        let mut insert_cls: Option<&'static str> = None;

        egui::Area::new(egui::Id::new("mobile_touch_context_popover"))
            .order(egui::Order::Tooltip)
            .fixed_pos(Pos2::new(x, y + (1.0 - ease) * 14.0))
            .interactable(self.mobile_ui.context_popover.is_some())
            .show(ctx, |ui| {
                ui.multiply_opacity(ease);
                glass_frame(Margin::same(10), 16, 0.96).show(ui, |ui| {
                    ui.set_width(w - 20.0);
                    if let Some(part_ref) = pop.hit_part {
                        let name = self
                            .game
                            .doc
                            .dom
                            .get_by_ref(part_ref)
                            .map(|i| i.name.clone())
                            .unwrap_or_else(|| "Part".into());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(name).size(13.0).strong().color(theme::TEXT));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if icon_pill(ui, "x", 26.0, false, theme::TEXT, "Close").clicked() {
                                    close = true;
                                }
                            });
                        });
                        ui.separator();
                        let actions = [
                            MobileAction::Focus,
                            MobileAction::Duplicate,
                            MobileAction::Anchor,
                            MobileAction::Lock,
                            MobileAction::Group,
                            MobileAction::Ungroup,
                            MobileAction::DrawerProps,
                            MobileAction::Delete,
                        ];
                        egui::Grid::new("ctx_part_grid")
                            .num_columns(2)
                            .spacing(Vec2::new(6.0, 6.0))
                            .show(ui, |ui| {
                                for (i, act) in actions.iter().enumerate() {
                                    let active = self.is_mobile_action_active(*act);
                                    let fill = if *act == MobileAction::Delete {
                                        Color32::from_rgba_unmultiplied(210, 62, 58, 175)
                                    } else if active {
                                        theme::ACCENT
                                    } else {
                                        Color32::from_rgba_unmultiplied(255, 255, 255, 16)
                                    };
                                    let btn = egui::Button::new(RichText::new(act.label()).size(12.0).color(Color32::WHITE))
                                        .fill(fill)
                                        .corner_radius(9.0);
                                    if ui.add_sized([102.0, 30.0], btn).clicked() {
                                        run_act = Some(*act);
                                        close = true;
                                    }
                                    if i % 2 == 1 {
                                        ui.end_row();
                                    }
                                }
                            });
                    } else {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Insert Here").size(13.0).strong().color(theme::TEXT));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if icon_pill(ui, "x", 26.0, false, theme::TEXT, "Close").clicked() {
                                    close = true;
                                }
                            });
                        });
                        ui.separator();
                        let items = [
                            ("Block Part", "Part"),
                            ("Wedge", "WedgePart"),
                            ("Spawn", "SpawnLocation"),
                            ("Model", "Model"),
                            ("PointLight", "PointLight"),
                            ("Box Select", "__box_select__"),
                        ];
                        egui::Grid::new("ctx_empty_grid")
                            .num_columns(2)
                            .spacing(Vec2::new(6.0, 6.0))
                            .show(ui, |ui| {
                                for (i, (lbl, cls)) in items.iter().enumerate() {
                                    let btn = egui::Button::new(RichText::new(*lbl).size(12.0).color(Color32::WHITE))
                                        .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 16))
                                        .corner_radius(9.0);
                                    if ui.add_sized([102.0, 30.0], btn).clicked() {
                                        insert_cls = Some(*cls);
                                        close = true;
                                    }
                                    if i % 2 == 1 {
                                        ui.end_row();
                                    }
                                }
                            });
                    }
                });
            });

        if let Some(act) = run_act {
            self.execute_mobile_action(ctx, act);
        }
        if let Some(cls) = insert_cls {
            if cls == "__box_select__" {
                self.execute_mobile_action(ctx, MobileAction::BoxSelect);
            } else {
                android_bridge::haptic(HapticKind::Click);
                let parent = self
                    .game
                    .doc
                    .workspace()
                    .unwrap_or_else(|| self.game.doc.dom.root_ref());
                self.insert_class(cls, parent);
                // Place newly inserted BasePart right at the long-pressed world point!
                if matches!(cls, "Part" | "WedgePart" | "SpawnLocation") {
                    if let Some(&new_ref) = self.game.doc.selection.first() {
                        let p = pop.world_pos;
                        let cf = rustudio_core::math::Xform {
                            pos: Vec3::new(p.x, p.y.max(0.5) + 1.0, p.z),
                            rot: glam::Mat3::IDENTITY,
                        }
                        .to_cframe();
                        self.game.doc.set_prop_live(
                            new_ref,
                            rustudio_core::ukey!("CFrame"),
                            rbx_dom_weak::types::Variant::CFrame(cf),
                        );
                    }
                }
            }
        }
        if close {
            self.mobile_ui.context_popover = None;
        }
    }

    /// Direct-manipulation visual HUD Customizer: drag widgets anywhere, scale via
    /// corner handles, resize the joystick's touch capture box directly, add custom
    /// bars & dropdowns, switch presets, and export/import share codes.
    fn mobile_customizer_overlay(&mut self, ctx: &egui::Context, screen: Rect, insets: [f32; 4], portrait: bool) {
        let bounds = safe_bounds(screen, insets, 0.0);
        let modal_blocking = self.mobile_ui.editing_items_widget_id.is_some()
            || self.mobile_ui.show_presets_modal
            || self.mobile_ui.show_share_modal;

        let cust_ease = ease_out_cubic(self.mobile_ui.anims.customizer);
        // 1. Dotted 8dp alignment grid + interactive drag/scale handles on every HUD widget.
        egui::Area::new(egui::Id::new("mobile_customizer_canvas"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .interactable(!modal_blocking)
            .show(ctx, |ui| {
                ui.multiply_opacity(cust_ease);
                let (full_r, _) = ui.allocate_exact_size(screen.size(), Sense::hover());
                let p = ui.painter();
                // Subtle translucent tint & dotted alignment grid.
                p.rect_filled(full_r, 0.0, Color32::from_rgba_unmultiplied(10, 14, 22, 65));
                let step = 32.0;
                let dot_col = Color32::from_rgba_unmultiplied(255, 255, 255, 26);
                let mut gx = bounds[0];
                while gx <= bounds[2] {
                    let mut gy = bounds[1];
                    while gy <= bounds[3] {
                        p.circle_filled(Pos2::new(gx, gy), 1.0, dot_col);
                        gy += step;
                    }
                    gx += step;
                }
                // Center snap guides when snapping.
                if let Some(ref de) = self.mobile_ui.drag_edit {
                    let guide = Stroke::new(1.2, Color32::from_rgba_unmultiplied(56, 189, 248, 190));
                    if de.snapped_center_x {
                        let cx = (bounds[0] + bounds[2]) * 0.5;
                        p.line_segment([Pos2::new(cx, bounds[1]), Pos2::new(cx, bounds[3])], guide);
                    }
                    if de.snapped_center_y {
                        let cy = (bounds[1] + bounds[3]) * 0.5;
                        p.line_segment([Pos2::new(bounds[0], cy), Pos2::new(bounds[2], cy)], guide);
                    }
                }

                let widgets_snap = self.mobile_ui.layout.widgets.clone();
                for w in &widgets_snap {
                    let Some(&wrect) = self.mobile_ui.widget_rects.get(&w.id) else {
                        continue;
                    };
                    let selected = self.mobile_ui.selected_widget_id.as_deref() == Some(w.id.as_str());
                    let pl = w.placement(portrait);

                    // For Joystick: draw live dashed blue Touch Capture Zone & outer resize handle!
                    if let WidgetKind::Joystick { radius, touch_pad, .. } = w.kind {
                        let compact = portrait || screen.height() < 420.0;
                        let pad_r = (radius * pl.scale * if compact { 0.86 } else { 1.0 }).clamp(34.0, 88.0);
                        let hit_p = (touch_pad * if compact { 0.72 } else { 1.0 }).clamp(16.0, 120.0);
                        let c = wrect.center();
                        let tz = Rect::from_min_max(
                            Pos2::new((c.x - pad_r - hit_p).max(screen.min.x + 2.0), (c.y - pad_r - hit_p).max(screen.min.y + 52.0)),
                            Pos2::new((c.x + pad_r + hit_p).min(screen.max.x - 2.0), (c.y + pad_r + (hit_p * 0.6).min(48.0)).min(screen.max.y - 2.0)),
                        );
                        p.rect_filled(tz, 18.0, Color32::from_rgba_unmultiplied(59, 130, 246, if selected { 34 } else { 16 }));
                        p.rect_stroke(tz, 18.0, Stroke::new(1.5, Color32::from_rgba_unmultiplied(56, 189, 248, if selected { 210 } else { 110 })), egui::StrokeKind::Inside);
                        if selected && !modal_blocking {
                            let h_pos = Pos2::new(tz.max.x, tz.min.y);
                            let h_rect = Rect::from_center_size(h_pos, Vec2::splat(26.0));
                            let h_resp = ui.interact(h_rect, ui.id().with(("tz_handle", &w.id)), Sense::drag());
                            p.circle_filled(h_pos, 11.0, Color32::from_rgb(14, 165, 233));
                            p.circle_stroke(h_pos, 11.0, Stroke::new(1.5, Color32::WHITE));
                            rustudio_engine::ti::paint(p, Rect::from_center_size(h_pos, Vec2::splat(13.0)), "arrows-maximize", Color32::WHITE);
                            if h_resp.drag_started() {
                                if let Some(ptr) = ctx.input(|i| i.pointer.interact_pos()) {
                                    android_bridge::haptic(HapticKind::Click);
                                    self.mobile_ui.drag_edit = Some(HudDragEdit {
                                        widget_id: w.id.clone(),
                                        kind: EditDragKind::JoystickTouchPad,
                                        start_pointer: ptr,
                                        start_rect: wrect,
                                        start_scale: pl.scale,
                                        start_param: touch_pad,
                                        snapped_center_x: false,
                                        snapped_center_y: false,
                                    });
                                }
                            }
                        }
                    }

                    // Widget selection frame & direct Move drag.
                    let stroke_col = if selected {
                        Color32::from_rgb(56, 189, 248)
                    } else if pl.visible {
                        Color32::from_rgba_unmultiplied(255, 255, 255, 115)
                    } else {
                        Color32::from_rgba_unmultiplied(255, 140, 120, 110)
                    };
                    p.rect_stroke(wrect.expand(2.0), 10.0, Stroke::new(if selected { 2.2 } else { 1.2 }, stroke_col), egui::StrokeKind::Outside);
                    if selected {
                        let tag_pos = Pos2::new(wrect.min.x, (wrect.min.y - 16.0).max(bounds[1]));
                        p.text(tag_pos, Align2::LEFT_TOP, &w.name, FontId::proportional(10.5), Color32::from_rgb(125, 211, 252));
                    }

                    if !modal_blocking {
                        let m_resp = ui.interact(wrect.expand(4.0), ui.id().with(("move_w", &w.id)), Sense::click_and_drag());
                        if m_resp.clicked() || m_resp.drag_started() {
                            if self.mobile_ui.selected_widget_id.as_deref() != Some(w.id.as_str()) {
                                android_bridge::haptic(HapticKind::Tick);
                                self.mobile_ui.selected_widget_id = Some(w.id.clone());
                            }
                        }
                        if m_resp.drag_started() {
                            if let Some(ptr) = ctx.input(|i| i.pointer.interact_pos()) {
                                self.mobile_ui.drag_edit = Some(HudDragEdit {
                                    widget_id: w.id.clone(),
                                    kind: EditDragKind::Move,
                                    start_pointer: ptr,
                                    start_rect: wrect,
                                    start_scale: pl.scale,
                                    start_param: 0.0,
                                    snapped_center_x: false,
                                    snapped_center_y: false,
                                });
                            }
                        }

                        // Bottom-right circular Scale handle on the selected widget!
                        if selected {
                            let s_pos = Pos2::new(wrect.max.x + 2.0, wrect.max.y + 2.0);
                            let s_rect = Rect::from_center_size(s_pos, Vec2::splat(26.0));
                            let s_resp = ui.interact(s_rect, ui.id().with(("scale_w", &w.id)), Sense::drag());
                            p.circle_filled(s_pos, 11.0, theme::ACCENT);
                            p.circle_stroke(s_pos, 11.0, Stroke::new(1.5, Color32::WHITE));
                            rustudio_engine::ti::paint(p, Rect::from_center_size(s_pos, Vec2::splat(13.0)), "arrows-diagonal", Color32::WHITE);
                            if s_resp.drag_started() {
                                if let Some(ptr) = ctx.input(|i| i.pointer.interact_pos()) {
                                    android_bridge::haptic(HapticKind::Click);
                                    self.mobile_ui.drag_edit = Some(HudDragEdit {
                                        widget_id: w.id.clone(),
                                        kind: EditDragKind::Scale,
                                        start_pointer: ptr,
                                        start_rect: wrect,
                                        start_scale: pl.scale,
                                        start_param: 0.0,
                                        snapped_center_x: false,
                                        snapped_center_y: false,
                                    });
                                }
                            }
                        }
                    }
                }

                // Process active direct-manipulation drag/scale/touch-pad resize.
                if let Some(mut de) = self.mobile_ui.drag_edit.take() {
                    let down = ctx.input(|i| i.pointer.primary_down());
                    if down {
                        if let Some(ptr) = ctx.input(|i| i.pointer.interact_pos()) {
                            let delta = ptr - de.start_pointer;
                            match de.kind {
                                EditDragKind::Move => {
                                    let mut nx = de.start_rect.min.x + delta.x;
                                    let mut ny = de.start_rect.min.y + delta.y;
                                    // Snap to 8dp grid.
                                    nx = (nx / 8.0).round() * 8.0;
                                    ny = (ny / 8.0).round() * 8.0;
                                    // Magnetic center snap!
                                    let cx_target = (bounds[0] + bounds[2] - de.start_rect.width()) * 0.5;
                                    let cy_target = (bounds[1] + bounds[3] - de.start_rect.height()) * 0.5;
                                    let snap_cx = (nx - cx_target).abs() < 12.0;
                                    let snap_cy = (ny - cy_target).abs() < 12.0;
                                    if snap_cx {
                                        nx = cx_target;
                                        if !de.snapped_center_x {
                                            android_bridge::haptic(HapticKind::Tick);
                                        }
                                    }
                                    if snap_cy {
                                        ny = cy_target;
                                        if !de.snapped_center_y {
                                            android_bridge::haptic(HapticKind::Tick);
                                        }
                                    }
                                    de.snapped_center_x = snap_cx;
                                    de.snapped_center_y = snap_cy;
                                    if let Some(w) = self.mobile_ui.layout.widget_mut(&de.widget_id) {
                                        w.placement_mut(portrait).set_from_top_left(
                                            bounds,
                                            [nx, ny],
                                            [de.start_rect.width(), de.start_rect.height()],
                                        );
                                    }
                                }
                                EditDragKind::Scale => {
                                    let d = (delta.x + delta.y) * 0.005;
                                    let next = (de.start_scale + d).clamp(0.70, 1.50);
                                    if let Some(w) = self.mobile_ui.layout.widget_mut(&de.widget_id) {
                                        w.placement_mut(portrait).scale = (next * 20.0).round() / 20.0;
                                    }
                                }
                                EditDragKind::JoystickTouchPad => {
                                    let d = (delta.x - delta.y) * 0.5;
                                    if let Some(w) = self.mobile_ui.layout.widget_mut(&de.widget_id) {
                                        if let WidgetKind::Joystick { touch_pad, .. } = &mut w.kind {
                                            *touch_pad = (de.start_param + d).clamp(16.0, 120.0).round();
                                        }
                                    }
                                }
                            }
                        }
                        self.mobile_ui.drag_edit = Some(de);
                    } else {
                        self.mobile_ui.layout.save_to_disk();
                    }
                }
            });

        // 2. Top Customizer Action Bar (positioned cleanly below the top-row widgets
        //    so users can freely grab and move Top Bar / Tools Bar / Play Pill!).
        let top_y = screen.min.y + insets[1].max(6.0) + if portrait { 94.0 } else { 48.0 };
        egui::Area::new(egui::Id::new("mobile_customizer_topbar"))
            .order(egui::Order::Tooltip)
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0, top_y))
            .show(ctx, |ui| {
                glass_frame(Margin::symmetric(8, 5), 16, 0.96).show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(5.0, 4.0);
                        let chip = |ui: &mut egui::Ui, lbl: &str, fill: Color32| {
                            ui.add(
                                egui::Button::new(RichText::new(lbl).size(11.5).color(Color32::WHITE).strong())
                                    .fill(fill)
                                    .corner_radius(10.0),
                            )
                            .clicked()
                        };
                        let neutral = Color32::from_rgba_unmultiplied(255, 255, 255, 20);
                        if chip(ui, "+ Bar", neutral) {
                            android_bridge::haptic(HapticKind::Click);
                            let id = self.mobile_ui.layout.next_custom_id("bar");
                            self.mobile_ui.layout.widgets.push(rustudio_core::mobile_layout::HudWidget {
                                id: id.clone(),
                                name: "Custom Bar".into(),
                                kind: WidgetKind::Bar {
                                    horizontal_landscape: true,
                                    horizontal_portrait: true,
                                    show_labels_portrait: false,
                                    only_when_selected: false,
                                    items: vec![
                                        MenuItem::Action { action: MobileAction::Duplicate },
                                        MenuItem::Action { action: MobileAction::CycleSnapStep },
                                        MenuItem::Action { action: MobileAction::ToggleGrid },
                                    ],
                                },
                                landscape: WidgetPlacement::new(rustudio_core::mobile_layout::AnchorH::Center, rustudio_core::mobile_layout::AnchorV::Center, 0.0, 0.0),
                                portrait: WidgetPlacement::new(rustudio_core::mobile_layout::AnchorH::Center, rustudio_core::mobile_layout::AnchorV::Center, 0.0, 0.0),
                                opacity: 0.88,
                                removable: true,
                            });
                            self.mobile_ui.layout.sanitize();
                            self.mobile_ui.layout.save_to_disk();
                            self.mobile_ui.selected_widget_id = Some(id.clone());
                            self.mobile_ui.editing_items_widget_id = Some(id);
                        }
                        if chip(ui, "+ Dropdown", neutral) {
                            android_bridge::haptic(HapticKind::Click);
                            let id = self.mobile_ui.layout.next_custom_id("ddbar");
                            let dd_id = format!("dd_{id}");
                            self.mobile_ui.layout.widgets.push(rustudio_core::mobile_layout::HudWidget {
                                id: id.clone(),
                                name: "Dropdown".into(),
                                kind: WidgetKind::Bar {
                                    horizontal_landscape: true,
                                    horizontal_portrait: true,
                                    show_labels_portrait: false,
                                    only_when_selected: false,
                                    items: vec![MenuItem::Dropdown {
                                        id: dd_id.clone(),
                                        label: "Quick".into(),
                                        icon: "sparkles".into(),
                                        items: vec![
                                            MobileAction::Insert,
                                            MobileAction::Duplicate,
                                            MobileAction::Group,
                                            MobileAction::ToggleGrid,
                                        ],
                                    }],
                                },
                                landscape: WidgetPlacement::new(rustudio_core::mobile_layout::AnchorH::Center, rustudio_core::mobile_layout::AnchorV::Center, 0.0, 0.0),
                                portrait: WidgetPlacement::new(rustudio_core::mobile_layout::AnchorH::Center, rustudio_core::mobile_layout::AnchorV::Center, 0.0, 0.0),
                                opacity: 0.88,
                                removable: true,
                            });
                            self.mobile_ui.layout.sanitize();
                            self.mobile_ui.layout.save_to_disk();
                            self.mobile_ui.selected_widget_id = Some(id.clone());
                            self.mobile_ui.editing_items_widget_id = Some(id);
                            self.mobile_ui.editing_dropdown_id = Some(dd_id);
                        }
                        if chip(ui, "Presets", neutral) {
                            android_bridge::haptic(HapticKind::Tick);
                            self.mobile_ui.show_presets_modal = true;
                        }
                        if chip(ui, "Share / Import", Color32::from_rgb(76, 86, 175)) {
                            android_bridge::haptic(HapticKind::Tick);
                            self.mobile_ui.show_share_modal = true;
                            self.mobile_ui.share_status = None;
                        }
                        if chip(ui, "Reset", Color32::from_rgba_unmultiplied(190, 66, 62, 180)) {
                            android_bridge::haptic(HapticKind::Heavy);
                            self.mobile_ui.layout_undo = Some(self.mobile_ui.layout.clone());
                            self.mobile_ui.layout = MobileLayoutConfig::default_ergonomic();
                            self.mobile_ui.layout.save_to_disk();
                        }
                        if chip(ui, "Done", Color32::from_rgb(38, 148, 86)) {
                            android_bridge::haptic(HapticKind::Click);
                            self.mobile_ui.customize_mode = false;
                            self.mobile_ui.selected_widget_id = None;
                            self.mobile_ui.drag_edit = None;
                            self.mobile_ui.layout.save_to_disk();
                        }
                    });
                });
            });

        // 3. Selected Widget Inspector Strip (bottom center, compact).
        if let Some(sel_id) = self.mobile_ui.selected_widget_id.clone() {
            if let Some(w_clone) = self.mobile_ui.layout.widget(&sel_id).cloned() {
                let bottom_y = insets[3].max(8.0);
                egui::Area::new(egui::Id::new("mobile_customizer_inspector"))
                    .order(egui::Order::Tooltip)
                    .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -bottom_y))
                    .show(ctx, |ui| {
                        glass_frame(Margin::symmetric(10, 6), 16, 0.96).show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                                let pl = w_clone.placement(portrait);
                                ui.label(RichText::new(&w_clone.name).size(12.0).strong().color(Color32::from_rgb(125, 211, 252)));
                                ui.label(RichText::new(format!("{:.0}%", pl.scale * 100.0)).size(11.0).color(theme::TEXT_DIM));

                                if matches!(w_clone.kind, WidgetKind::Bar { .. }) {
                                    if ui.small_button("Edit Items").clicked() {
                                        android_bridge::haptic(HapticKind::Tick);
                                        self.mobile_ui.editing_items_widget_id = Some(sel_id.clone());
                                        self.mobile_ui.editing_dropdown_id = None;
                                    }
                                    if ui.small_button("H / V").clicked() {
                                        android_bridge::haptic(HapticKind::Tick);
                                        if let Some(w) = self.mobile_ui.layout.widget_mut(&sel_id) {
                                            if let WidgetKind::Bar { horizontal_landscape, horizontal_portrait, .. } = &mut w.kind {
                                                if portrait {
                                                    *horizontal_portrait = !*horizontal_portrait;
                                                } else {
                                                    *horizontal_landscape = !*horizontal_landscape;
                                                }
                                            }
                                            self.mobile_ui.layout.save_to_disk();
                                        }
                                    }
                                }

                                if let WidgetKind::Joystick { dynamic, touch_pad, .. } = w_clone.kind {
                                    if ui.small_button(if dynamic { "Dynamic: ON" } else { "Dynamic: OFF" }).clicked() {
                                        android_bridge::haptic(HapticKind::Tick);
                                        if let Some(w) = self.mobile_ui.layout.widget_mut(&sel_id) {
                                            if let WidgetKind::Joystick { dynamic: d, .. } = &mut w.kind {
                                                *d = !*d;
                                            }
                                            self.mobile_ui.layout.save_to_disk();
                                        }
                                    }
                                    ui.label(RichText::new(format!("Pad +{:.0}dp", touch_pad)).size(11.0).weak());
                                }

                                if let WidgetKind::AltitudePad { horizontal, .. } = w_clone.kind {
                                    if ui.small_button(if horizontal { "Layout: Row" } else { "Layout: Col" }).clicked() {
                                        android_bridge::haptic(HapticKind::Tick);
                                        if let Some(w) = self.mobile_ui.layout.widget_mut(&sel_id) {
                                            if let WidgetKind::AltitudePad { horizontal: h, .. } = &mut w.kind {
                                                *h = !*h;
                                            }
                                            self.mobile_ui.layout.save_to_disk();
                                        }
                                    }
                                }

                                if ui.small_button(if pl.visible { "Hide" } else { "Show" }).clicked() {
                                    android_bridge::haptic(HapticKind::Tick);
                                    if let Some(w) = self.mobile_ui.layout.widget_mut(&sel_id) {
                                        w.placement_mut(portrait).visible = !pl.visible;
                                        self.mobile_ui.layout.sanitize();
                                        self.mobile_ui.layout.save_to_disk();
                                    }
                                }

                                if ui.small_button(format!("Alpha {:.0}%", w_clone.opacity * 100.0)).clicked() {
                                    android_bridge::haptic(HapticKind::Tick);
                                    if let Some(w) = self.mobile_ui.layout.widget_mut(&sel_id) {
                                        w.opacity = if w.opacity > 0.85 {
                                            0.55
                                        } else if w.opacity > 0.65 {
                                            0.95
                                        } else {
                                            0.75
                                        };
                                        self.mobile_ui.layout.save_to_disk();
                                    }
                                }

                                if w_clone.removable && ui.small_button(RichText::new("Delete").color(Color32::from_rgb(245, 110, 105))).clicked() {
                                    android_bridge::haptic(HapticKind::Heavy);
                                    self.mobile_ui.layout.widgets.retain(|w| w.id != sel_id);
                                    self.mobile_ui.selected_widget_id = None;
                                    self.mobile_ui.layout.save_to_disk();
                                }
                            });
                        });
                    });
            }
        }
    }

    fn mobile_items_editor_modal(&mut self, ctx: &egui::Context, screen: Rect, insets: [f32; 4]) {
        let Some(wid) = self.mobile_ui.editing_items_widget_id.clone() else {
            return;
        };
        let modal_w = (screen.width() - insets[0] - insets[2] - 24.0).clamp(280.0, 440.0);
        let modal_h = (screen.height() - insets[1] - insets[3] - 48.0).clamp(260.0, 500.0);
        let mut close = false;
        let mut changed = false;

        egui::Area::new(egui::Id::new("mobile_items_editor_modal"))
            .order(egui::Order::Tooltip)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                glass_frame(Margin::same(12), 16, 0.98).show(ui, |ui| {
                    ui.set_min_size(Vec2::new(modal_w - 24.0, modal_h - 24.0));
                    ui.set_max_size(Vec2::new(modal_w - 24.0, modal_h - 24.0));

                    let Some(w) = self.mobile_ui.layout.widget_mut(&wid) else {
                        close = true;
                        return;
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Edit Menu:").size(13.5).strong());
                        ui.add(egui::TextEdit::singleline(&mut w.name).desired_width(140.0));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icon_pill(ui, "x", 24.0, false, theme::TEXT, "Close").clicked() {
                                close = true;
                            }
                            if ui.button("Done").clicked() {
                                close = true;
                            }
                        });
                    });
                    ui.separator();

                    let WidgetKind::Bar { items, .. } = &mut w.kind else {
                        close = true;
                        return;
                    };

                    // If editing a specific dropdown inside this bar, show its inner action editor!
                    if let Some(dd_id) = self.mobile_ui.editing_dropdown_id.clone() {
                        if let Some(MenuItem::Dropdown { label, icon, items: ditems, .. }) = items
                            .iter_mut()
                            .find(|it| matches!(it, MenuItem::Dropdown { id, .. } if *id == dd_id))
                        {
                            ui.horizontal(|ui| {
                                if ui.small_button("< Back to Bar").clicked() {
                                    self.mobile_ui.editing_dropdown_id = None;
                                }
                                ui.label(RichText::new("Dropdown:").strong());
                                if ui.add(egui::TextEdit::singleline(label).desired_width(110.0)).changed() {
                                    changed = true;
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Icon:").small().weak());
                                for &ic in ALLOWED_CUSTOM_ICONS.iter().take(10) {
                                    if icon_pill(ui, ic, 24.0, icon == ic, theme::TEXT, ic).clicked() {
                                        *icon = ic.to_string();
                                        changed = true;
                                    }
                                }
                            });
                            ui.separator();
                            egui::ScrollArea::vertical().max_height(modal_h - 170.0).show(ui, |ui| {
                                ui.label(RichText::new("Dropdown Items:").size(12.0).strong());
                                let mut move_up = None;
                                let mut move_dn = None;
                                let mut rem = None;
                                for (idx, act) in ditems.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        ui.label(act.label());
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if icon_pill(ui, "x", 22.0, false, Color32::from_rgb(245, 104, 98), "Remove").clicked() { rem = Some(idx); }
                                            if idx + 1 < ditems.len() && icon_pill(ui, "chevron-down", 22.0, false, theme::TEXT, "Move Down").clicked() { move_dn = Some(idx); }
                                            if idx > 0 && icon_pill(ui, "chevron-up", 22.0, false, theme::TEXT, "Move Up").clicked() { move_up = Some(idx); }
                                        });
                                    });
                                }
                                if let Some(i) = move_up { ditems.swap(i, i - 1); changed = true; }
                                if let Some(i) = move_dn { ditems.swap(i, i + 1); changed = true; }
                                if let Some(i) = rem { ditems.remove(i); changed = true; }

                                ui.separator();
                                ui.label(RichText::new("Tap to Add Action:").size(12.0).strong());
                                ui.horizontal_wrapped(|ui| {
                                    for &act in MobileAction::ALL {
                                        if ui.small_button(format!("+ {}", act.label())).clicked() {
                                            if !ditems.contains(&act) {
                                                ditems.push(act);
                                                changed = true;
                                                android_bridge::haptic(HapticKind::Tick);
                                            }
                                        }
                                    }
                                });
                            });
                            if changed {
                                self.mobile_ui.layout.sanitize();
                                self.mobile_ui.layout.save_to_disk();
                            }
                            return;
                        } else {
                            self.mobile_ui.editing_dropdown_id = None;
                        }
                    }

                    // Main bar items list + Add Action / New Dropdown / Separator.
                    egui::ScrollArea::vertical().max_height(modal_h - 110.0).show(ui, |ui| {
                        ui.label(RichText::new("Current Items (reorder or remove):").size(12.0).strong());
                        let mut move_up = None;
                        let mut move_dn = None;
                        let mut rem = None;
                        let mut open_dd = None;
                        for (idx, it) in items.iter().enumerate() {
                            ui.horizontal(|ui| {
                                match it {
                                    MenuItem::Action { action } => {
                                        ui.label(format!("• {}", action.label()));
                                    }
                                    MenuItem::Dropdown { id, label, items: d, .. } => {
                                        ui.label(RichText::new(format!("Dropdown: {} ({} items)", label, d.len())).color(Color32::from_rgb(125, 211, 252)));
                                        if ui.small_button("Edit").clicked() {
                                            open_dd = Some(id.clone());
                                        }
                                    }
                                    MenuItem::Separator => {
                                        ui.weak("--- Separator ---");
                                    }
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if icon_pill(ui, "x", 22.0, false, Color32::from_rgb(245, 104, 98), "Remove").clicked() { rem = Some(idx); }
                                    if idx + 1 < items.len() && icon_pill(ui, "chevron-down", 22.0, false, theme::TEXT, "Move Down").clicked() { move_dn = Some(idx); }
                                    if idx > 0 && icon_pill(ui, "chevron-up", 22.0, false, theme::TEXT, "Move Up").clicked() { move_up = Some(idx); }
                                });
                            });
                        }
                        if let Some(i) = move_up { items.swap(i, i - 1); changed = true; }
                        if let Some(i) = move_dn { items.swap(i, i + 1); changed = true; }
                        if let Some(i) = rem { items.remove(i); changed = true; }
                        if let Some(id) = open_dd { self.mobile_ui.editing_dropdown_id = Some(id); }

                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button("+ New Dropdown").clicked() {
                                let dd_id = format!("dd_{}", items.len() + 1);
                                items.push(MenuItem::Dropdown {
                                    id: dd_id.clone(),
                                    label: "Menu".into(),
                                    icon: "layout-grid".into(),
                                    items: vec![MobileAction::Duplicate, MobileAction::Group],
                                });
                                self.mobile_ui.editing_dropdown_id = Some(dd_id);
                                changed = true;
                                android_bridge::haptic(HapticKind::Click);
                            }
                            if ui.button("+ Separator").clicked() {
                                items.push(MenuItem::Separator);
                                changed = true;
                                android_bridge::haptic(HapticKind::Tick);
                            }
                        });

                        ui.add_space(6.0);
                        ui.label(RichText::new("Add Action:").size(12.0).strong());
                        let cats = ["Tools", "Edit", "Panels", "Camera", "Studio"];
                        ui.horizontal_wrapped(|ui| {
                            for (ci, c) in cats.iter().enumerate() {
                                if ui.selectable_label(self.mobile_ui.add_action_category == ci, *c).clicked() {
                                    self.mobile_ui.add_action_category = ci;
                                }
                            }
                        });
                        let active_cat = cats[self.mobile_ui.add_action_category.min(cats.len() - 1)];
                        ui.horizontal_wrapped(|ui| {
                            for &act in MobileAction::ALL.iter().filter(|a| a.category() == active_cat) {
                                if ui.small_button(format!("+ {}", act.label())).clicked() {
                                    items.push(MenuItem::Action { action: act });
                                    changed = true;
                                    android_bridge::haptic(HapticKind::Tick);
                                }
                            }
                        });
                    });
                });
            });

        if changed {
            self.mobile_ui.layout.sanitize();
            self.mobile_ui.layout.save_to_disk();
        }
        if close {
            self.mobile_ui.editing_items_widget_id = None;
            self.mobile_ui.editing_dropdown_id = None;
        }
    }

    fn mobile_presets_modal(&mut self, ctx: &egui::Context, screen: Rect, insets: [f32; 4]) {
        let w = (screen.width() - insets[0] - insets[2] - 32.0).clamp(260.0, 380.0);
        let mut close = false;
        egui::Area::new(egui::Id::new("mobile_presets_modal"))
            .order(egui::Order::Tooltip)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                glass_frame(Margin::same(12), 16, 0.98).show(ui, |ui| {
                    ui.set_width(w - 24.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Starter Layout Presets").size(14.0).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icon_pill(ui, "x", 26.0, false, theme::TEXT, "Close").clicked() {
                                close = true;
                            }
                        });
                    });
                    ui.separator();
                    for &preset in LayoutPreset::ALL {
                        let btn = egui::Button::new(
                            RichText::new(format!("{}\n{}", preset.name(), preset.description())).size(12.0).color(theme::TEXT),
                        )
                        .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 12))
                        .corner_radius(10.0);
                        if ui.add_sized([w - 28.0, 48.0], btn).clicked() {
                            android_bridge::haptic(HapticKind::Click);
                            self.mobile_ui.layout_undo = Some(self.mobile_ui.layout.clone());
                            self.mobile_ui.layout = preset.build();
                            self.mobile_ui.layout.save_to_disk();
                            close = true;
                        }
                        ui.add_space(4.0);
                    }
                });
            });
        if close {
            self.mobile_ui.show_presets_modal = false;
        }
    }

    fn mobile_share_modal(&mut self, ctx: &egui::Context, screen: Rect, insets: [f32; 4]) {
        let w = (screen.width() - insets[0] - insets[2] - 24.0).clamp(280.0, 440.0);
        let max_h = (screen.height() - insets[1] - insets[3] - 48.0).clamp(280.0, 480.0);
        let mut close = false;

        egui::Area::new(egui::Id::new("mobile_share_modal"))
            .order(egui::Order::Tooltip)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                glass_frame(Margin::same(12), 16, 0.98).show(ui, |ui| {
                    ui.set_width(w - 24.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Export & Safe Import Layout").size(14.0).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icon_pill(ui, "x", 26.0, false, theme::TEXT, "Close").clicked() {
                                close = true;
                            }
                        });
                    });
                    ui.separator();

                    egui::ScrollArea::vertical().max_height(max_h - 60.0).show(ui, |ui| {
                        // Export section
                        ui.label(RichText::new("Export & Share").size(12.5).strong().color(Color32::from_rgb(125, 211, 252)));
                        ui.horizontal(|ui| {
                            ui.label("Name:");
                            ui.add(egui::TextEdit::singleline(&mut self.mobile_ui.layout.name).desired_width(150.0));
                        });
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Copy Share Code").clicked() {
                                match self.mobile_ui.layout.encode_share_code() {
                                    Ok(code) => {
                                        ctx.copy_text(code.clone());
                                        android_bridge::clipboard_set(&code);
                                        android_bridge::haptic(HapticKind::Double);
                                        self.mobile_ui.share_status = Some(format!("Copied RSTUI1 share code ({} chars)!", code.len()));
                                    }
                                    Err(e) => self.mobile_ui.share_status = Some(e),
                                }
                            }
                            if ui.button("Share…").clicked() {
                                match self.mobile_ui.layout.encode_share_code() {
                                    Ok(code) => {
                                        let shared = android_bridge::share_text(&self.mobile_ui.layout.name, &code);
                                        ctx.copy_text(code.clone());
                                        android_bridge::clipboard_set(&code);
                                        android_bridge::haptic(HapticKind::Double);
                                        self.mobile_ui.share_status = Some(if shared {
                                            "Opened system Share Sheet & copied code!".into()
                                        } else {
                                            "Copied RSTUI1 share code to clipboard!".into()
                                        });
                                    }
                                    Err(e) => self.mobile_ui.share_status = Some(e),
                                }
                            }
                            if ui.button("Save JSON").clicked() {
                                let safe_name: String = self
                                    .mobile_ui
                                    .layout
                                    .name
                                    .chars()
                                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                                    .take(24)
                                    .collect();
                                let out = rustudio_core::paths::config()
                                    .join("rustudio")
                                    .join(format!("{safe_name}.rustudio-ui.json"));
                                if let Some(parent) = out.parent() {
                                    let _ = std::fs::create_dir_all(parent);
                                }
                                match self.mobile_ui.layout.to_json_pretty() {
                                    Ok(json) => {
                                        if std::fs::write(&out, json).is_ok() {
                                            android_bridge::haptic(HapticKind::Click);
                                            self.mobile_ui.share_status = Some(format!("Saved to {}", out.display()));
                                        } else {
                                            self.mobile_ui.share_status = Some("Failed to write JSON file.".into());
                                        }
                                    }
                                    Err(e) => self.mobile_ui.share_status = Some(e),
                                }
                            }
                        });

                        ui.add_space(6.0);
                        ui.separator();

                        // Safe Import section
                        ui.label(RichText::new("Import Someone's Layout (Safe, Pure Data)").size(12.5).strong().color(Color32::from_rgb(134, 239, 172)));
                        ui.label(RichText::new("Imports only validated UI actions & positions — zero scripts or code.").size(11.0).weak());
                        ui.add(
                            egui::TextEdit::multiline(&mut self.mobile_ui.share_import_text)
                                .desired_rows(3)
                                .desired_width(w - 32.0)
                                .hint_text("Paste RSTUI1:... share code or JSON here"),
                        );
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Paste Clipboard").clicked() {
                                if let Some(clip) = android_bridge::clipboard_get() {
                                    self.mobile_ui.share_import_text = clip;
                                    self.mobile_ui.share_preview = Some(MobileLayoutConfig::decode_import(&self.mobile_ui.share_import_text));
                                    android_bridge::haptic(HapticKind::Tick);
                                }
                            }
                            if ui.button("Preview Import").clicked() {
                                self.mobile_ui.share_preview = Some(MobileLayoutConfig::decode_import(&self.mobile_ui.share_import_text));
                                android_bridge::haptic(HapticKind::Tick);
                            }
                            if self.mobile_ui.layout_undo.is_some() && ui.button("Revert Previous").clicked() {
                                if let Some(prev) = self.mobile_ui.layout_undo.take() {
                                    self.mobile_ui.layout = prev;
                                    self.mobile_ui.layout.save_to_disk();
                                    android_bridge::haptic(HapticKind::Click);
                                    self.mobile_ui.share_status = Some("Reverted to your previous layout.".into());
                                }
                            }
                        });

                        if let Some(preview_res) = self.mobile_ui.share_preview.clone() {
                            ui.add_space(4.0);
                            match preview_res {
                                Ok(prev) => {
                                    Frame::new()
                                        .fill(Color32::from_rgba_unmultiplied(30, 68, 48, 160))
                                        .corner_radius(10.0)
                                        .inner_margin(Margin::same(8))
                                        .show(ui, |ui| {
                                            ui.label(RichText::new(format!("Verified Safe: \"{}\"", prev.layout.name)).strong().color(Color32::WHITE));
                                            ui.label(RichText::new(format!(
                                                "{} bars · {} custom dropdowns · {} actions",
                                                prev.bar_count, prev.dropdown_count, prev.action_count
                                            )).size(11.5).color(theme::TEXT));
                                            if prev.skipped_items > 0 || prev.clamped_fields > 0 {
                                                ui.label(RichText::new(format!(
                                                    "Sanitized: {} unknown items skipped, {} values clamped.",
                                                    prev.skipped_items, prev.clamped_fields
                                                )).size(11.0).color(Color32::from_rgb(253, 224, 71)));
                                            }
                                            if ui.add(
                                                egui::Button::new(RichText::new("Apply Imported Layout").color(Color32::WHITE).strong())
                                                    .fill(theme::ACCENT)
                                                    .corner_radius(8.0),
                                            ).clicked() {
                                                self.mobile_ui.layout_undo = Some(self.mobile_ui.layout.clone());
                                                self.mobile_ui.layout = prev.layout;
                                                android_bridge::set_haptics_enabled(self.mobile_ui.layout.haptics_enabled);
                                                self.mobile_ui.layout.save_to_disk();
                                                android_bridge::haptic(HapticKind::Double);
                                                self.mobile_ui.share_status = Some("Imported layout applied! (Tap Revert Previous anytime.)".into());
                                                self.mobile_ui.share_preview = None;
                                            }
                                        });
                                }
                                Err(err) => {
                                    ui.label(RichText::new(format!("Error: {err}")).color(Color32::from_rgb(248, 113, 113)).size(12.0));
                                }
                            }
                        }

                        if let Some(ref st) = self.mobile_ui.share_status {
                            ui.add_space(4.0);
                            ui.label(RichText::new(st).size(11.5).color(Color32::from_rgb(134, 239, 172)));
                        }
                    });
                });
            });
        if close {
            self.mobile_ui.show_share_modal = false;
        }
    }

    fn mobile_active_drawer(&mut self, ctx: &egui::Context, screen: Rect, insets: [f32; 4], ime_h: f32, portrait: bool) {
        let ease = ease_out_cubic(self.mobile_ui.anims.drawer);
        let Some(drawer) = self.mobile_ui.open_drawer.or(self.mobile_ui.anims.last_drawer) else {
            return;
        };
        if ease <= 0.005 {
            return;
        }

        let ime_open = ime_h > 40.0;
        let scripts_expanded = drawer == MobileDrawer::Scripts && self.mobile_ui.scripts_fullscreen;
        let drawer_rect = if portrait {
            let safe_top = screen.min.y + insets[1].max(4.0) + if scripts_expanded { 4.0 } else { 48.0 };
            let bottom = if ime_open {
                (screen.max.y - ime_h - 4.0).max(safe_top + 110.0)
            } else {
                (screen.max.y - insets[3].max(8.0) - 46.0).max(safe_top + 180.0)
            };
            let top = if scripts_expanded {
                safe_top
            } else {
                let h = ((screen.height() - ime_h) * 0.44).clamp(160.0, 420.0);
                (bottom - h).max(safe_top)
            };
            Rect::from_min_max(
                Pos2::new(screen.min.x + insets[0].max(6.0), top),
                Pos2::new(screen.max.x - insets[2].max(6.0), bottom),
            )
        } else {
            let avail_w = (screen.width() - insets[0].max(6.0) - insets[2].max(6.0)).max(240.0);
            let w = if scripts_expanded {
                avail_w
            } else {
                (screen.width() * 0.38).clamp(250.0, 360.0)
            };
            let top = screen.min.y + insets[1].max(4.0) + if scripts_expanded { 2.0 } else { 46.0 };
            let bottom = if ime_open {
                (screen.max.y - ime_h - 4.0).max(top + 84.0)
            } else {
                (screen.max.y - insets[3].max(8.0)).max(top + 160.0)
            };
            Rect::from_min_max(
                Pos2::new(screen.max.x - insets[2].max(6.0) - w, top),
                Pos2::new(screen.max.x - insets[2].max(6.0), bottom),
            )
        };
        let slide_off = if portrait {
            Vec2::new(0.0, (1.0 - ease) * (drawer_rect.height() * 0.45 + 32.0))
        } else {
            Vec2::new((1.0 - ease) * (drawer_rect.width() * 0.45 + 32.0), 0.0)
        };

        // Keep LayerId/Order stable across IME open/close so TextEdits inside the
        // drawer never lose focus when the Android keyboard animates in or out.
        let area_pos = drawer_rect.min + slide_off;
        egui::Area::new(egui::Id::new("mobile_drawer_sheet"))
            .order(if scripts_expanded { egui::Order::Foreground } else { egui::Order::Middle })
            .fixed_pos(area_pos)
            .default_size(drawer_rect.size())
            .interactable(self.mobile_ui.open_drawer.is_some())
            .show(ctx, |ui| {
                ui.multiply_opacity(ease.powf(0.75));
                ui.scope_builder(
                    egui::UiBuilder::new().max_rect(Rect::from_min_size(area_pos, drawer_rect.size())),
                    |ui| {
                        ui.set_min_size(drawer_rect.size());
                        ui.set_max_size(drawer_rect.size());
                        Frame::new()
                            .fill(Color32::from_rgba_unmultiplied(24, 27, 34, 245))
                            .stroke(glass_border())
                            .corner_radius(CornerRadius::same(14))
                            .inner_margin(Margin::same(8))
                            .show(ui, |ui| {
                                let inner = drawer_rect.size() - Vec2::splat(16.0);
                                ui.set_width(inner.x.max(120.0));
                                ui.set_min_height(inner.y.max(80.0));
                                ui.set_max_height(inner.y.max(80.0));

                        ui.horizontal(|ui| {
                            ui.label(RichText::new(drawer.title()).size(13.5).strong().color(theme::TEXT));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if icon_pill(ui, "x", 26.0, false, theme::TEXT, "Close").clicked() {
                                    self.mobile_ui.open_drawer = None;
                                }
                                if drawer == MobileDrawer::Scripts {
                                    let icon = if self.mobile_ui.scripts_fullscreen { "minimize" } else { "maximize" };
                                    let tip = if self.mobile_ui.scripts_fullscreen { "Restore Size" } else { "Fullscreen" };
                                    if icon_pill(ui, icon, 26.0, self.mobile_ui.scripts_fullscreen, theme::TEXT, tip).clicked() {
                                        android_bridge::haptic(HapticKind::Tick);
                                        self.mobile_ui.scripts_fullscreen = !self.mobile_ui.scripts_fullscreen;
                                    }
                                }
                                if drawer == MobileDrawer::Output {
                                    let has_sel = self.output_view.has_selection();
                                    let copy_tip = if has_sel { "Copy Selection" } else { "Copy All Output" };
                                    if icon_pill(ui, "copy", 26.0, has_sel, theme::TEXT, copy_tip).clicked() {
                                        let text = self
                                            .output_view
                                            .selected_text(&self.game.log)
                                            .unwrap_or_else(|| {
                                                self.game
                                                    .log
                                                    .iter()
                                                    .map(|l| l.text.as_str())
                                                    .collect::<Vec<_>>()
                                                    .join("\n")
                                            });
                                        if !text.is_empty() {
                                            android_bridge::haptic(HapticKind::Click);
                                            android_bridge::clipboard_set(&text);
                                            ctx.copy_text(text);
                                            self.info(if has_sel { "Copied selection" } else { "Copied output" });
                                        }
                                    }
                                    let sel_tip = if self.output_view.touch_select {
                                        "Text Select Mode (On — drag to highlight)"
                                    } else {
                                        "Text Select Mode (Off — drag to scroll)"
                                    };
                                    if icon_pill(
                                        ui,
                                        "cursor-text",
                                        26.0,
                                        self.output_view.touch_select,
                                        theme::TEXT,
                                        sel_tip,
                                    )
                                    .clicked()
                                    {
                                        android_bridge::haptic(HapticKind::Tick);
                                        self.output_view.touch_select = !self.output_view.touch_select;
                                    }
                                }
                                if matches!(
                                    drawer,
                                    MobileDrawer::Scripts
                                        | MobileDrawer::Output
                                        | MobileDrawer::Properties
                                        | MobileDrawer::Explorer
                                ) {
                                    if icon_pill(ui, "keyboard", 26.0, false, theme::TEXT, "Show Keyboard").clicked() {
                                        android_bridge::show_keyboard_now();
                                    }
                                }
                                if drawer == MobileDrawer::Plugins {
                                    let manage_btn = egui::Button::new(
                                        RichText::new("Manage…").size(11.5).color(Color32::WHITE).strong(),
                                    )
                                    .fill(theme::ACCENT)
                                    .corner_radius(8.0);
                                    if ui.add_sized([68.0, 24.0], manage_btn).clicked() {
                                        android_bridge::haptic(HapticKind::Tick);
                                        self.ui_action(ctx, "manage_plugins");
                                    }
                                }
                            });
                        });
                        ui.separator();

                        let body_rect = ui.available_rect_before_wrap();
                        ui.scope_builder(egui::UiBuilder::new().max_rect(body_rect), |ui| {
                            ui.set_clip_rect(body_rect);
                            match drawer {
                                MobileDrawer::Explorer => self.explorer_ui(ui),
                                MobileDrawer::Properties => self.properties_ui(ui),
                                MobileDrawer::Output => {
                                    let cmd_h = 34.0;
                                    let out_h = (ui.available_height() - cmd_h - 6.0).max(60.0);
                                    ui.allocate_ui(Vec2::new(ui.available_width(), out_h), |ui| {
                                        self.output_ui(ui);
                                    });
                                    ui.separator();
                                    ui.horizontal(|ui| {
                                        let te = ui.add_sized(
                                            [ui.available_width() - 48.0, 26.0],
                                            egui::TextEdit::singleline(&mut self.mobile_ui.cmd_input)
                                                .hint_text("Run Luau command…"),
                                        );
                                        let submit = (te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                                            || ui.button("Run").clicked();
                                        if submit {
                                            let code = std::mem::take(&mut self.mobile_ui.cmd_input);
                                            self.run_command_bar_luau(&code);
                                        }
                                    });
                                }
                                MobileDrawer::Toolbox => self.toolbox_ui(ui),
                                MobileDrawer::Terrain => self.terrain_editor_ui(ui),
                                MobileDrawer::Scripts => self.mobile_scripts_body(ui),
                                MobileDrawer::Plugins => self.mobile_plugins_body(ctx, ui),
                            }
                        });
                    });
                });
            });
    }

    fn mobile_plugins_body(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let mut pending_action: Option<&str> = None;
        let mut pending_click: Option<Ref> = None;
        let mut pending_close_widget: Option<u32> = None;
        let mut deactivate_active = false;

        // Top quick-action bar: Manage Plugins, Save Local, Publish.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
            let pill = |ui: &mut egui::Ui, label: &str, primary: bool| -> bool {
                let btn = egui::Button::new(
                    RichText::new(label)
                        .size(11.5)
                        .color(if primary { Color32::WHITE } else { theme::TEXT })
                        .strong(),
                )
                .fill(if primary {
                    theme::ACCENT
                } else {
                    Color32::from_rgba_unmultiplied(255, 255, 255, 14)
                })
                .corner_radius(8.0);
                ui.add(btn).clicked()
            };
            if pill(ui, "Manage Plugins", true) {
                pending_action = Some("manage_plugins");
            }
            if pill(ui, "Save Local", false) {
                pending_action = Some("save_local_plugin");
            }
            if pill(ui, "Publish", false) {
                pending_action = Some("publish_plugin");
            }
        });

        if let Some(_active_id) = self.plugins.active_plugin() {
            ui.add_space(4.0);
            Frame::new()
                .fill(theme::ACCENT.gamma_multiply(0.22))
                .stroke(Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.65)))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Plugin tool active").size(11.5).color(Color32::WHITE).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Deactivate").clicked() {
                                deactivate_active = true;
                            }
                        });
                    });
                });
        }

        let active_widgets = self.active_plugin_widget_slots();
        let groups = self.visible_plugin_groups();
        let installed_count = self.plugin_store.store.list().len();

        ui.add_space(4.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // Open plugin DockWidgetPluginGui windows list (quick close).
            if !active_widgets.is_empty() {
                ui.label(RichText::new("OPEN PLUGIN PANELS").size(10.5).color(theme::TEXT_DIM).strong());
                ui.add_space(2.0);
                for (slot_idx, title, _) in &active_widgets {
                    Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 10))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(title).size(12.0).color(theme::TEXT));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if icon_pill(ui, "x", 22.0, false, theme::TEXT_DIM, "Close Panel").clicked() {
                                        pending_close_widget = Some(*slot_idx);
                                    }
                                });
                            });
                        });
                    ui.add_space(3.0);
                }
                ui.separator();
            }

            if groups.is_empty() {
                ui.add_space(12.0);
                ui.vertical_centered(|ui| {
                    let icon_rect = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover()).0;
                    rustudio_engine::ti::paint(ui.painter(), icon_rect, "puzzle", theme::TEXT_DIM);
                    ui.add_space(6.0);
                    let msg = if installed_count > 0 {
                        format!("{installed_count} plugin(s) installed, no active toolbar buttons.")
                    } else {
                        "No plugin toolbars loaded yet.".into()
                    };
                    ui.label(RichText::new(msg).size(12.5).color(theme::TEXT).strong());
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Install, enable, or browse Creator Store & built-in plugins in Plugin Management.")
                            .size(11.5)
                            .color(theme::TEXT_DIM),
                    );
                    ui.add_space(8.0);
                    let open_btn = egui::Button::new(
                        RichText::new("Open Plugin Management").size(12.5).color(Color32::WHITE).strong(),
                    )
                    .fill(theme::ACCENT)
                    .corner_radius(9.0);
                    if ui.add_sized([196.0, 34.0], open_btn).clicked() {
                        pending_action = Some("manage_plugins");
                    }
                });
                return;
            }

            let hidden = self.viewport_hidden();
            let avail_w = ui.available_width().max(180.0);
            let cols = ((avail_w / 82.0).floor() as usize).clamp(2, 6);
            let tile_w = ((avail_w - (cols.saturating_sub(1) as f32) * 6.0) / cols as f32).clamp(64.0, 112.0);
            let tile_h = 62.0;

            for g in &groups {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&g.name).size(12.0).color(theme::TEXT).strong());
                    if !g.plugin_name.is_empty() && g.plugin_name != g.name {
                        ui.label(RichText::new(&g.plugin_name).size(10.5).color(theme::TEXT_DIM));
                    }
                });
                ui.add_space(3.0);

                for row in g.buttons.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                        for b in row {
                            let usable = b.enabled && (!hidden || b.clickable_when_viewport_hidden);
                            let (rect, resp) = ui.allocate_exact_size(
                                Vec2::new(tile_w, tile_h),
                                if usable { Sense::click() } else { Sense::hover() },
                            );
                            let bg = if b.active {
                                theme::ACCENT.gamma_multiply(0.35)
                            } else if usable && resp.hovered() {
                                Color32::from_rgba_unmultiplied(255, 255, 255, 22)
                            } else {
                                Color32::from_rgba_unmultiplied(255, 255, 255, 11)
                            };
                            let stroke = if b.active {
                                Stroke::new(1.5, theme::ACCENT)
                            } else {
                                Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 18))
                            };
                            let painter = ui.painter();
                            painter.rect_filled(rect, CornerRadius::same(10), bg);
                            painter.rect_stroke(rect, CornerRadius::same(10), stroke, egui::StrokeKind::Inside);

                            let dim = |c: Color32| if usable { c } else { c.gamma_multiply(0.42) };
                            let icon_box = Rect::from_center_size(
                                Pos2::new(rect.center().x, rect.min.y + 20.0),
                                Vec2::splat(28.0),
                            );
                            self.paint_plugin_icon(ctx, painter, icon_box, &b.icon, dim(Color32::WHITE), dim(theme::TEXT));

                            let mut label = b.label.trim().to_string();
                            if label.is_empty() {
                                label = b.id.clone();
                            }
                            if label.chars().count() > 13 {
                                label = label.chars().take(12).collect::<String>() + "…";
                            }
                            painter.text(
                                Pos2::new(rect.center().x, rect.max.y - 12.0),
                                Align2::CENTER_CENTER,
                                label,
                                egui::FontId::proportional(10.5),
                                dim(if b.active { Color32::WHITE } else { theme::TEXT }),
                            );

                            let tip = if b.tooltip.trim().is_empty() {
                                b.label.as_str()
                            } else {
                                b.tooltip.as_str()
                            };
                            let resp = if !tip.is_empty() { resp.on_hover_text(tip) } else { resp };
                            if usable && resp.clicked() {
                                pending_click = Some(b.r);
                            }
                        }
                    });
                    ui.add_space(6.0);
                }
                ui.add_space(4.0);
            }
        });

        if deactivate_active {
            android_bridge::haptic(HapticKind::Tick);
            if let Some(id) = self.plugins.active_plugin() {
                self.plugins.trigger(crate::plugin_host::Trigger::Deactivate(id));
            }
        }
        if let Some(slot_idx) = pending_close_widget {
            android_bridge::haptic(HapticKind::Tick);
            self.plugin_widget_close(slot_idx);
        }
        if let Some(r) = pending_click {
            android_bridge::haptic(HapticKind::Tick);
            self.plugin_fire(r, "Click");
        }
        if let Some(act) = pending_action {
            android_bridge::haptic(HapticKind::Tick);
            self.ui_action(ctx, act);
        }
    }

    /// Renders active plugin `DockWidgetPluginGui` and native plugin widgets as
    /// touch-friendly, screen-constrained floating windows while Mobile UI is active.
    pub fn mobile_plugin_widgets_ui(&mut self, ctx: &egui::Context) {
        let screen = ctx.content_rect();
        let insets = crate::android_bridge::safe_insets_dp(ctx.pixels_per_point());
        let safe = Rect::from_min_max(
            Pos2::new(screen.min.x + insets[0].max(6.0), screen.min.y + insets[1].max(6.0) + 42.0),
            Pos2::new(
                (screen.max.x - insets[2].max(6.0)).max(screen.min.x + 220.0),
                (screen.max.y - insets[3].max(8.0)).max(screen.min.y + 200.0),
            ),
        );
        let active = self.active_plugin_widget_slots();
        let mut still_open = std::collections::HashSet::new();
        let mut to_close = Vec::new();
        let max_w = (safe.width() - 8.0).max(200.0);
        let max_h = (safe.height() - 8.0).max(160.0);

        for (slot_idx, title, pref) in active {
            let mut open = true;
            let def_w = pref[0].max(220.0).min(max_w);
            let def_h = pref[1].max(160.0).min(max_h);
            egui::Window::new(title)
                .id(egui::Id::new(("mobile_plugin_widget", slot_idx)))
                .open(&mut open)
                .collapsible(true)
                .resizable(true)
                .default_size([def_w, def_h])
                .min_size([180.0f32.min(max_w), 120.0f32.min(max_h)])
                .max_size([max_w, max_h])
                .constrain_to(safe)
                .show(ctx, |ui| {
                    self.plugin_widget_ui(ui, slot_idx);
                });
            if open {
                still_open.insert(slot_idx);
            } else {
                to_close.push(slot_idx);
            }
        }

        for slot_idx in to_close {
            self.plugin_widget_close(slot_idx);
        }
        self.plugin_ui_note_open(|t| matches!(t, crate::app::Tab::Plugin(n) if still_open.contains(n)));
        self.plugin_drag_tick(ctx);
    }

    fn mobile_scripts_body(&mut self, ui: &mut egui::Ui) {
        if self.mobile_ui.open_scripts.is_empty() {
            let scripts: Vec<(Ref, String)> = self
                .game
                .doc
                .dom
                .descendants_of(self.game.doc.dom.root_ref())
                .filter(|i| matches!(i.class.as_str(), "Script" | "LocalScript" | "ModuleScript"))
                .map(|i| (i.referent(), format!("{} ({})", i.name, i.class)))
                .take(40)
                .collect();
            if scripts.is_empty() {
                ui.weak("No scripts in this place yet.");
                if ui.button("+ Insert Server Script").clicked() {
                    let parent = self
                        .game
                        .doc
                        .dom
                        .root()
                        .children()
                        .iter()
                        .copied()
                        .find(|&c| self.game.doc.class_of(c).as_deref() == Some("ServerScriptService"))
                        .or_else(|| self.game.doc.workspace())
                        .unwrap_or_else(|| self.game.doc.dom.root_ref());
                    self.insert_class("Script", parent);
                }
                return;
            }
            ui.label(RichText::new("Tap a script to edit:").small().weak());
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (r, label) in scripts {
                    if ui.selectable_label(false, label).clicked() {
                        self.mobile_ui.open_scripts.push(r);
                        self.mobile_ui.active_script = Some(r);
                    }
                }
            });
            return;
        }

        let mut close_one = None;
        egui::ScrollArea::horizontal()
            .id_salt("mobile_script_tabs")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let open_list = self.mobile_ui.open_scripts.clone();
                    for r in open_list {
                        let name = self
                            .game
                            .doc
                            .dom
                            .get_by_ref(r)
                            .map(|i| i.name.clone())
                            .unwrap_or_else(|| "Script".into());
                        let sel = self.mobile_ui.active_script == Some(r);
                        if ui.selectable_label(sel, name).clicked() {
                            self.mobile_ui.active_script = Some(r);
                        }
                        if icon_pill(ui, "x", 20.0, false, theme::TEXT_DIM, "Close Script").clicked() {
                            close_one = Some(r);
                        }
                    }
                });
            });
        if let Some(r) = close_one {
            self.mobile_ui.open_scripts.retain(|x| *x != r);
            if self.mobile_ui.active_script == Some(r) {
                self.mobile_ui.active_script = self.mobile_ui.open_scripts.first().copied();
            }
        }

        let active = self.mobile_ui.active_script;
        let mut toolbar_touched = false;
        egui::ScrollArea::horizontal()
            .id_salt("mobile_script_toolbar")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 2.0);
                    let mut clip_btn = |ui: &mut egui::Ui, lbl: &str| {
                        let resp = ui.add(
                            egui::Button::new(RichText::new(lbl).size(11.0).color(theme::TEXT).strong())
                                .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 18))
                                .corner_radius(6.0),
                        );
                        if resp.is_pointer_button_down_on() || resp.clicked() {
                            toolbar_touched = true;
                        }
                        resp.clicked()
                    };
                    if clip_btn(ui, "All") {
                        if let Some(r) = active {
                            android_bridge::haptic(HapticKind::Tick);
                            self.script_mobile_action(
                                ui.ctx(),
                                r,
                                crate::script_editor::ScriptMobileAction::SelectAll,
                            );
                        }
                    }
                    if clip_btn(ui, "Copy") {
                        if let Some(r) = active {
                            if let Some(txt) = self.script_mobile_action(
                                ui.ctx(),
                                r,
                                crate::script_editor::ScriptMobileAction::Copy,
                            ) {
                                android_bridge::haptic(HapticKind::Click);
                                android_bridge::clipboard_set(&txt);
                                ui.ctx().copy_text(txt);
                            }
                        }
                    }
                    if clip_btn(ui, "Cut") {
                        if let Some(r) = active {
                            if let Some(txt) = self.script_mobile_action(
                                ui.ctx(),
                                r,
                                crate::script_editor::ScriptMobileAction::Cut,
                            ) {
                                android_bridge::haptic(HapticKind::Click);
                                android_bridge::clipboard_set(&txt);
                                ui.ctx().copy_text(txt);
                            }
                        }
                    }
                    if clip_btn(ui, "Paste") {
                        if let Some(r) = active {
                            if let Some(clip) = android_bridge::clipboard_get() {
                                if !clip.is_empty() {
                                    android_bridge::haptic(HapticKind::Click);
                                    self.script_mobile_action(
                                        ui.ctx(),
                                        r,
                                        crate::script_editor::ScriptMobileAction::Insert(&clip),
                                    );
                                }
                            }
                        }
                    }
                    ui.separator();
                    for (lbl, txt, back) in [
                        ("Tab", "\t", 0usize),
                        ("()", "()", 1),
                        ("{}", "{}", 1),
                        ("\"\"", "\"\"", 1),
                        ("=", " = ", 0),
                        (":", ":", 0),
                        ("local", "local ", 0),
                        ("end", "end\n", 0),
                    ] {
                        let resp = ui.small_button(lbl);
                        if resp.is_pointer_button_down_on() || resp.clicked() {
                            toolbar_touched = true;
                        }
                        if resp.clicked() {
                            if let Some(r) = active {
                                self.script_mobile_action(
                                    ui.ctx(),
                                    r,
                                    crate::script_editor::ScriptMobileAction::InsertWithOffset(txt, back),
                                );
                            } else {
                                android_bridge::push_ime_text(txt.to_string());
                            }
                        }
                    }
                });
            });
        ui.separator();

        if let Some(r) = self.mobile_ui.active_script {
            self.script_tab_ui(ui, r);
        }
        // Re-assert focus AFTER `script_tab_ui` so `TextEdit`'s own
        // `clicked_elsewhere()` on pointer-down/up over the snippet/clipboard
        // toolbar cannot surrender focus and dismiss Android's soft keyboard.
        if toolbar_touched {
            android_bridge::keep_keyboard_alive();
            if let Some(r) = active {
                ui.ctx().memory_mut(|m| m.request_focus(egui::Id::new(("script_text", r))));
            }
        }
    }

    fn mobile_menu_sheet(&mut self, ctx: &egui::Context, screen: Rect, insets: [f32; 4]) {
        let ease = ease_out_cubic(self.mobile_ui.anims.menu);
        if ease <= 0.005 {
            return;
        }
        let panel_w = (screen.width() - insets[0] - insets[2] - 16.0).clamp(268.0, 336.0);
        let inner_w = panel_w - 20.0;
        let pos = Pos2::new(
            screen.min.x + insets[0].max(8.0),
            screen.min.y + insets[1].max(6.0) + 46.0 - (1.0 - ease) * 16.0,
        );
        let max_h = (screen.height() - insets[1] - insets[3] - 132.0).max(160.0);
        let tab_pos_anim = self.mobile_ui.anims.menu_tab_pos;
        let t_haptics = self.mobile_ui.anims.toggle_haptics;
        let t_double = self.mobile_ui.anims.toggle_double_tap;
        let t_long = self.mobile_ui.anims.toggle_long_press;

        let menu_tile = |ui: &mut egui::Ui, w: f32, h: f32, icon: &str, label: &str| -> bool {
            let (r, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
            let fill = if resp.is_pointer_button_down_on() {
                Color32::from_rgba_unmultiplied(255, 255, 255, 26)
            } else if resp.hovered() {
                Color32::from_rgba_unmultiplied(255, 255, 255, 18)
            } else {
                Color32::from_rgba_unmultiplied(255, 255, 255, 11)
            };
            let p = ui.painter();
            p.rect_filled(r, CornerRadius::same(9), fill);
            let icon_r = Rect::from_center_size(Pos2::new(r.min.x + 17.0, r.center().y), Vec2::splat(16.0));
            rustudio_engine::ti::paint(p, icon_r, icon, theme::TEXT);
            let font = FontId::proportional(13.0);
            let text_x = r.min.x + 31.0;
            let max_text_w = (r.max.x - text_x - 6.0).max(20.0);
            let galley = p.layout_no_wrap(label.to_string(), font.clone(), theme::TEXT);
            let text = if galley.size().x <= max_text_w {
                label.to_string()
            } else {
                let mut s = label.to_string();
                while !s.is_empty() {
                    s.pop();
                    let cand = format!("{s}…");
                    if p.layout_no_wrap(cand.clone(), font.clone(), theme::TEXT).size().x <= max_text_w {
                        break;
                    }
                }
                format!("{s}…")
            };
            p.text(
                Pos2::new(text_x, r.center().y),
                Align2::LEFT_CENTER,
                text,
                font,
                theme::TEXT,
            );
            resp.clicked()
        };

        let menu_toggle = |ui: &mut egui::Ui, w: f32, label: &str, val: &mut bool, anim_t: f32| -> bool {
            let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 38.0), Sense::click());
            let clicked = resp.clicked();
            if clicked {
                *val = !*val;
                android_bridge::haptic(HapticKind::Tick);
            }
            let p = ui.painter();
            let fill = if resp.hovered() {
                Color32::from_rgba_unmultiplied(255, 255, 255, 16)
            } else {
                Color32::from_rgba_unmultiplied(255, 255, 255, 10)
            };
            p.rect_filled(r, CornerRadius::same(9), fill);
            p.text(
                Pos2::new(r.min.x + 11.0, r.center().y),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(13.5),
                theme::TEXT,
            );
            let sw = Rect::from_center_size(Pos2::new(r.max.x - 28.0, r.center().y), Vec2::new(40.0, 22.0));
            let sw_fill = lerp_color(
                Color32::from_rgba_unmultiplied(255, 255, 255, 28),
                Color32::from_rgb(46, 184, 114),
                anim_t,
            );
            p.rect_filled(sw, CornerRadius::same(11), sw_fill);
            let knob_x = sw.min.x + 11.0 + (sw.width() - 22.0) * anim_t.clamp(0.0, 1.0);
            p.circle_filled(Pos2::new(knob_x, sw.center().y), 8.5, Color32::WHITE);
            clicked
        };

        let section_hdr = |ui: &mut egui::Ui, text: &str| {
            ui.label(
                RichText::new(text)
                    .size(10.5)
                    .strong()
                    .color(theme::TEXT_DIM),
            );
        };

        egui::Area::new(egui::Id::new("mobile_menu_sheet"))
            .order(egui::Order::Tooltip)
            .fixed_pos(pos)
            .interactable(self.mobile_ui.menu_open)
            .show(ctx, |ui| {
                ui.multiply_opacity(ease);
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(22, 25, 32, 250))
                    .stroke(glass_border())
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(inner_w);
                        // Header: elided place title + close button.
                        let dirty = if self.game.doc.dirty() { " •" } else { "" };
                        let title_full = format!("{}{dirty}", self.game.doc.title);
                        let mut close_header = false;
                        ui.horizontal(|ui| {
                            let title_w = (inner_w - 34.0).max(80.0);
                            let (tr, _) = ui.allocate_exact_size(Vec2::new(title_w, 26.0), Sense::hover());
                            let font = FontId::proportional(13.5);
                            let p = ui.painter();
                            let galley = p.layout_no_wrap(title_full.clone(), font.clone(), theme::TEXT);
                            let shown_title = if galley.size().x <= title_w {
                                title_full
                            } else {
                                let mut s = title_full;
                                while !s.is_empty() {
                                    s.pop();
                                    let cand = format!("{s}…");
                                    if p.layout_no_wrap(cand, font.clone(), theme::TEXT).size().x <= title_w {
                                        break;
                                    }
                                }
                                format!("{s}…")
                            };
                            p.text(
                                Pos2::new(tr.min.x + 2.0, tr.center().y),
                                Align2::LEFT_CENTER,
                                shown_title,
                                font,
                                theme::TEXT,
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if icon_pill(ui, "x", 26.0, false, theme::TEXT, "Close").clicked() {
                                    close_header = true;
                                }
                            });
                        });
                        if close_header {
                            self.mobile_ui.menu_open = false;
                        }
                        ui.add_space(4.0);

                        // 3-tab segmented control with smooth gliding active pill
                        Frame::new()
                            .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 10))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(3))
                            .show(ui, |ui| {
                                let bar_w = (inner_w - 6.0).max(180.0);
                                let tab_gap = 4.0;
                                let tab_w = ((bar_w - tab_gap * 2.0) / 3.0).floor().max(60.0);
                                let (bar_r, _) = ui.allocate_exact_size(Vec2::new(bar_w, 28.0), Sense::hover());
                                // Gliding blue indicator pill
                                let pill_x = bar_r.min.x + tab_pos_anim.clamp(0.0, 2.0) * (tab_w + tab_gap);
                                let pill_r = Rect::from_min_size(Pos2::new(pill_x, bar_r.min.y), Vec2::new(tab_w, 28.0));
                                ui.painter().rect_filled(pill_r, CornerRadius::same(8), theme::ACCENT);
                                for (idx, (tab, label)) in [
                                    (MobileMenuTab::Place, "Place"),
                                    (MobileMenuTab::Controls, "Controls"),
                                    (MobileMenuTab::Display, "Display"),
                                ]
                                .into_iter()
                                .enumerate()
                                {
                                    let tr = Rect::from_min_size(
                                        Pos2::new(bar_r.min.x + idx as f32 * (tab_w + tab_gap), bar_r.min.y),
                                        Vec2::new(tab_w, 28.0),
                                    );
                                    let resp = ui.interact(tr, ui.id().with(("mob_menu_tab", idx)), Sense::click());
                                    let dist = (tab_pos_anim - idx as f32).abs().clamp(0.0, 1.0);
                                    let col = lerp_color(Color32::WHITE, theme::TEXT_DIM, dist);
                                    ui.painter().text(
                                        tr.center(),
                                        Align2::CENTER_CENTER,
                                        label,
                                        FontId::proportional(13.0),
                                        col,
                                    );
                                    if resp.clicked() {
                                        android_bridge::haptic(HapticKind::Tick);
                                        self.mobile_ui.menu_tab = tab;
                                    }
                                }
                            });
                        ui.add_space(6.0);

                        egui::ScrollArea::vertical()
                            .id_salt("mobile_menu_scroll")
                            .scroll_source(egui::scroll_area::ScrollSource::ALL)
                            .max_height(max_h)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                let mut action: Option<&str> = None;
                                let mut close = false;
                                let mut enter_custom = false;
                                let gap = 6.0;
                                let col_w = ((inner_w - gap) / 2.0).floor().max(110.0);

                                match self.mobile_ui.menu_tab {
                                    MobileMenuTab::Place => {
                                        let th = 32.0;
                                        section_hdr(ui, "FILE");
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = gap;
                                            if menu_tile(ui, col_w, th, "home", "Start Page") {
                                                action = Some("close_place");
                                                close = true;
                                            }
                                            if menu_tile(ui, col_w, th, "file-plus", "New Place") {
                                                action = Some("new");
                                                close = true;
                                            }
                                        });
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = gap;
                                            if menu_tile(ui, col_w, th, "folder-open", "Open File…") {
                                                action = Some("open");
                                                close = true;
                                            }
                                            if menu_tile(ui, col_w, th, "cloud-download", "Open Roblox…") {
                                                action = Some("open_roblox");
                                                close = true;
                                            }
                                        });

                                        ui.add_space(3.0);
                                        section_hdr(ui, "SAVE & PUBLISH");
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = gap;
                                            if menu_tile(ui, col_w, th, "device-floppy", "Save") {
                                                action = Some("save");
                                                close = true;
                                            }
                                            if menu_tile(ui, col_w, th, "file-export", "Save As…") {
                                                action = Some("save_as");
                                                close = true;
                                            }
                                        });
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = gap;
                                            if menu_tile(ui, col_w, th, "cloud-upload", "Save Roblox") {
                                                action = Some("save_roblox");
                                                close = true;
                                            }
                                            if menu_tile(ui, col_w, th, "upload", "Publish") {
                                                action = Some("publish");
                                                close = true;
                                            }
                                        });

                                        ui.add_space(3.0);
                                        section_hdr(ui, "STUDIO");
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = gap;
                                            if menu_tile(ui, col_w, th, "puzzle", "Plugins") {
                                                self.mobile_ui.open_drawer = Some(MobileDrawer::Plugins);
                                                close = true;
                                            }
                                            if menu_tile(ui, col_w, th, "plug", "Manage Plugins") {
                                                action = Some("manage_plugins");
                                                close = true;
                                            }
                                        });
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = gap;
                                            if menu_tile(ui, col_w, th, "adjustments", "Game Settings") {
                                                action = Some("experience_settings");
                                                close = true;
                                            }
                                            if menu_tile(ui, col_w, th, "settings", "Studio Settings") {
                                                action = Some("studio_settings");
                                                close = true;
                                            }
                                        });
                                    }
                                    MobileMenuTab::Controls => {
                                        section_hdr(ui, "TOUCH");
                                        let mut layout_dirty = false;
                                        if menu_toggle(ui, inner_w, "Haptic Feedback", &mut self.mobile_ui.layout.haptics_enabled, t_haptics) {
                                            android_bridge::set_haptics_enabled(self.mobile_ui.layout.haptics_enabled);
                                            layout_dirty = true;
                                        }
                                        if menu_toggle(ui, inner_w, "Double-Tap to Focus", &mut self.mobile_ui.layout.double_tap_focus, t_double) {
                                            layout_dirty = true;
                                        }
                                        if menu_toggle(ui, inner_w, "Long-Press Quick Menu", &mut self.mobile_ui.layout.long_press_menu, t_long) {
                                            layout_dirty = true;
                                        }
                                        if layout_dirty {
                                            self.mobile_ui.layout.save_to_disk();
                                        }

                                        ui.add_space(6.0);
                                        ui.horizontal(|ui| {
                                            section_hdr(ui, "GRID SNAP (STUDS)");
                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                let on = self.game.snap_move;
                                                let lbl = if on { "On" } else { "Off" };
                                                let pill = egui::Button::new(
                                                    RichText::new(lbl)
                                                        .size(11.5)
                                                        .strong()
                                                        .color(if on { Color32::WHITE } else { theme::TEXT_DIM }),
                                                )
                                                .fill(if on {
                                                    Color32::from_rgb(46, 184, 114)
                                                } else {
                                                    Color32::from_rgba_unmultiplied(255, 255, 255, 16)
                                                })
                                                .corner_radius(CornerRadius::same(10));
                                                if ui.add_sized([42.0, 22.0], pill).clicked() {
                                                    self.game.snap_move = !self.game.snap_move;
                                                    self.game.snap_rotate = self.game.snap_move;
                                                    android_bridge::haptic(HapticKind::Tick);
                                                }
                                            });
                                        });
                                        let step_w = ((inner_w - 4.0 * (SNAP_STEPS.len() as f32 - 1.0)) / SNAP_STEPS.len() as f32)
                                            .floor()
                                            .max(40.0);
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            for &s in SNAP_STEPS {
                                                let sel = self.game.snap_move && (self.game.move_inc - s).abs() < 0.05;
                                                let lbl = if s < 1.0 { format!("{s}") } else { format!("{s:.0}") };
                                                let btn = egui::Button::new(
                                                    RichText::new(lbl)
                                                        .size(13.0)
                                                        .strong()
                                                        .color(if sel { Color32::WHITE } else { theme::TEXT }),
                                                )
                                                .fill(if sel {
                                                    theme::ACCENT
                                                } else {
                                                    Color32::from_rgba_unmultiplied(255, 255, 255, 11)
                                                })
                                                .corner_radius(CornerRadius::same(8));
                                                if ui.add_sized([step_w, 34.0], btn).clicked() {
                                                    self.game.move_inc = s;
                                                    self.game.snap_move = true;
                                                    android_bridge::haptic(HapticKind::Tick);
                                                }
                                            }
                                        });
                                    }
                                    MobileMenuTab::Display => {
                                        // Primary CTA: Customize HUD layout
                                        let (cr, cresp) = ui.allocate_exact_size(Vec2::new(inner_w, 34.0), Sense::click());
                                        let cfill = if cresp.hovered() {
                                            Color32::from_rgb(78, 112, 232)
                                        } else {
                                            Color32::from_rgb(66, 98, 214)
                                        };
                                        ui.painter().rect_filled(cr, CornerRadius::same(9), cfill);
                                        let ic = Rect::from_center_size(Pos2::new(cr.min.x + 18.0, cr.center().y), Vec2::splat(16.0));
                                        rustudio_engine::ti::paint(ui.painter(), ic, "layout-grid", Color32::WHITE);
                                        ui.painter().text(
                                            Pos2::new(cr.min.x + 34.0, cr.center().y),
                                            Align2::LEFT_CENTER,
                                            "Customize UI & Share Layout",
                                            FontId::proportional(13.5),
                                            Color32::WHITE,
                                        );
                                        if cresp.clicked() {
                                            enter_custom = true;
                                            close = true;
                                        }

                                        ui.add_space(4.0);
                                        section_hdr(ui, "ORIENTATION");
                                        let cur_ori = android_bridge::orientation_mode();
                                        let ori_w = ((inner_w - 8.0) / 3.0).floor().max(72.0);
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            for (mode, lbl) in [(0u8, "Auto"), (1u8, "Landscape"), (2u8, "Portrait")] {
                                                let active = cur_ori == mode;
                                                let btn = egui::Button::new(
                                                    RichText::new(lbl)
                                                        .size(12.5)
                                                        .strong()
                                                        .color(if active { Color32::WHITE } else { theme::TEXT }),
                                                )
                                                .fill(if active {
                                                    theme::ACCENT
                                                } else {
                                                    Color32::from_rgba_unmultiplied(255, 255, 255, 11)
                                                })
                                                .corner_radius(CornerRadius::same(8));
                                                if ui.add_sized([ori_w, 30.0], btn).clicked() {
                                                    android_bridge::haptic(HapticKind::Tick);
                                                    android_bridge::set_orientation(mode);
                                                }
                                            }
                                        });

                                        ui.add_space(4.0);
                                        section_hdr(ui, "3D RESOLUTION");
                                        let cur_res = rustudio_core::rustudio_settings::performance_value("resolution");
                                        let res_opts = [("25", "25%"), ("33", "33%"), ("50", "50%"), ("75", "75%"), ("100", "100%")];
                                        let res_w = ((inner_w - 4.0 * (res_opts.len() as f32 - 1.0)) / res_opts.len() as f32)
                                            .floor()
                                            .max(44.0);
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            for (id, lbl) in res_opts {
                                                let active = cur_res == id;
                                                let btn = egui::Button::new(
                                                    RichText::new(lbl)
                                                        .size(12.0)
                                                        .strong()
                                                        .color(if active { Color32::WHITE } else { theme::TEXT }),
                                                )
                                                .fill(if active {
                                                    theme::ACCENT
                                                } else {
                                                    Color32::from_rgba_unmultiplied(255, 255, 255, 11)
                                                })
                                                .corner_radius(CornerRadius::same(8));
                                                if ui.add_sized([res_w, 30.0], btn).clicked() {
                                                    android_bridge::haptic(HapticKind::Tick);
                                                    let res_def = if cfg!(target_os = "android") { "50" } else { "100" };
                                                    rustudio_core::rustudio_settings::set_choice("resolution", id, res_def);
                                                    rustudio_core::rustudio_settings::flush();
                                                }
                                            }
                                        });

                                        ui.add_space(4.0);
                                        section_hdr(ui, "GRAPHICS");
                                        let q_mode = rustudio_core::rustudio_settings::performance_value("quality");
                                        let d_mode = rustudio_core::rustudio_settings::performance_value("detail");
                                        let cur_gfx = if q_mode == "automatic" {
                                            "auto"
                                        } else {
                                            match d_mode {
                                                "low" => "low",
                                                "medium" => "med",
                                                _ => "high",
                                            }
                                        };
                                        let gfx_opts = [("auto", "Auto"), ("low", "Low"), ("med", "Med"), ("high", "High")];
                                        let gfx_w = ((inner_w - 4.0 * 3.0) / 4.0).floor().max(52.0);
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            for (id, lbl) in gfx_opts {
                                                let active = cur_gfx == id;
                                                let btn = egui::Button::new(
                                                    RichText::new(lbl)
                                                        .size(12.0)
                                                        .strong()
                                                        .color(if active { Color32::WHITE } else { theme::TEXT }),
                                                )
                                                .fill(if active {
                                                    theme::ACCENT
                                                } else {
                                                    Color32::from_rgba_unmultiplied(255, 255, 255, 11)
                                                })
                                                .corner_radius(CornerRadius::same(8));
                                                if ui.add_sized([gfx_w, 30.0], btn).clicked() {
                                                    android_bridge::haptic(HapticKind::Tick);
                                                    let q_def = if rustudio_core::rustudio_settings::weak_gpu() {
                                                        "automatic"
                                                    } else {
                                                        "manual"
                                                    };
                                                    match id {
                                                        "auto" => {
                                                            rustudio_core::rustudio_settings::set_choice("quality", "automatic", q_def);
                                                        }
                                                        "low" => {
                                                            rustudio_core::rustudio_settings::set_choice("quality", "manual", q_def);
                                                            rustudio_core::rustudio_settings::set_choice("detail", "low", "high");
                                                            rustudio_core::rustudio_settings::set_choice("shadows", "off", "full");
                                                            rustudio_core::rustudio_settings::set_choice("ssao", "off", "on");
                                                            rustudio_core::rustudio_settings::set_choice("bloom", "off", "on");
                                                            rustudio_core::rustudio_settings::set_choice("grass", "off", "full");
                                                        }
                                                        "med" => {
                                                            rustudio_core::rustudio_settings::set_choice("quality", "manual", q_def);
                                                            rustudio_core::rustudio_settings::set_choice("detail", "medium", "high");
                                                            rustudio_core::rustudio_settings::set_choice("shadows", "reduced", "full");
                                                            rustudio_core::rustudio_settings::set_choice("ssao", "off", "on");
                                                            rustudio_core::rustudio_settings::set_choice("bloom", "off", "on");
                                                            rustudio_core::rustudio_settings::set_choice("grass", "reduced", "full");
                                                        }
                                                        _ => {
                                                            rustudio_core::rustudio_settings::set_choice("quality", "manual", q_def);
                                                            rustudio_core::rustudio_settings::set_choice("detail", "high", "high");
                                                            rustudio_core::rustudio_settings::set_choice("shadows", "full", "full");
                                                            rustudio_core::rustudio_settings::set_choice("ssao", "off", "on");
                                                            rustudio_core::rustudio_settings::set_choice("bloom", "on", "on");
                                                            rustudio_core::rustudio_settings::set_choice("grass", "full", "full");
                                                        }
                                                    }
                                                    rustudio_core::rustudio_settings::flush();
                                                }
                                            }
                                        });

                                        ui.add_space(4.0);
                                        section_hdr(ui, "UI SCALE");
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            let step_btn = |lbl: &str| {
                                                egui::Button::new(RichText::new(lbl).size(16.0).strong().color(theme::TEXT))
                                                    .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 14))
                                                    .corner_radius(CornerRadius::same(8))
                                            };
                                            if ui.add_sized([44.0, 30.0], step_btn("−")).clicked() {
                                                android_bridge::haptic(HapticKind::Tick);
                                                self.ui.zoom = (self.ui.zoom - 0.08).clamp(0.60, 1.50);
                                            }
                                            let show_reset = (self.ui.zoom - 1.0).abs() > 0.02;
                                            let mid_w = (inner_w - 44.0 * 2.0 - 12.0 - if show_reset { 62.0 } else { 0.0 }).max(60.0);
                                            let (mr, _) = ui.allocate_exact_size(Vec2::new(mid_w, 30.0), Sense::hover());
                                            ui.painter().rect_filled(mr, CornerRadius::same(8), Color32::from_rgba_unmultiplied(255, 255, 255, 8));
                                            ui.painter().text(
                                                mr.center(),
                                                Align2::CENTER_CENTER,
                                                format!("{:.0}%", self.ui.zoom * 100.0),
                                                FontId::proportional(13.5),
                                                theme::TEXT,
                                            );
                                            if ui.add_sized([44.0, 30.0], step_btn("+")).clicked() {
                                                android_bridge::haptic(HapticKind::Tick);
                                                self.ui.zoom = (self.ui.zoom + 0.08).clamp(0.60, 1.50);
                                            }
                                            if show_reset {
                                                let rbtn = egui::Button::new(RichText::new("Reset").size(12.5).color(theme::TEXT))
                                                    .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 14))
                                                    .corner_radius(CornerRadius::same(8));
                                                if ui.add_sized([56.0, 30.0], rbtn).clicked() {
                                                    android_bridge::haptic(HapticKind::Tick);
                                                    self.ui.zoom = 1.0;
                                                }
                                            }
                                        });

                                        ui.add_space(5.0);
                                        let lbl_t = if self.mobile_ui.layout.show_tool_labels { 1.0 } else { 0.0 };
                                        if menu_toggle(ui, inner_w, "Tool & Dock Labels", &mut self.mobile_ui.layout.show_tool_labels, lbl_t) {
                                            self.mobile_ui.layout.save_to_disk();
                                        }

                                        ui.add_space(5.0);
                                        if menu_tile(ui, inner_w, 34.0, "device-desktop", "Switch to Desktop UI") {
                                            rustudio_core::rustudio_settings::set_mobile_ui(false);
                                            close = true;
                                        }
                                    }
                                }

                                if enter_custom {
                                    android_bridge::haptic(HapticKind::Heavy);
                                    self.enter_customize_mode();
                                }
                                if let Some(a) = action {
                                    self.ui_action(ctx, a);
                                }
                                if close {
                                    self.mobile_ui.menu_open = false;
                                }
                            });
                    });
            });
    }

    fn mobile_insert_sheet(&mut self, ctx: &egui::Context, screen: Rect, insets: [f32; 4]) {
        let ease = ease_out_cubic(self.mobile_ui.anims.insert);
        if ease <= 0.005 {
            return;
        }
        let w = 244.0;
        let pos = Pos2::new(
            (screen.max.x - insets[2].max(8.0) - w).max(screen.min.x + 8.0),
            screen.min.y + insets[1].max(6.0) + 46.0 - (1.0 - ease) * 16.0,
        );
        egui::Area::new(egui::Id::new("mobile_insert_sheet"))
            .order(egui::Order::Tooltip)
            .fixed_pos(pos)
            .interactable(self.mobile_ui.insert_open)
            .show(ctx, |ui| {
                ui.multiply_opacity(ease);
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(24, 27, 34, 248))
                    .stroke(glass_border())
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(w - 20.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Insert Object").size(13.0).strong());
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if icon_pill(ui, "x", 26.0, false, theme::TEXT, "Close").clicked() {
                                    self.mobile_ui.insert_open = false;
                                }
                            });
                        });
                        ui.separator();
                        let items = [
                            ("Part", "Part"),
                            ("Wedge", "WedgePart"),
                            ("Spawn", "SpawnLocation"),
                            ("Model", "Model"),
                            ("Folder", "Folder"),
                            ("Script", "Script"),
                            ("LocalScript", "LocalScript"),
                            ("ModuleScript", "ModuleScript"),
                            ("PointLight", "PointLight"),
                            ("ScreenGui", "ScreenGui"),
                        ];
                        let mut picked = None;
                        egui::Grid::new("mobile_insert_grid")
                            .num_columns(2)
                            .spacing(Vec2::new(6.0, 6.0))
                            .show(ui, |ui| {
                                for (idx, (label, cls)) in items.iter().enumerate() {
                                    let b = egui::Button::new(RichText::new(*label).size(12.5).color(theme::TEXT))
                                        .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 14))
                                        .corner_radius(8.0);
                                    if ui.add_sized([104.0, 32.0], b).clicked() {
                                        picked = Some(*cls);
                                    }
                                    if idx % 2 == 1 {
                                        ui.end_row();
                                    }
                                }
                            });
                        if let Some(cls) = picked {
                            android_bridge::haptic(HapticKind::Click);
                            let find_svc = |name: &str| {
                                self.game
                                    .doc
                                    .dom
                                    .root()
                                    .children()
                                    .iter()
                                    .copied()
                                    .find(|&c| self.game.doc.class_of(c).as_deref() == Some(name))
                            };
                            let parent = match cls {
                                "ScreenGui" => find_svc("StarterGui"),
                                "Script" => self.game.doc.selection.first().copied().or_else(|| find_svc("ServerScriptService")),
                                "LocalScript" => self.game.doc.selection.first().copied().or_else(|| find_svc("StarterPlayer")),
                                "ModuleScript" => self.game.doc.selection.first().copied().or_else(|| find_svc("ReplicatedStorage")),
                                "PointLight" => self.game.doc.selection.first().copied().or_else(|| self.game.doc.workspace()),
                                _ => self.game.doc.workspace(),
                            }
                            .or_else(|| self.game.doc.workspace())
                            .unwrap_or_else(|| self.game.doc.dom.root_ref());
                            self.insert_class(cls, parent);
                            self.mobile_ui.insert_open = false;
                        }
                    });
            });
    }

    /// Non-intrusive bottom pill shown while first-launch Roblox Studio content
    /// (fonts, ViewCube, default character & player scripts) is downloading.
    pub(crate) fn draw_studio_content_banner(&self, ctx: &egui::Context) {
        let Some(status) = rustudio_core::studio_content::progress_text() else {
            return;
        };
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        let insets = android_bridge::safe_insets_dp(ctx.pixels_per_point());
        let bottom_offset = insets[3].max(8.0) + if self.start.visible { 44.0 } else { 54.0 };
        egui::Area::new(egui::Id::new("studio_content_download_pill"))
            .order(egui::Order::Foreground)
            .interactable(false)
            .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -bottom_offset))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(20, 23, 30, 224))
                    .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(120, 150, 210, 90)))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 7.0;
                            ui.add(egui::Spinner::new().size(13.0).color(theme::ACCENT));
                            ui.label(
                                RichText::new(status)
                                    .size(11.5)
                                    .color(Color32::from_rgb(228, 234, 246)),
                            );
                        });
                    });
            });
    }
}
