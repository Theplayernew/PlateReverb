//! egui editor: decay preview, spectrum + 5-band graphical reverb EQ, and the knob panels.
use crate::engine;
use crate::eq::{self, BandParams, BAND_KINDS, FREQ_MAX, FREQ_MIN, GAIN_RANGE_DB, NUM_BANDS};
use crate::preset;
use crate::spectrum::{Analyzer, FLOOR_DB};
use crate::update::{Status, Updater};
use crate::{PlateParams, Shared};
use nice_plug::context::gui::GuiContext;
use nice_plug::editor::dpi::{LogicalSize, PhysicalSize, Size};
use nice_plug::editor::ResizeHint;
use nice_plug::prelude::*;
use egui::{
    self, emath::TSTransform, epaint::{shape_transform::adjust_colors, StrokeKind}, pos2, vec2, Align2, Color32, FontId, Mesh, Pos2, Rect, Sense, Shape,
    Stroke,
};
use nice_plug_egui::{create_egui_editor, EguiEditor, EguiNiceSettings, Frame, NiceEguiApp, RepaintNotifier};
use std::f32::consts::PI;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

const BG: Color32 = Color32::from_rgb(0x14, 0x15, 0x19);
const PANEL: Color32 = Color32::from_rgb(0x20, 0x23, 0x28);
const PANEL_EDGE: Color32 = Color32::from_rgb(0x30, 0x34, 0x3b);
const VIZ_BG: Color32 = Color32::from_rgb(0x11, 0x13, 0x16);
const ACCENT: Color32 = Color32::from_rgb(0xe0, 0xa4, 0x58); // warm copper
const TEXT: Color32 = Color32::from_rgb(0xec, 0xea, 0xe4);
const MUTED: Color32 = Color32::from_rgb(0x8d, 0x8a, 0x82);
const GRID: Color32 = Color32::from_rgb(0x23, 0x27, 0x2d);
const SPEC_DB_MIN: f32 = -90.0;
const HIGH_HZ: f64 = 8000.0;

/// Design size of the layout. The whole canvas is scaled to fit the window.
pub const WIDTH: u32 = 1200;
pub const HEIGHT: u32 = 628;
const MIN_SCALE: f32 = 0.6;

/// Windows and Linux: physical pixels, so the frame the host creates always matches what we draw,
/// whatever the display scaling is. macOS hosts work in logical points.
pub fn size() -> Size {
    if cfg!(target_os = "macos") {
        LogicalSize::new(WIDTH as f32, HEIGHT as f32).into()
    } else {
        PhysicalSize::new(WIDTH, HEIGHT).into()
    }
}

pub struct App {
    params: Arc<PlateParams>,
    shared: Arc<Shared>,
    gui: Option<GuiContext>,
    st: UiState,
}

struct UiState {
    wet: Analyzer,
    input: Analyzer,
    selected: usize,
    last_frame: Instant,
    updater: Updater,
    /// Output meter levels (linear), with a falling ballistic.
    levels: [f32; 2],
    /// Text being typed while saving a preset.
    naming: Option<String>,
    preset_error: Option<String>,
    /// Active drag on the decay graph, with the time axis (step, ticks) it started on.
    drag: Option<(Grab, f32, usize)>,
}

pub type PlateEditor = EguiEditor<App>;

pub fn create(params: Arc<PlateParams>, shared: Arc<Shared>) -> Option<PlateEditor> {
    let st = UiState {
        wet: Analyzer::new(),
        input: Analyzer::new(),
        selected: 1,
        last_frame: Instant::now(),
        updater: Updater::default(),
        levels: [0.0; 2],
        naming: None,
        preset_error: None,
        drag: None,
    };
    create_egui_editor(
        params.editor_state.clone(),
        RepaintNotifier::new(),
        EguiNiceSettings::new().with_resize_hint(ResizeHint {
            can_resize: true,
            ..Default::default()
        }),
        App { params, shared, gui: None, st },
    )
}

impl NiceEguiApp for App {
    fn build(
        &mut self,
        ctx: egui::Context,
        gui: GuiContext,
        _frame: &mut Frame,
    ) -> Result<(), nice_plug_egui::baseview::HandlerError> {
        let mut v = egui::Visuals::dark();
        v.panel_fill = BG;
        v.override_text_color = Some(TEXT);
        v.widgets.inactive.bg_fill = PANEL;
        v.selection.bg_fill = ACCENT.gamma_multiply(0.5);
        ctx.set_visuals(v);
        self.gui = Some(gui);
        Ok(())
    }

    fn editor_closed(&mut self) {
        self.gui = None;
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut Frame) {
        let Some(gui) = self.gui.clone() else { return };
        let setter = &gui.param_setter();
        let App { params, shared, st, .. } = self;
        let now = Instant::now();
        let dt = now.duration_since(st.last_frame).as_secs_f32().clamp(0.001, 0.25);
        st.last_frame = now;
        st.wet.update(&shared.wet_tap, dt);
        st.input.update(&shared.input_tap, dt);
        // -24 dB per second fall
        let fall = 10f32.powf(-1.2 * dt);
        for (level, peak) in st.levels.iter_mut().zip(&shared.out_peak) {
            *level = peak.swap(0.0, Ordering::Relaxed).max(*level * fall);
        }
        let sr = shared.sample_rate.load(Ordering::Relaxed).max(8000.0);
        let on = params.enabled();
        // keep the spectrum moving
        ui.ctx().request_repaint();

        // fit the fixed-size canvas into the window, centred
        let screen = ui.ctx().content_rect();
        let canvas = Rect::from_min_size(Pos2::ZERO, vec2(WIDTH as f32, HEIGHT as f32));
        let scale = (screen.width() / canvas.width()).min(screen.height() / canvas.height());
        let offset = screen.min.to_vec2() + (screen.size() - canvas.size() * scale) * 0.5;
        let layer = egui::LayerId::new(egui::Order::Middle, egui::Id::unique("canvas"));
        ui.painter().rect_filled(screen, 0.0, BG);
        ui.ctx().set_transform_layer(layer, TSTransform::new(offset, scale));
        let mut canvas_ui = ui.new_child(egui::UiBuilder::new().layer_id(layer).max_rect(canvas));
        canvas_ui.set_clip_rect(canvas);
        {
                    let ui = &mut canvas_ui;
                    let mut r = canvas.shrink(14.0);
                    let header = take_top(&mut r, 44.0);
                    take_top(&mut r, 6.0);
                    // left: displays and EQ; right: knobs
                    let (mut left, mut right) = split_h(r, 0.61, 10.0);
                    let viz = take_top(&mut left, 210.0);
                    take_top(&mut left, 8.0);
                    let strip_h = 26.0;
                    let graph_h = left.height() - strip_h - 6.0;
                    let graph = take_top(&mut left, graph_h);
                    take_top(&mut left, 6.0);
                    let strip = take_top(&mut left, strip_h);
                    let panel_h = (right.height() - 16.0) / 3.0;
                    let extra = 26.0;
                    let row0 = take_top(&mut right, panel_h - extra * 0.5);
                    take_top(&mut right, 8.0);
                    let row1 = take_top(&mut right, panel_h + extra);
                    take_top(&mut right, 8.0);
                    let row2 = take_top(&mut right, panel_h - extra * 0.5);

                    let mut header = header;
                    let power = Rect::from_min_size(header.min, vec2(44.0, header.height()));
                    header.min.x += 52.0;
                    paint_header(ui, header);
                    let mut body = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
                    if !on {
                        body.disable();
                    }
                    let ui_top = ui;
                    let ui = &mut body;
                    let presets = Rect::from_min_max(pos2(header.left() + 190.0, header.top()), pos2(header.right() - 200.0, header.bottom()));
                    decay_graph(ui, setter, viz, &*params, st, sr);
                    preset_bar(ui, setter, presets, params, st);
                    eq_graph(ui, setter, graph, &*params, st, sr);
                    band_strip(ui, setter, strip, &*params, st.selected);

                    knob_panel(
                        ui,
                        setter,
                        row0,
                        "SPACE",
                        &[
                            (&params.predelay, "PRE-DELAY"),
                            (&params.time, "REVERB TIME"),
                            (&params.mix, "MIX"),
                        ],
                    );
                    panel_frame(ui, row1);
                    let (knobs_r, slider_r) = row1.split_top_bottom_at_y(row1.bottom() - 30.0);
                    knob_panel(
                        ui,
                        setter,
                        knobs_r,
                        "CHARACTER",
                        &[
                            (&params.diffusion, "DIFFUSION"),
                            (&params.modulation, "MOTION"),
                            (&params.width, "WIDTH"),
                        ],
                    );
                    slider(ui, setter, &params.density, slider_r.shrink2(vec2(14.0, 4.0)), "DENSITY");
                    knob_panel(
                        ui,
                        setter,
                        row2,
                        "TONE",
                        &[
                            (&params.damping, "DAMPING"),
                            (&params.bandwidth, "BANDWIDTH"),
                            (&params.deess, "DE-ESS"),
                            (&params.lowcut, "LOW CUT"),
                            (&params.highcut, "HIGH CUT"),
                        ],
                    );

                    let ui = ui_top;
                    if !on {
                        grey_out(ui);
                    }
                    let mut top = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
                    power_button(&mut top, setter, power, params);
                    update_button(&mut top, header, &st.updater);
        }
        resize_corner(ui, screen);
    }
}

/// Drag handle in the bottom-right corner. The resize goes through the host.
fn resize_corner(ui: &mut egui::Ui, screen: Rect) {
    let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("resize"));
    let area = Rect::from_min_max(screen.max - vec2(16.0, 16.0), screen.max);
    let mut top = ui.new_child(egui::UiBuilder::new().layer_id(layer).max_rect(area));
    top.set_clip_rect(screen);
    let id = egui::Id::unique("resize_corner");
    let resp = top
        .interact(area, id, Sense::drag())
        .on_hover_and_drag_cursor(egui::CursorIcon::ResizeNwSe);
    if resp.drag_started() {
        top.data_mut(|d| d.insert_temp(id, screen.size()));
    }
    if let (true, Some(delta)) = (resp.dragged(), resp.total_drag_delta()) {
        let start = top.data(|d| d.get_temp(id)).unwrap_or(screen.size());
        // keep the aspect ratio: follow whichever axis was dragged further
        let wanted = start + delta;
        let scale = (wanted.x / WIDTH as f32).max(wanted.y / HEIGHT as f32).clamp(MIN_SCALE, 3.0);
        let size = (vec2(WIDTH as f32, HEIGHT as f32) * scale).round();
        if (size - screen.size()).length() >= 1.0 {
            top.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        }
    }
    nice_plug_egui::resizable_window::paint_resize_corner(&top, &resp);
}

/// Desaturate and dim everything painted so far in this layer.
fn grey_out(ui: &egui::Ui) {
    let layer = ui.layer_id();
    ui.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        for i in 0..list.next_idx().0 {
            list.mutate_shape(egui::layers::ShapeIdx(i), |clipped| {
                adjust_colors(&mut clipped.shape, |c| {
                    let [r, g, b, a] = c.to_array();
                    let l = ((r as u32 * 54 + g as u32 * 183 + b as u32 * 19) >> 8) as u8;
                    let l = (l as u32 * 3 / 4) as u8;
                    *c = Color32::from_rgba_premultiplied(l, l, l, a);
                });
            });
        }
    });
}

fn power_button(ui: &mut egui::Ui, setter: &ParamSetter, r: Rect, params: &PlateParams) {
    let on = params.enabled();
    let area = Rect::from_center_size(r.center(), vec2(32.0, 32.0));
    let tip = if params.bypass.value() {
        "Bypassed by the host"
    } else if on {
        "Turn off"
    } else {
        "Turn on"
    };
    let resp = ui.interact(area, egui::Id::unique("power"), Sense::click()).on_hover_text(tip);
    if resp.clicked() {
        setter.begin_set_parameter(&params.power);
        setter.set_parameter(&params.power, !params.power.value());
        setter.end_set_parameter(&params.power);
    }
    let col = if on { ACCENT } else { MUTED };
    let c = area.center();
    let p = ui.painter();
    p.circle_filled(c, 15.0, PANEL);
    p.circle_stroke(c, 15.0, Stroke::new(1.0, col));
    let arc: Vec<Pos2> = (0..=32)
        .map(|i| {
            let a = PI * 0.22 + i as f32 / 32.0 * PI * 1.56;
            pos2(c.x + 8.0 * a.sin(), c.y - 8.0 * a.cos())
        })
        .collect();
    p.add(Shape::line(arc, Stroke::new(2.0, col)));
    p.line_segment([pos2(c.x, c.y - 10.0), pos2(c.x, c.y - 2.0)], Stroke::new(2.0, col));
}

// ---------------------------------------------------------------------------------------------
// layout helpers

fn take_top(r: &mut Rect, h: f32) -> Rect {
    let top = Rect::from_min_size(r.min, vec2(r.width(), h));
    r.min.y += h;
    top
}

fn split_h(r: Rect, frac: f32, gap: f32) -> (Rect, Rect) {
    let w = (r.width() - gap) * frac;
    (
        Rect::from_min_size(r.min, vec2(w, r.height())),
        Rect::from_min_size(pos2(r.min.x + w + gap, r.min.y), vec2(r.width() - w - gap, r.height())),
    )
}

fn font(size: f32) -> FontId {
    FontId::proportional(size)
}

/// Gradient strip between a polyline and a baseline.
fn fill_under(ui: &egui::Ui, pts: &[Pos2], base_y: f32, top: Color32, bottom: Color32) {
    if pts.len() < 2 {
        return;
    }
    let mut mesh = Mesh::default();
    for p in pts {
        mesh.colored_vertex(*p, top);
        mesh.colored_vertex(pos2(p.x, base_y.max(p.y)), bottom);
    }
    for i in 0..(pts.len() as u32 - 1) {
        let k = i * 2;
        mesh.add_triangle(k, k + 1, k + 2);
        mesh.add_triangle(k + 1, k + 3, k + 2);
    }
    ui.painter().add(Shape::mesh(mesh));
}

/// Wheel movement this frame, in notches (touchpad pixels are scaled to match).
fn wheel(ui: &egui::Ui) -> f32 {
    ui.input(|i| {
        i.events
            .iter()
            .filter_map(|e| match e {
                egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, .. } => Some(delta.y / 50.0),
                egui::Event::MouseWheel { delta, .. } => Some(delta.y),
                _ => None,
            })
            .sum()
    })
}

fn panel_frame(ui: &egui::Ui, r: Rect) {
    ui.painter().rect_filled(r, 8.0, PANEL);
    ui.painter().rect_stroke(r.shrink(0.5), 8.0, Stroke::new(1.0, PANEL_EDGE), StrokeKind::Inside);
}

// ---------------------------------------------------------------------------------------------
// header + decay preview

fn preset_bar(ui: &mut egui::Ui, setter: &ParamSetter, r: Rect, params: &PlateParams, st: &mut UiState) {
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(layout));
    ui.spacing_mut().item_spacing.x = 4.0;
    let current = params.preset_name.read().map(|n| n.clone()).unwrap_or_default();

    if let Some(text) = &mut st.naming {
        let edit = ui.add(egui::TextEdit::singleline(text).desired_width(190.0).hint_text("Preset name"));
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let name = preset::clean_name(text);
        let label = if preset::exists(&name) { "Replace" } else { "OK" };
        let ok = ui.add_enabled(!name.is_empty(), egui::Button::new(label)).clicked();
        let cancel = ui.button("Cancel").clicked();
        if (ok || enter) && !name.is_empty() {
            match preset::save(&name, &preset::capture(params)) {
                Ok(()) => {
                    if let Ok(mut n) = params.preset_name.write() {
                        *n = name;
                    }
                    st.preset_error = None;
                }
                Err(e) => st.preset_error = Some(e),
            }
            st.naming = None;
        } else if cancel || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            st.naming = None;
        }
        return;
    }

    let mut chosen = None;
    let step = if ui.button("<").clicked() {
        Some(-1)
    } else if ui.button(">").clicked() {
        Some(1)
    } else {
        None
    };
    if let Some(step) = step {
        let names = preset::names();
        let at = names.iter().position(|n| *n == current).map_or(0, |i| i as isize + step);
        chosen = names.get(at.rem_euclid(names.len() as isize) as usize).cloned();
    }
    egui::ComboBox::from_id_salt("preset").width(160.0).selected_text(current.as_str()).show_ui(&mut ui, |ui| {
        for name in preset::names() {
            if ui.selectable_label(name == current, name.as_str()).clicked() {
                chosen = Some(name);
            }
        }
    });
    let mut save = ui.button("Save");
    if let Some(e) = &st.preset_error {
        save = save.on_hover_text(e);
        ui.colored_label(ACCENT, "!").on_hover_text(e);
    }
    if save.clicked() {
        // a ready-made name, so saving works even if the host swallows typing
        let names = preset::names();
        let name = if preset::exists(&current) {
            current.clone()
        } else {
            (1..).map(|i| format!("User {i}")).find(|n| !names.contains(n)).unwrap_or_default()
        };
        st.naming = Some(name);
    }

    if let Some(name) = chosen {
        match preset::load(&name) {
            Ok(values) => {
                preset::apply(&values, params, setter);
                if let Ok(mut n) = params.preset_name.write() {
                    *n = name;
                }
                st.preset_error = None;
            }
            Err(e) => st.preset_error = Some(e),
        }
    }
}

fn paint_header(ui: &egui::Ui, r: Rect) {
    let p = ui.painter();
    let a = p.text(r.left_center(), Align2::LEFT_CENTER, "PLATE", font(24.0), TEXT);
    p.text(pos2(a.right() + 8.0, r.center().y), Align2::LEFT_CENTER, "REVERB", font(24.0), ACCENT);
}

fn update_button(ui: &mut egui::Ui, r: Rect, updater: &Updater) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::right_to_left(egui::Align::Center)));
    let status = updater.status();
    let (label, enabled) = match &status {
        Status::Idle => ("Check for updates".to_string(), true),
        Status::Checking => ("Checking…".to_string(), false),
        Status::UpToDate => ("Up to date".to_string(), true),
        Status::Available(rel) => (format!("Install {}", rel.tag), true),
        Status::Installing => ("Installing…".to_string(), false),
        Status::Installed => ("Installed: restart your DAW".to_string(), false),
        Status::Failed(_) => ("Failed: open downloads".to_string(), true),
    };
    let mut resp = child.add_enabled(enabled, egui::Button::new(label));
    if let Status::Failed(e) = &status {
        resp = resp.on_hover_text(e);
    }
    if resp.clicked() {
        match status {
            Status::Available(rel) => updater.install(rel),
            Status::Failed(_) => updater.open_downloads(),
            _ => updater.check(),
        }
    }
    child.label(egui::RichText::new(crate::update::CURRENT.unwrap_or("dev build")).color(MUTED).size(11.0));
}

/// 5x7 dot-matrix glyphs (one byte per row, bit 4 = leftmost) for the display readouts.
fn glyph(c: char) -> [u8; 7] {
    match c {
        '0' => [14, 17, 19, 21, 25, 17, 14],
        '1' => [4, 12, 4, 4, 4, 4, 14],
        '2' => [14, 17, 1, 2, 4, 8, 31],
        '3' => [30, 1, 1, 14, 1, 1, 30],
        '4' => [2, 6, 10, 18, 31, 2, 2],
        '5' => [31, 16, 30, 1, 1, 17, 14],
        '6' => [6, 8, 16, 30, 17, 17, 14],
        '7' => [31, 1, 2, 4, 8, 8, 8],
        '8' => [14, 17, 17, 14, 17, 17, 14],
        '9' => [14, 17, 17, 15, 1, 2, 12],
        'A' => [14, 17, 17, 31, 17, 17, 17],
        'C' => [14, 17, 16, 16, 16, 17, 14],
        'D' => [30, 17, 17, 17, 17, 17, 30],
        'E' => [31, 16, 16, 30, 16, 16, 31],
        'L' => [16, 16, 16, 16, 16, 16, 31],
        'M' => [17, 27, 21, 21, 17, 17, 17],
        'P' => [30, 17, 17, 30, 16, 16, 16],
        'R' => [30, 17, 17, 30, 20, 18, 17],
        'S' => [15, 16, 16, 14, 1, 1, 30],
        'T' => [31, 4, 4, 4, 4, 4, 4],
        'Y' => [17, 17, 10, 4, 4, 4, 4],
        '.' => [0, 0, 0, 0, 0, 12, 12],
        _ => [0; 7],
    }
}

/// Draws `text` as dots, `dot` pixels apart. `right` aligns the text's right edge to `pos`.
fn dot_text(p: &egui::Painter, pos: Pos2, text: &str, dot: f32, right: bool, color: Color32) {
    let width = (text.chars().count() as f32 * 6.0 - 1.0) * dot;
    let x0 = if right { pos.x - width } else { pos.x };
    for (i, c) in text.chars().enumerate() {
        for (row, bits) in glyph(c.to_ascii_uppercase()).into_iter().enumerate() {
            for col in 0..5 {
                if bits & (16 >> col) != 0 {
                    let centre = pos2(x0 + (i * 6 + col) as f32 * dot + dot * 0.5, pos.y + row as f32 * dot + dot * 0.5);
                    p.circle_filled(centre, dot * 0.42, color);
                }
            }
        }
    }
}

/// Stereo output level meter.
fn paint_meter(p: &egui::Painter, r: Rect, levels: [f32; 2]) {
    const SEGMENTS: usize = 16;
    const RANGE_DB: f32 = 48.0;
    let w = (r.width() - 3.0) * 0.5;
    let h = r.height() / SEGMENTS as f32;
    for (ch, level) in levels.into_iter().enumerate() {
        let lit = ((1.0 + 20.0 * level.max(1e-6).log10() / RANGE_DB).clamp(0.0, 1.0) * SEGMENTS as f32).round() as usize;
        let x = r.left() + ch as f32 * (w + 3.0);
        for k in 0..SEGMENTS {
            let seg = Rect::from_min_size(pos2(x, r.bottom() - (k + 1) as f32 * h), vec2(w, h - 2.0));
            p.rect_filled(seg, 1.0, if k < lit { ACCENT } else { GRID });
        }
    }
    p.text(pos2(r.center().x, r.bottom() + 9.0), Align2::CENTER_CENTER, "OUT", font(10.0), MUTED);
}

/// What a drag on the decay graph is changing.
#[derive(Clone, Copy, PartialEq)]
enum Grab {
    PreDelay,
    Time,
    Damping,
}

fn distance_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// The damping frequency whose high-frequency decay time is closest to `target` seconds.
fn damping_for(target: f64, rt: f64, sr: f64) -> f32 {
    let (mut lo, mut hi) = (500.0f64, 20000.0f64);
    for _ in 0..30 {
        let mid = (lo * hi).sqrt();
        if engine::decay_time(rt, mid, HIGH_HZ, sr) < target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo * hi).sqrt() as f32
}

/// The decay preview, which can also be shaped with the mouse.
fn decay_graph(ui: &mut egui::Ui, setter: &ParamSetter, r: Rect, params: &PlateParams, st: &mut UiState, sr: f32) {
    let levels = st.levels;
    let p = ui.painter().clone();
    p.rect_filled(r, 8.0, VIZ_BG);
    p.rect_stroke(r.shrink(0.5), 8.0, Stroke::new(1.0, PANEL_EDGE), StrokeKind::Inside);

    let inner = r.shrink2(vec2(16.0, 12.0));
    let line2 = inner.top() + 22.0;
    let plot = Rect::from_min_max(pos2(inner.left(), line2 + 30.0), pos2(inner.right() - 36.0, inner.bottom() - 14.0));

    // time axis in whole steps, held still during a drag so the curve stays under the mouse
    let needed = params.predelay.value() * 0.001 + params.time.value() * 1.15;
    let (step, ticks) = st.drag.map(|(_, step, ticks)| (step, ticks)).unwrap_or_else(|| {
        let step = [0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0].into_iter().find(|s| needed / s <= 5.0).unwrap_or(10.0);
        (step, (needed / step).ceil().max(1.0) as usize)
    });
    let t_max = step * ticks as f32;
    let x = |t: f32| plot.left() + t / t_max * plot.width();
    let top = plot.top() + 2.0;

    let pd = params.predelay.value() * 0.001;
    let rt = params.time.value();
    let rt_high = engine::decay_time(rt as f64, params.damping.value() as f64, HIGH_HZ, sr as f64) as f32;

    let peak_pt = pos2(x(pd + 0.01), top);
    let end_pt = pos2(x(pd + rt), plot.bottom());
    let high_end_pt = pos2(x(pd + rt_high), plot.bottom());

    // 7 interactive nodes along the reverb curve (starting at the peak/start of the reverb)
    let pts: [(Grab, Pos2, Color32); 7] = [
        (Grab::PreDelay, peak_pt, ACCENT),
        (Grab::PreDelay, peak_pt.lerp(pos2(x(pd + rt), plot.bottom()), 0.14), ACCENT),
        (Grab::Damping, peak_pt.lerp(high_end_pt, 0.28), TEXT),
        (Grab::Time, peak_pt.lerp(end_pt, 0.40), ACCENT),
        (Grab::Damping, peak_pt.lerp(high_end_pt, 0.62), TEXT),
        (Grab::Time, peak_pt.lerp(end_pt, 0.72), ACCENT),
        (Grab::Time, peak_pt.lerp(end_pt, 0.90), ACCENT),
    ];

    let resp = ui
        .interact(plot.expand(8.0), egui::Id::unique("decay_graph"), Sense::click_and_drag())
        .on_hover_cursor(egui::CursorIcon::Crosshair);

    let grab_at = |pos: Pos2| {
        if let Some((g, _, _)) = pts
            .iter()
            .filter(|(_, pt, _)| pos.distance(*pt) <= 13.0)
            .min_by(|a, b| pos.distance(a.1).total_cmp(&pos.distance(b.1)))
        {
            return *g;
        }
        let to_high = distance_to_segment(pos, peak_pt, high_end_pt);
        let to_tail = distance_to_segment(pos, peak_pt, end_pt);
        if pos.x <= peak_pt.x + 10.0 {
            Grab::PreDelay
        } else if to_high < 9.0 && to_high < to_tail {
            Grab::Damping
        } else {
            Grab::Time
        }
    };
    let param_of = |g: Grab| match g {
        Grab::PreDelay => &params.predelay,
        Grab::Time => &params.time,
        Grab::Damping => &params.damping,
    };
    let apply = |g: Grab, pos: Pos2| {
        let t = (pos.x - plot.left()) / plot.width() * t_max;
        let pd_now = params.predelay.value() * 0.001;
        let depth = ((pos.y - top) / (plot.bottom() - top)).clamp(0.05, 1.0);
        let length = 0.01 + (t - pd_now - 0.01).max(0.0) / depth;
        let value = match g {
            Grab::PreDelay => (t * 1000.0).clamp(0.0, 250.0),
            Grab::Time => length.min(t_max - pd_now).clamp(0.1, 20.0),
            Grab::Damping => damping_for(length as f64, params.time.value() as f64, sr as f64),
        };
        setter.set_parameter(param_of(g), value);
    };

    if resp.drag_started() {
        let origin = ui.input(|i| i.pointer.press_origin());
        let origin = origin.map(|o| match ui.ctx().layer_transform_from_global(resp.layer_id) {
            Some(tr) => tr * o,
            None => o,
        });
        if let Some(pos) = origin.or(resp.interact_pointer_pos()) {
            let g = grab_at(pos);
            setter.begin_set_parameter(param_of(g));
            st.drag = Some((g, step, ticks));
        }
    }
    if let (Some((g, ..)), Some(pos)) = (st.drag, resp.interact_pointer_pos()) {
        apply(g, pos);
    }
    if resp.drag_stopped() {
        if let Some((g, ..)) = st.drag.take() {
            setter.end_set_parameter(param_of(g));
        }
    }
    if resp.clicked() || resp.double_clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let g = grab_at(pos);
            let param = param_of(g);
            setter.begin_set_parameter(param);
            if resp.double_clicked() {
                setter.set_parameter_normalized(param, param.default_normalized_value());
            } else {
                apply(g, pos);
            }
            setter.end_set_parameter(param);
        }
    }

    p.text(
        pos2(r.center().x, inner.top() + 8.0),
        Align2::CENTER_CENTER,
        "drag: start = pre-delay · tail = time · dashed = damping",
        font(10.0),
        MUTED,
    );

    // readouts
    let dot = 2.5;
    let line2 = inner.top() + 22.0;
    dot_text(&p, inner.left_top(), "PLATE", dot, false, ACCENT);
    dot_text(&p, pos2(inner.left(), line2), &format!("PRE {:.1} MS", pd * 1000.0), dot, false, ACCENT);
    dot_text(&p, inner.right_top(), "DECAY", dot, true, ACCENT);
    dot_text(&p, pos2(inner.right(), line2), &format!("{rt:.2} S"), dot, true, ACCENT);

    paint_meter(&p, Rect::from_min_max(pos2(inner.right() - 22.0, plot.top()), pos2(inner.right(), plot.bottom())), levels);

    for i in 0..=ticks {
        let t = step * i as f32;
        let align = if i == 0 { Align2::LEFT_CENTER } else if i == ticks { Align2::RIGHT_CENTER } else { Align2::CENTER_CENTER };
        let digits = if step < 0.5 { 2 } else { 1 };
        p.text(pos2(x(t), plot.bottom() + 9.0), align, format!("{t:.digits$} s"), font(10.0), MUTED);
    }
    for i in 1..4 {
        let yy = plot.top() + plot.height() * i as f32 / 4.0;
        p.line_segment([pos2(plot.left(), yy), pos2(plot.right(), yy)], Stroke::new(1.0, GRID));
    }

    let start = pos2(x(pd), plot.bottom());
    // filled tail, hatched with vertical lines
    let mut hx = peak_pt.x;
    while hx < end_pt.x {
        let t = (hx - peak_pt.x) / (end_pt.x - peak_pt.x);
        let top_y = peak_pt.y + t * (end_pt.y - peak_pt.y);
        p.line_segment([pos2(hx, top_y), pos2(hx, plot.bottom())], Stroke::new(1.5, ACCENT.gamma_multiply(0.30)));
        hx += 5.0;
    }
    fill_under(ui, &[peak_pt, end_pt], plot.bottom(), ACCENT.gamma_multiply(0.20), ACCENT.gamma_multiply(0.02));
    p.add(Shape::line(vec![pos2(plot.left(), plot.bottom()), start, peak_pt, end_pt, plot.right_bottom()], Stroke::new(1.6, ACCENT)));

    // high-frequency decay, shortened by the damping control
    let high = [peak_pt, high_end_pt];
    p.extend(Shape::dashed_line(&high, Stroke::new(1.4, TEXT.gamma_multiply(0.7)), 2.0, 3.0));

    let active_grab = st.drag.map(|(g, ..)| g);
    for (idx, (g, at, col)) in pts.iter().enumerate() {
        let hot = active_grab == Some(*g);
        let rad = if hot { 6.2 } else { 4.8 };
        p.circle_filled(*at, rad, if hot { *col } else { VIZ_BG });
        p.circle_stroke(*at, rad, Stroke::new(if hot { 2.0 } else { 1.6 }, *col));
        p.text(
            pos2(at.x, at.y - 10.0),
            Align2::CENTER_CENTER,
            &format!("{}", idx + 1),
            font(9.0),
            *col,
        );
    }

    let legend = pos2(plot.right(), plot.top() + 6.0);
    let a = p.text(legend, Align2::RIGHT_CENTER, "HIGH (8 kHz)", font(10.0), MUTED);
    p.extend(Shape::dashed_line(
        &[pos2(a.left() - 24.0, legend.y), pos2(a.left() - 6.0, legend.y)],
        Stroke::new(1.4, TEXT.gamma_multiply(0.7)),
        2.0,
        3.0,
    ));
}

// ---------------------------------------------------------------------------------------------
// spectrum + graphical EQ

struct Axes {
    plot: Rect,
}

impl Axes {
    fn x_of(&self, f: f32) -> f32 {
        let (lo, hi) = (FREQ_MIN as f32, FREQ_MAX as f32);
        self.plot.left() + (f / lo).ln() / (hi / lo).ln() * self.plot.width()
    }
    fn f_of(&self, x: f32) -> f32 {
        let (lo, hi) = (FREQ_MIN as f32, FREQ_MAX as f32);
        lo * (hi / lo).powf(((x - self.plot.left()) / self.plot.width()).clamp(0.0, 1.0))
    }
    fn eq_y(&self, db: f32) -> f32 {
        self.plot.center().y - db / GAIN_RANGE_DB as f32 * self.plot.height() * 0.5
    }
    fn db_of_y(&self, y: f32) -> f32 {
        (self.plot.center().y - y) / (self.plot.height() * 0.5) * GAIN_RANGE_DB as f32
    }
    fn spec_y(&self, db: f32) -> f32 {
        let t = ((db - SPEC_DB_MIN) / -SPEC_DB_MIN).clamp(0.0, 1.0);
        self.plot.bottom() - t * self.plot.height()
    }
}

fn set_f(setter: &ParamSetter, p: &FloatParam, v: f32) {
    setter.begin_set_parameter(p);
    setter.set_parameter(p, v);
    setter.end_set_parameter(p);
}

fn eq_graph(ui: &mut egui::Ui, setter: &ParamSetter, r: Rect, params: &PlateParams, st: &mut UiState, sr: f32) {
    ui.painter().rect_filled(r, 8.0, VIZ_BG);
    ui.painter().rect_stroke(r.shrink(0.5), 8.0, Stroke::new(1.0, PANEL_EDGE), StrokeKind::Inside);

    let mut plot = r.shrink2(vec2(12.0, 12.0));
    plot.max.x -= 30.0; // room for the EQ dB labels
    plot.max.y -= 12.0; // room for the frequency labels
    let ax = Axes { plot };
    let eq_on = params.eq_on.load(Ordering::Relaxed);

    // grid + labels
    {
        let p = ui.painter();
        for f in [50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0] {
            let xx = ax.x_of(f);
            p.line_segment([pos2(xx, plot.top()), pos2(xx, plot.bottom())], Stroke::new(1.0, GRID));
            let label = if f >= 1000.0 { format!("{}k", f / 1000.0) } else { format!("{f}") };
            p.text(pos2(xx, plot.bottom() + 8.0), Align2::CENTER_CENTER, label, font(10.0), MUTED);
        }
        for db in [-18, -12, -6, 0, 6, 12, 18] {
            let yy = ax.eq_y(db as f32);
            let c = if db == 0 { PANEL_EDGE } else { GRID };
            p.line_segment([pos2(plot.left(), yy), pos2(plot.right(), yy)], Stroke::new(1.0, c));
            p.text(pos2(plot.right() + 5.0, yy), Align2::LEFT_CENTER, format!("{db:+}"), font(10.0), MUTED);
        }
    }

    // spectra: input outline + wet (post-EQ) filled
    let cols = (plot.width() / 2.0) as usize;
    let trace = |a: &Analyzer| -> Vec<Pos2> {
        (0..=cols)
            .map(|i| {
                let x0 = plot.left() + plot.width() * i as f32 / cols as f32;
                let x1 = plot.left() + plot.width() * (i as f32 + 1.0) / cols as f32;
                let db = a.level_db(ax.f_of(x0), ax.f_of(x1.min(plot.right())), sr);
                pos2(x0, ax.spec_y(db))
            })
            .collect()
    };
    let wet = trace(&st.wet);
    fill_under(ui, &wet, plot.bottom(), ACCENT.gamma_multiply(0.38), ACCENT.gamma_multiply(0.02));
    ui.painter().add(Shape::line(wet, Stroke::new(1.0, ACCENT.gamma_multiply(0.85))));
    let inp = trace(&st.input);
    ui.painter().add(Shape::line(inp, Stroke::new(1.0, TEXT.gamma_multiply(0.45))));

    // EQ response curve
    let bands: [BandParams; NUM_BANDS] = std::array::from_fn(|i| params.eq_bands[i].band());
    let curve: Vec<Pos2> = (0..=cols)
        .map(|i| {
            let f = ax.f_of(plot.left() + plot.width() * i as f32 / cols as f32);
            let db = eq::response_db(&bands, f as f64, sr as f64) as f32;
            pos2(plot.left() + plot.width() * i as f32 / cols as f32, ax.eq_y(db.clamp(-GAIN_RANGE_DB as f32, GAIN_RANGE_DB as f32)))
        })
        .collect();
    let curve_col = if eq_on { TEXT } else { MUTED.gamma_multiply(0.6) };
    ui.painter().add(Shape::line(curve.clone(), Stroke::new(5.0, curve_col.gamma_multiply(0.12))));
    ui.painter().add(Shape::line(curve, Stroke::new(1.8, curve_col)));

    // draggable band nodes
    for i in 0..NUM_BANDS {
        let b = &params.eq_bands[i];
        let c = pos2(ax.x_of(b.freq.value()), ax.eq_y(b.gain.value()));
        let hit = Rect::from_center_size(c, vec2(22.0, 22.0));
        let resp = ui.interact(hit, egui::Id::unique(("eq_node", i)), Sense::click_and_drag());

        if resp.drag_started() || resp.clicked() {
            st.selected = i;
        }
        if resp.drag_started() {
            setter.begin_set_parameter(&b.freq);
            setter.begin_set_parameter(&b.gain);
        }
        if resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let f = ax.f_of(pos.x).clamp(FREQ_MIN as f32, FREQ_MAX as f32);
                let g = ax.db_of_y(pos.y).clamp(-GAIN_RANGE_DB as f32, GAIN_RANGE_DB as f32);
                setter.set_parameter(&b.freq, f);
                setter.set_parameter(&b.gain, (g * 10.0).round() / 10.0);
            }
        }
        if resp.drag_stopped() {
            setter.end_set_parameter(&b.freq);
            setter.end_set_parameter(&b.gain);
        }
        if resp.double_clicked() {
            set_f(setter, &b.gain, 0.0);
        }
        if resp.hovered() {
            let scroll = wheel(ui);
            if scroll != 0.0 {
                st.selected = i;
                let q = (b.q.value() * (scroll * 0.2).exp()).clamp(eq::Q_MIN as f32, eq::Q_MAX as f32);
                set_f(setter, &b.q, q);
            }
        }

        let sel = st.selected == i;
        let col = if eq_on { ACCENT } else { MUTED };
        let p = ui.painter();
        if sel || resp.hovered() {
            p.circle_filled(c, 12.0, col.gamma_multiply(0.18));
        }
        p.circle_filled(c, 7.5, if sel { col } else { VIZ_BG });
        p.circle_stroke(c, 7.5, Stroke::new(1.5, col));
        p.text(c, Align2::CENTER_CENTER, format!("{}", i + 1), font(10.0), if sel { VIZ_BG } else { col });
    }

    // legend
    let p = ui.painter();
    p.text(pos2(plot.left() + 4.0, plot.top() + 4.0), Align2::LEFT_TOP, "WET (post-EQ)", font(10.0), ACCENT);
    p.text(pos2(plot.left() + 92.0, plot.top() + 4.0), Align2::LEFT_TOP, "INPUT", font(10.0), TEXT.gamma_multiply(0.6));
    p.text(
        pos2(plot.right() - 4.0, plot.top() + 4.0),
        Align2::RIGHT_TOP,
        format!("{:.0} … 0 dBFS", SPEC_DB_MIN.max(FLOOR_DB)),
        font(10.0),
        MUTED,
    );
}

fn band_strip(ui: &mut egui::Ui, setter: &ParamSetter, r: Rect, params: &PlateParams, selected: usize) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.spacing_mut().item_spacing.x = 10.0;

    let mut on = params.eq_on.load(Ordering::Relaxed);
    if child.checkbox(&mut on, "REVERB EQ").changed() {
        params.eq_on.store(on, Ordering::Relaxed);
    }
    child.separator();

    let b = &params.eq_bands[selected];
    let kind = match BAND_KINDS[selected] {
        eq::BandKind::LowShelf => "LOW SHELF",
        eq::BandKind::Peak => "PEAK",
        eq::BandKind::HighShelf => "HIGH SHELF",
    };
    child.label(egui::RichText::new(format!("BAND {}  {}", selected + 1, kind)).color(ACCENT).size(11.0));

    let mut f = b.freq.value();
    let f_speed = (f * 0.01).max(0.5);
    if child
        .add(egui::DragValue::new(&mut f).range(FREQ_MIN as f32..=FREQ_MAX as f32).speed(f_speed).suffix(" Hz").max_decimals(0))
        .changed()
    {
        set_f(setter, &b.freq, f);
    }
    let mut g = b.gain.value();
    if child
        .add(egui::DragValue::new(&mut g).range(-GAIN_RANGE_DB as f32..=GAIN_RANGE_DB as f32).speed(0.1).suffix(" dB").max_decimals(1))
        .changed()
    {
        set_f(setter, &b.gain, g);
    }
    let mut q = b.q.value();
    if child
        .add(egui::DragValue::new(&mut q).range(eq::Q_MIN as f32..=eq::Q_MAX as f32).speed(0.02).prefix("Q ").max_decimals(2))
        .changed()
    {
        set_f(setter, &b.q, q);
    }
    child.label(egui::RichText::new("drag nodes · scroll = Q · double-click = reset gain").color(MUTED).size(10.0));
}

// ---------------------------------------------------------------------------------------------
// knobs

fn knob_panel(ui: &mut egui::Ui, setter: &ParamSetter, r: Rect, title: &str, knobs: &[(&FloatParam, &str)]) {
    // the CHARACTER panel already has its frame, which also holds the slider
    if title != "CHARACTER" {
        panel_frame(ui, r);
    }
    let p = ui.painter();
    p.text(pos2(r.left() + 14.0, r.top() + 15.0), Align2::LEFT_CENTER, title, font(10.5), ACCENT.gamma_multiply(0.9));
    p.line_segment(
        [pos2(r.left() + 14.0, r.top() + 26.0), pos2(r.right() - 14.0, r.top() + 26.0)],
        Stroke::new(1.0, PANEL_EDGE),
    );
    let inner = Rect::from_min_max(pos2(r.left() + 10.0, r.top() + 30.0), pos2(r.right() - 10.0, r.bottom() - 6.0));
    let w = inner.width() / knobs.len() as f32;
    for (i, (param, label)) in knobs.iter().enumerate() {
        let cell = Rect::from_min_size(pos2(inner.left() + w * i as f32, inner.top()), vec2(w, inner.height()));
        knob(ui, setter, *param, cell, label);
    }
}

/// A horizontal slider: click or drag to set, scroll to nudge, double-click to reset.
fn slider(ui: &mut egui::Ui, setter: &ParamSetter, param: &FloatParam, r: Rect, label: &str) {
    let track = Rect::from_min_max(pos2(r.left() + 66.0, r.center().y - 3.0), pos2(r.right() - 46.0, r.center().y + 3.0));
    let area = Rect::from_min_max(pos2(track.left() - 8.0, r.top()), pos2(track.right() + 8.0, r.bottom()));
    let resp = ui.interact(area, egui::Id::unique(("slider", param.name())), Sense::click_and_drag());
    if resp.drag_started() {
        setter.begin_set_parameter(param);
    }
    if let (true, Some(pos)) = (resp.dragged(), resp.interact_pointer_pos()) {
        setter.set_parameter_normalized(param, ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0));
    }
    if resp.drag_stopped() {
        setter.end_set_parameter(param);
    }
    let mut one_shot = None;
    if resp.double_clicked() {
        one_shot = Some(param.default_normalized_value());
    } else if let (true, Some(pos)) = (resp.clicked(), resp.interact_pointer_pos()) {
        one_shot = Some((pos.x - track.left()) / track.width());
    } else if resp.hovered() {
        let scroll = wheel(ui);
        if scroll != 0.0 {
            one_shot = Some(param.unmodulated_normalized_value() + scroll * 0.02);
        }
    }
    if let Some(v) = one_shot {
        setter.begin_set_parameter(param);
        setter.set_parameter_normalized(param, v.clamp(0.0, 1.0));
        setter.end_set_parameter(param);
    }

    let v = param.unmodulated_normalized_value();
    let handle = pos2(track.left() + v * track.width(), track.center().y);
    let p = ui.painter();
    p.text(r.left_center(), Align2::LEFT_CENTER, label, font(11.0), MUTED);
    p.rect_filled(track, 3.0, Color32::from_rgb(0x2b, 0x2f, 0x36));
    p.rect_filled(Rect::from_min_max(track.min, pos2(handle.x, track.max.y)), 3.0, ACCENT);
    p.circle_filled(handle, 7.0, ACCENT);
    p.circle_filled(handle, 3.0, VIZ_BG);
    let value = param.normalized_value_to_string(v, true);
    p.text(r.right_center(), Align2::RIGHT_CENTER, value, font(12.0), TEXT);
}

fn knob(ui: &mut egui::Ui, setter: &ParamSetter, param: &FloatParam, cell: Rect, label: &str) {
    let label_r = Rect::from_min_size(cell.min, vec2(cell.width(), 14.0));
    let value_r = Rect::from_min_max(pos2(cell.left(), cell.bottom() - 16.0), cell.max);
    let knob_r = Rect::from_min_max(pos2(cell.left(), label_r.bottom() + 2.0), pos2(cell.right(), value_r.top()));
    let d = knob_r.width().min(knob_r.height());
    let area = Rect::from_center_size(knob_r.center(), vec2(d, d));

    let resp = ui.interact(area, egui::Id::unique(("knob", param.name())), Sense::click_and_drag());
    let fine = ui.input(|i| i.modifiers.shift);
    if resp.drag_started() {
        setter.begin_set_parameter(param);
    }
    if resp.dragged() {
        let dy = -resp.drag_delta().y / if fine { 1200.0 } else { 220.0 };
        let v = (param.unmodulated_normalized_value() + dy).clamp(0.0, 1.0);
        setter.set_parameter_normalized(param, v);
    }
    if resp.drag_stopped() {
        setter.end_set_parameter(param);
    }
    if resp.double_clicked() {
        setter.begin_set_parameter(param);
        setter.set_parameter_normalized(param, param.default_normalized_value());
        setter.end_set_parameter(param);
    }
    if resp.hovered() {
        let scroll = wheel(ui);
        if scroll != 0.0 {
            let step = scroll * if fine { 0.002 } else { 0.02 };
            setter.begin_set_parameter(param);
            setter.set_parameter_normalized(param, (param.unmodulated_normalized_value() + step).clamp(0.0, 1.0));
            setter.end_set_parameter(param);
        }
    }

    // drawing
    let p = ui.painter();
    p.text(label_r.center(), Align2::CENTER_CENTER, label, font(11.0), MUTED);
    let value = param.normalized_value_to_string(param.unmodulated_normalized_value(), true);
    p.text(value_r.center(), Align2::CENTER_CENTER, value, font(12.0), TEXT);

    let c = area.center();
    let r = d * 0.5 - 3.0;
    let track_w = (r * 0.11).max(3.0);
    let arc_r = r - track_w * 0.5;
    let (a0, a1) = (PI * 1.2, PI * 2.8);
    let pos = param.unmodulated_normalized_value();
    let ang = a0 + pos * (a1 - a0);
    let pt = |a: f32, rad: f32| pos2(c.x + rad * a.sin(), c.y - rad * a.cos());
    let arc = |from: f32, to: f32| -> Vec<Pos2> {
        let n = (((to - from).abs() / 0.05) as usize).max(2);
        (0..=n).map(|i| pt(from + (to - from) * i as f32 / n as f32, arc_r)).collect()
    };
    let hot = resp.hovered() || resp.dragged();
    p.add(Shape::line(arc(a0, a1), Stroke::new(track_w, Color32::from_rgb(0x2b, 0x2f, 0x36))));
    if pos > 0.001 {
        p.add(Shape::line(arc(a0, ang), Stroke::new(track_w + 6.0, ACCENT.gamma_multiply(if hot { 0.32 } else { 0.20 }))));
        p.add(Shape::line(arc(a0, ang), Stroke::new(track_w, ACCENT)));
    }
    let br = r - track_w * 2.4;
    p.circle_filled(c + vec2(0.0, 3.0), br, Color32::from_black_alpha(115));
    p.circle_filled(c, br, Color32::from_rgb(0x3a, 0x3e, 0x46));
    p.circle_stroke(c, br, Stroke::new(1.0, Color32::from_white_alpha(50)));
    p.circle_filled(c, br * 0.6, Color32::from_rgb(0x24, 0x27, 0x2c));
    p.line_segment([pt(ang, br * 0.42), pt(ang, br * 0.92)], Stroke::new(3.2, ACCENT));
}
