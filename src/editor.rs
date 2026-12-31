//! egui editor: decay preview, spectrum + 5-band graphical reverb EQ, and the knob panels.
use crate::engine;
use crate::eq::{self, BandParams, BAND_KINDS, FREQ_MAX, FREQ_MIN, GAIN_RANGE_DB, NUM_BANDS};
use crate::preset;
use crate::spectrum::Analyzer;
use crate::standalone::{self, Devices, OnOpen, Session, Settings};
use crate::update::{Status, Updater};
use crate::{PlateParams, Shared};
use nice_plug::context::gui::GuiContext;
use nice_plug::editor::dpi::{LogicalSize, PhysicalSize, Size};
use nice_plug::editor::ResizeHint;
use nice_plug::prelude::*;
use nice_plug::params::internals::ParamPtr;
use egui::{
    self, emath::TSTransform, epaint::{shape_transform::adjust_colors, StrokeKind}, pos2, vec2, Align2, Color32, FontId, Mesh, Pos2, Rect, Sense, Shape,
    Stroke,
};
use nice_plug_egui::{create_egui_editor, EguiEditor, EguiNiceSettings, Frame, NiceEguiApp, RepaintNotifier};
use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

// A hardware faceplate: enamel panel, black knobs, dark display windows.
struct Palette {
    bg: Color32,    // faceplate
    panel: Color32, // buttons and fields
    field: Color32,
    rule: Color32,
    ink: Color32,
    ink_soft: Color32,
    knob: Color32,
    knob_hot: Color32,
    knob_cap: Color32,
}

const fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

const DARK_PALETTE: Palette = Palette {
    bg: rgb(0x2a2825),
    panel: rgb(0x37342f),
    field: rgb(0x1f1d1a),
    rule: rgb(0x615b4f),
    ink: rgb(0xe8e2d3),
    ink_soft: rgb(0xada595),
    knob: rgb(0x100f0d),
    knob_hot: rgb(0x4d483e),
    knob_cap: rgb(0x1f1d19),
};

const LIGHT_PALETTE: Palette = Palette {
    bg: rgb(0xc3beb2),
    panel: rgb(0xd9d5cb),
    field: rgb(0xe9e6de),
    rule: rgb(0x8a8373),
    ink: rgb(0x1f1d19),
    ink_soft: rgb(0x494439),
    knob: rgb(0x1f1d19),
    knob_hot: rgb(0x494439),
    knob_cap: rgb(0x2f2c26),
};

static DARK: AtomicBool = AtomicBool::new(true);

fn pal() -> &'static Palette {
    if DARK.load(Ordering::Relaxed) { &DARK_PALETTE } else { &LIGHT_PALETTE }
}

fn theme_file() -> Option<std::path::PathBuf> {
    preset::config_dir().map(|d| d.join("theme"))
}

/// Dark unless the user chose light.
fn load_theme() {
    let light = theme_file().and_then(|f| std::fs::read_to_string(f).ok()).is_some_and(|t| t.trim() == "light");
    DARK.store(!light, Ordering::Relaxed);
}

fn toggle_theme(ctx: &egui::Context) {
    let dark = !DARK.load(Ordering::Relaxed);
    DARK.store(dark, Ordering::Relaxed);
    if let Some(file) = theme_file() {
        // not being able to remember the choice is harmless
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, if dark { "dark" } else { "light" });
    }
    setup_visuals(ctx);
}

const LAMP: Color32 = Color32::from_rgb(0xa8, 0x3a, 0x26);
const VIZ_BG: Color32 = Color32::from_rgb(0x1a, 0x18, 0x15);
const TRACE: Color32 = Color32::from_rgb(0xee, 0xe9, 0xdc);
const SIGNAL: Color32 = Color32::from_rgb(0xc4, 0xa0, 0x52);
const VIZ_MUTED: Color32 = Color32::from_rgb(0x94, 0x8c, 0x7a);
const GRID: Color32 = Color32::from_rgb(0x2e, 0x2a, 0x23);
const AXIS: Color32 = Color32::from_rgb(0x4b, 0x45, 0x37);
const SPEC_DB_MIN: f32 = -90.0;
/// Bottom of the decay graph's level axis.
const DECAY_DB_MIN: f32 = -60.0;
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

/// A one-shot edit whose host gesture is still open.
struct Held(ParamPtr, Instant);
// SAFETY: the pointer targets `PlateParams`, which the editor keeps alive, and is only used on the GUI thread.
unsafe impl Send for Held {}
unsafe impl Sync for Held {}

/// Cubase drops an edit that begins and ends before it has taken the value, so the gesture stays
/// open for a moment. `release` ends it.
fn edit(setter: &ParamSetter, held: &mut Vec<Held>, p: &FloatParam, normalized: f32) {
    let ptr = p.as_ptr();
    // SAFETY: `ptr` comes from a live parameter, and values are stored atomically.
    unsafe {
        match held.iter_mut().find(|h| h.0 == ptr) {
            Some(h) => h.1 = Instant::now(),
            None => {
                setter.raw_context.raw_begin_set_parameter(ptr);
                held.push(Held(ptr, Instant::now()));
            }
        }
        setter.raw_context.raw_set_parameter_normalized(ptr, normalized);
        ptr._internal_set_normalized_value(normalized);
    }
}

fn release(setter: &ParamSetter, held: &mut Vec<Held>, all: bool) {
    held.retain(|h| {
        let done = all || h.1.elapsed().as_millis() >= 300;
        if done {
            // SAFETY: see `Held`.
            unsafe { setter.raw_context.raw_end_set_parameter(h.0) };
        }
        !done
    });
}

struct UiState {
    held: Vec<Held>,
    wet: Analyzer,
    input: Analyzer,
    selected: usize,
    /// Selected node on the reverb graph.
    node: usize,
    last_frame: Instant,
    updater: Updater,
    /// Output meter levels (linear), with a falling ballistic.
    levels: [f32; 2],
    /// Text being typed while saving a preset.
    naming: Option<String>,
    preset_error: Option<String>,
    /// Active drag on the decay graph, with the time axis (step, ticks) it started on.
    drag: Option<(Grab, f32, usize)>,
    /// A text field had the keyboard on the previous frame.
    typing: bool,
    /// Present while the settings page is open (standalone only).
    settings: Option<SettingsPage>,
    /// Power state last written to the settings file.
    saved_power: Option<bool>,
    restored: bool,
}

struct SettingsPage {
    saved: Settings,
    devices: Devices,
    /// Audio choice not yet applied.
    source: String,
    output: String,
    error: Option<String>,
}

impl SettingsPage {
    fn open() -> Self {
        let saved = Settings::load();
        SettingsPage {
            devices: standalone::hooks().map(|h| (h.devices)()).unwrap_or_default(),
            source: saved.source.clone(),
            output: saved.output.clone(),
            saved,
            error: None,
        }
    }
}

impl UiState {
    fn new() -> Self {
        UiState {
        held: Vec::new(),
        wet: Analyzer::new(),
        input: Analyzer::new(),
        selected: 1,
        node: 1,
        last_frame: Instant::now(),
        updater: Updater::default(),
        levels: [0.0; 2],
        naming: None,
        preset_error: None,
        drag: None,
        typing: false,
        settings: None,
        saved_power: None,
        restored: false,
        }
    }
}

pub type PlateEditor = EguiEditor<App>;

pub fn create(params: Arc<PlateParams>, shared: Arc<Shared>) -> Option<PlateEditor> {
    let st = UiState::new();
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
        load_theme();
        setup_visuals(&ctx);
        self.gui = Some(gui);
        if let Some(hooks) = standalone::hooks() {
            let settings = Settings::load();
            self.params.power_on.store(settings.initial_power(), Ordering::Relaxed);
            standalone::set_power_switch(self.params.power_on.clone());
            (hooks.tray)(settings.tray);
        }
        Ok(())
    }

    fn editor_closed(&mut self) {
        if let Some(gui) = &self.gui {
            release(&gui.param_setter(), &mut self.st.held, true);
        }
        self.gui = None;
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut Frame) {
        self.draw(ui);
    }
}

impl App {
    fn draw(&mut self, ui: &mut egui::Ui) {
        let Some(gui) = self.gui.clone() else { return };
        let setter = &gui.param_setter();
        let App { params, shared, st, .. } = self;
        // a new press ends earlier gestures first, so they never overlap a drag
        release(setter, &mut st.held, ui.input(|i| i.pointer.any_pressed()));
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
        if standalone::hooks().is_some() {
            if !st.restored {
                st.restored = true;
                if let Some(session) = standalone::take_session() {
                    preset::apply(&session.values, params, |p, v| edit(setter, &mut st.held, p, v));
                    params.reverb_on.store(session.reverb_on, Ordering::Relaxed);
                    params.power_on.store(session.power_on, Ordering::Relaxed);
                    if let Ok(mut n) = params.preset_name.write() {
                        *n = session.preset;
                    }
                }
            }
            let power = params.power_on.load(Ordering::Relaxed);
            if st.saved_power != Some(power) {
                st.saved_power = Some(power);
                standalone::remember_power(power);
            }
        }
        let on = params.enabled();
        // keep the spectrum moving
        ui.ctx().request_repaint();

        // fit the fixed-size canvas into the window, centred
        let screen = ui.ctx().content_rect();
        let canvas = Rect::from_min_size(Pos2::ZERO, vec2(WIDTH as f32, HEIGHT as f32));
        let scale = (screen.width() / canvas.width()).min(screen.height() / canvas.height());
        let offset = screen.min.to_vec2() + (screen.size() - canvas.size() * scale) * 0.5;
        let layer = egui::LayerId::new(egui::Order::Middle, egui::Id::unique("canvas"));
        ui.painter().rect_filled(screen, 0.0, pal().bg);
        ui.ctx().set_transform_layer(layer, TSTransform::new(offset, scale));
        let mut canvas_ui = ui.new_child(egui::UiBuilder::new().layer_id(layer).max_rect(canvas));
        canvas_ui.set_clip_rect(canvas);
        {
                    let ui = &mut canvas_ui;
                    let mut r = canvas.shrink(14.0);
                    let header = take_top(&mut r, 44.0);
                    take_top(&mut r, 6.0);
                    let page = r;
                    let show_settings = st.settings.is_some();
                    // left: displays and EQ; right: knobs
                    let (mut left, mut right) = split_h(r, 0.61, 10.0);
                    let viz = take_top(&mut left, 178.0);
                    take_top(&mut left, 6.0);
                    let viz_strip = take_top(&mut left, 26.0);
                    take_top(&mut left, 8.0);
                    let strip_h = 26.0;
                    let graph_h = left.height() - strip_h - 6.0;
                    let graph = take_top(&mut left, graph_h);
                    take_top(&mut left, 6.0);
                    let strip = take_top(&mut left, strip_h);
                    let panel_h = (right.height() - 16.0) / 3.0;
                    let row0 = take_top(&mut right, panel_h);
                    take_top(&mut right, 8.0);
                    let row1 = take_top(&mut right, panel_h);
                    take_top(&mut right, 8.0);
                    let row2 = take_top(&mut right, panel_h);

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
                    let presets = Rect::from_min_max(pos2(header.left() + 190.0, header.top()), pos2(header.right() - 460.0, header.bottom()));
                    let meter = Rect::from_min_size(pos2(header.right() - 450.0, header.center().y - 8.0), vec2(150.0, 16.0));
                    paint_meter(ui.painter(), meter, st.levels);
                    preset_bar(ui, setter, presets, params, st);
                    if !show_settings {
                        decay_graph(ui, setter, viz, &*params, st, sr);
                        reverb_strip(ui, setter, viz_strip, &*params, st);
                        eq_graph(ui, setter, graph, &*params, st, sr);
                        band_strip(ui, setter, strip, &*params, st);

                        knob_panel(
                            ui,
                            setter,
                            &mut st.held,
                            row0,
                            "Space",
                            &[(&params.predelay, "Pre-delay"), (&params.time, "Time"), (&params.mix, "Mix")],
                        );
                        knob_panel(
                            ui,
                            setter,
                            &mut st.held,
                            row1,
                            "Character",
                            &[
                                (&params.diffusion, "Diffusion"),
                                (&params.density, "Density"),
                                (&params.modulation, "Motion"),
                                (&params.width, "Width"),
                            ],
                        );
                        knob_panel(
                            ui,
                            setter,
                            &mut st.held,
                            row2,
                            "Tone",
                            &[
                                (&params.damping, "Damping"),
                                (&params.bandwidth, "Bandwidth"),
                                (&params.deess, "De-ess"),
                                (&params.lowcut, "Low cut"),
                                (&params.highcut, "High cut"),
                            ],
                        );
                    }

                    let ui = ui_top;
                    if !on {
                        grey_out(ui);
                    }
                    let mut top = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
                    if show_settings {
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(page.shrink(10.0)));
                        settings_page(&mut child, params, st);
                    }
                    power_button(&mut top, power, params);
                    update_button(&mut top, header, st);
        }
        resize_corner(ui, screen);

        // Give the keyboard back to the DAW after a click or after typing, so its shortcuts work.
        let typing = ui.ctx().egui_wants_keyboard_input();
        let clicked = ui.input(|i| i.pointer.any_released());
        if !typing && (clicked || st.typing) {
            release_keyboard();
        }
        st.typing = typing;
    }
}

fn setup_visuals(ctx: &egui::Context) {
    let dark = DARK.load(Ordering::Relaxed);
    let (theme, mut v) = if dark {
        (egui::Theme::Dark, egui::Visuals::dark())
    } else {
        (egui::Theme::Light, egui::Visuals::light())
    };
    v.panel_fill = pal().bg;
    v.window_fill = pal().panel;
    v.override_text_color = Some(pal().ink);
    v.extreme_bg_color = pal().field;
    v.selection.bg_fill = SIGNAL.gamma_multiply(0.6);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = 2.0.into();
        w.bg_fill = pal().panel;
        w.weak_bg_fill = pal().panel;
        w.bg_stroke = Stroke::new(1.0, pal().rule);
    }
    v.widgets.hovered.weak_bg_fill = v.extreme_bg_color;
    v.widgets.hovered.bg_fill = v.extreme_bg_color;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, pal().rule);
    ctx.set_theme(theme);
    ctx.set_visuals_of(theme, v);
}

/// Windows delivers keys to the focused window only, so ignoring them is not enough: move the
/// focus from the editor to the host's window. Other systems pass ignored keys on.
fn release_keyboard() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GA_ROOT};
        // SAFETY: plain Win32 calls on the GUI thread; a null handle is checked.
        unsafe {
            let focused = GetFocus();
            if !focused.is_null() {
                SetFocus(GetAncestor(focused, GA_ROOT));
            }
        }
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

fn power_button(ui: &mut egui::Ui, r: Rect, params: &PlateParams) {
    let on = params.enabled();
    let bypassed = params.bypass.value();
    let area = Rect::from_center_size(r.center(), vec2(32.0, 32.0));
    let tip = if bypassed {
        "Bypassed by your DAW. Turn the bypass off there."
    } else if on {
        "Turn off"
    } else {
        "Turn on"
    };
    let resp = ui.interact(area, egui::Id::unique("power"), Sense::click()).on_hover_text(tip);
    if resp.clicked() && !bypassed {
        params.power_on.store(!on, Ordering::Relaxed);
    }
    let c = area.center();
    let p = ui.painter();
    p.circle_filled(c, 15.0, if resp.hovered() { pal().knob_hot } else { pal().knob });
    let col = if on { Color32::from_rgb(0xf0, 0x6a, 0x4b) } else { VIZ_MUTED };
    let arc: Vec<Pos2> = (0..=32)
        .map(|i| {
            let a = PI * 0.22 + i as f32 / 32.0 * PI * 1.56;
            pos2(c.x + 7.5 * a.sin(), c.y - 7.5 * a.cos())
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
        ui.colored_label(LAMP, "!").on_hover_text(e);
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
                preset::apply(&values, params, |p, v| edit(setter, &mut st.held, p, v));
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
    ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Plate Reverb", font(23.0), pal().ink);
}

fn update_button(ui: &mut egui::Ui, r: Rect, st: &mut UiState) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::right_to_left(egui::Align::Center)));
    if standalone::hooks().is_some() && gear_button(&mut child, st.settings.is_some()) {
        st.settings = match st.settings {
            Some(_) => None,
            None => Some(SettingsPage::open()),
        };
    }
    let updater = &st.updater;
    let status = updater.status();
    let (label, enabled) = match &status {
        Status::Idle => ("Check for updates".to_string(), true),
        Status::Checking => ("Checking…".to_string(), false),
        Status::UpToDate => ("Up to date".to_string(), true),
        Status::Available(rel) => (format!("Install {}", rel.tag), true),
        Status::Installing => ("Installing…".to_string(), false),
        Status::Installed => ("Installed: restart to use it".to_string(), false),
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
    child.label(egui::RichText::new(crate::update::CURRENT.unwrap_or("dev build")).color(pal().ink_soft).size(11.0));
    let other = if DARK.load(Ordering::Relaxed) { "Light" } else { "Dark" };
    if child.button(other).clicked() {
        toggle_theme(child.ctx());
    }
}

fn gear_button(ui: &mut egui::Ui, open: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    let resp = resp.on_hover_text(if open { "Close settings" } else { "Settings" });
    let c = r.center();
    let col = if open || resp.hovered() { SIGNAL } else { pal().ink_soft };
    let p = ui.painter();
    p.circle_stroke(c, 6.0, Stroke::new(3.0, col));
    for i in 0..8 {
        let a = i as f32 / 8.0 * 2.0 * PI;
        let dir = vec2(a.cos(), a.sin());
        p.line_segment([c + dir * 6.5, c + dir * 10.0], Stroke::new(3.0, col));
    }
    resp.clicked()
}

fn device_list(ui: &mut egui::Ui, id: &str, chosen: &mut String, list: &[(String, String)]) {
    let label = list
        .iter()
        .find(|(value, _)| value == chosen)
        .map_or_else(|| format!("{chosen} (not available)"), |(_, label)| label.clone());
    egui::ComboBox::from_id_salt(id).width(420.0).selected_text(label).show_ui(ui, |ui| {
        for (value, label) in list {
            ui.selectable_value(chosen, value.clone(), label.as_str());
        }
    });
}

fn settings_page(ui: &mut egui::Ui, params: &PlateParams, st: &mut UiState) {
    let Some(page) = &mut st.settings else { return };
    ui.spacing_mut().item_spacing.y = 10.0;

    ui.heading("Audio");
    ui.label("Source");
    device_list(ui, "source", &mut page.source, &page.devices.sources);
    ui.label("Play through");
    device_list(ui, "output", &mut page.output, &page.devices.outputs);
    ui.label(if cfg!(target_os = "linux") {
        "A program is listed while it is playing. Use headphones with a microphone."
    } else {
        "Capturing programs or speakers is only available on Linux. Use headphones with a microphone."
    });
    ui.horizontal(|ui| {
        let changed = page.source != page.saved.source || page.output != page.saved.output;
        if ui.add_enabled(changed, egui::Button::new("Apply and restart")).clicked() {
            let mut settings = Settings::load();
            settings.source = page.source.clone();
            settings.output = page.output.clone();
            settings.save();
            let session = Session {
                values: preset::capture(params),
                preset: params.preset_name.read().map(|n| n.clone()).unwrap_or_default(),
                reverb_on: params.reverb_on.load(Ordering::Relaxed),
                power_on: params.power_on.load(Ordering::Relaxed),
            };
            page.error = standalone::restart(session).err();
        }
        if ui.button("Refresh list").clicked() {
            page.devices = standalone::hooks().map(|h| (h.devices)()).unwrap_or_default();
        }
    });

    ui.add_space(12.0);
    ui.heading("App");
    let mut settings = Settings::load();
    let mut changed = false;
    if cfg!(any(windows, target_os = "linux")) && ui.checkbox(&mut settings.tray, "Tray icon").changed() {
        if let Some(hooks) = standalone::hooks() {
            (hooks.tray)(settings.tray);
        }
        changed = true;
    }
    if ui.checkbox(&mut settings.autostart, "Open at startup").changed() {
        match standalone::set_autostart(settings.autostart) {
            Ok(()) => changed = true,
            Err(e) => page.error = Some(e),
        }
    }
    ui.horizontal(|ui| {
        ui.label("Effect when opened");
        for (value, label) in [(OnOpen::Last, "As last time"), (OnOpen::On, "On"), (OnOpen::Off, "Off")] {
            changed |= ui.radio_value(&mut settings.on_open, value, label).changed();
        }
    });
    if changed {
        settings.save();
    }
    if let Some(e) = &page.error {
        ui.colored_label(ui.visuals().error_fg_color, e);
    }
}

/// Stereo output level meter: two horizontal bars.
fn paint_meter(p: &egui::Painter, r: Rect, levels: [f32; 2]) {
    const RANGE_DB: f32 = 48.0;
    let h = (r.height() - 2.0) * 0.5;
    p.text(pos2(r.left() - 8.0, r.center().y), Align2::RIGHT_CENTER, "Out", font(11.0), pal().ink_soft);
    for (ch, level) in levels.into_iter().enumerate() {
        let lit = (1.0 + 20.0 * level.max(1e-6).log10() / RANGE_DB).clamp(0.0, 1.0);
        let bar = Rect::from_min_size(pos2(r.left(), r.top() + ch as f32 * (h + 2.0)), vec2(r.width(), h));
        p.rect_filled(bar, 1.0, VIZ_BG);
        let col = if level >= 1.0 { LAMP } else { SIGNAL };
        p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * lit, h)), 1.0, col);
    }
}

/// What a drag on the decay graph is changing.
#[derive(Clone, Copy, PartialEq)]
enum Grab {
    PreDelay,
    Time,
    Damping,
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

/// The frame both displays share.
fn display_frame(p: &egui::Painter, r: Rect) {
    p.rect_filled(r, 3.0, VIZ_BG);
    p.rect_stroke(r.shrink(0.5), 3.0, Stroke::new(1.0, pal().knob), StrokeKind::Inside);
}

/// A draggable numbered node, drawn the same way on both displays.
fn paint_node(p: &egui::Painter, c: Pos2, number: usize, selected: bool, hovered: bool, col: Color32) {
    if selected || hovered {
        p.circle_filled(c, 12.0, col.gamma_multiply(0.18));
    }
    p.circle_filled(c, 7.5, if selected { col } else { VIZ_BG });
    p.circle_stroke(c, 7.5, Stroke::new(1.5, col));
    p.text(c, Align2::CENTER_CENTER, format!("{number}"), font(10.0), if selected { VIZ_BG } else { col });
}

/// Lowest onset level the graph goes to; below it the nodes would leave the plot.
const LEVEL_MIN_DB: f32 = -30.0;

/// Wet level in dB at a mix setting (equal-power law, as in the engine).
fn level_of(mix: f32) -> f32 {
    (20.0 * (mix * PI * 0.5).sin().max(1e-6).log10()).clamp(LEVEL_MIN_DB, 0.0)
}

fn mix_of(db: f32) -> f32 {
    10f32.powf(db.clamp(LEVEL_MIN_DB, 0.0) / 20.0).asin() / (PI * 0.5)
}

/// How far below the onset each node sits, in dB.
fn drop_of(grab: Grab) -> f32 {
    match grab {
        Grab::PreDelay => 0.0,
        Grab::Time => 20.0,
        Grab::Damping => 30.0,
    }
}

/// The decay curve (level against time), drawn like the EQ graph. Node 1 sets the pre-delay,
/// node 2 the reverb time and node 3 the damping;
/// dragging any of them up or down sets the mix.
fn decay_graph(ui: &mut egui::Ui, setter: &ParamSetter, r: Rect, params: &PlateParams, st: &mut UiState, sr: f32) {
    let p = ui.painter().clone();
    display_frame(&p, r);

    let mut plot = r.shrink2(vec2(12.0, 12.0));
    plot.min.y += 18.0; // room for the legend
    plot.max.x -= 30.0; // room for the dB labels
    plot.max.y -= 12.0; // room for the time labels

    let pd = params.predelay.value() * 0.001;
    let rt = params.time.value();
    let rt_high = engine::decay_time(rt as f64, params.damping.value() as f64, HIGH_HZ, sr as f64) as f32;

    // time axis in whole steps, held still during a drag so the node stays under the mouse
    let needed = pd + rt * 1.15;
    let (step, ticks) = st.drag.map(|(_, step, ticks)| (step, ticks)).unwrap_or_else(|| {
        let step = [0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0].into_iter().find(|s| needed / s <= 8.0).unwrap_or(10.0);
        (step, (needed / step).ceil().max(1.0) as usize)
    });
    let t_max = step * ticks as f32;
    let x = |t: f32| plot.left() + t / t_max * plot.width();
    let y = |db: f32| plot.top() + db / DECAY_DB_MIN * plot.height();

    for i in 0..=ticks {
        let t = step * i as f32;
        p.line_segment([pos2(x(t), plot.top()), pos2(x(t), plot.bottom())], Stroke::new(1.0, GRID));
        let digits = if step < 0.5 { 2 } else { 1 };
        p.text(pos2(x(t), plot.bottom() + 8.0), Align2::CENTER_CENTER, format!("{t:.digits$}s"), font(10.0), VIZ_MUTED);
    }
    for db in [0, -12, -24, -36, -48, -60] {
        let yy = y(db as f32);
        let c = if db == 0 { AXIS } else { GRID };
        p.line_segment([pos2(plot.left(), yy), pos2(plot.right(), yy)], Stroke::new(1.0, c));
        p.text(pos2(plot.right() + 5.0, yy), Align2::LEFT_CENTER, format!("{db}"), font(10.0), VIZ_MUTED);
    }

    // an exponential decay is a straight line in dB; it can run past the right edge.
    // It starts at the wet level, so its height is the mix.
    let level = level_of(params.mix.value());
    let start = pos2(x(pd), y(level));
    let tail = |time: f32| {
        let end = (pd + time * (1.0 - level / DECAY_DB_MIN)).min(t_max);
        pos2(x(end), y(level + DECAY_DB_MIN * (end - pd) / time))
    };
    let (end, high_end) = (tail(rt), tail(rt_high));
    fill_under(ui, &[start, end], plot.bottom(), SIGNAL.gamma_multiply(0.38), SIGNAL.gamma_multiply(0.02));
    p.add(Shape::line(vec![start, high_end], Stroke::new(1.0, SIGNAL.gamma_multiply(0.85))));
    let curve = vec![pos2(plot.left(), plot.bottom()), pos2(start.x, plot.bottom()), start, end];
    p.add(Shape::line(curve.clone(), Stroke::new(5.0, TRACE.gamma_multiply(0.12))));
    p.add(Shape::line(curve, Stroke::new(1.8, TRACE)));

    // nodes: at the onset, a third down the decay, and halfway down the high band
    let nodes = [
        (Grab::PreDelay, start, &params.predelay),
        (Grab::Time, pos2(x(pd + rt / 3.0), y(level - drop_of(Grab::Time))), &params.time),
        (Grab::Damping, pos2(x(pd + rt_high * 0.5), y(level - drop_of(Grab::Damping))), &params.damping),
    ];
    for (i, (grab, c, param)) in nodes.into_iter().enumerate() {
        let hit = Rect::from_center_size(c, vec2(22.0, 22.0));
        let cursor = egui::CursorIcon::Move;
        let resp = ui
            .interact(hit, egui::Id::unique(("decay_node", i)), Sense::click_and_drag())
            .on_hover_and_drag_cursor(cursor);
        if resp.drag_started() {
            setter.begin_set_parameter(param);
            setter.begin_set_parameter(&params.mix);
            st.drag = Some((grab, step, ticks));
        }
        let held = st.drag.is_some_and(|(g, ..)| g == grab);
        if let (true, true, Some(pos)) = (held, resp.dragged(), resp.interact_pointer_pos()) {
            let t = (pos.x - plot.left()) / plot.width() * t_max;
            let value = match grab {
                Grab::PreDelay => (t * 1000.0).clamp(0.0, 250.0),
                Grab::Time => ((t - pd) * 3.0).clamp(0.1, 20.0),
                Grab::Damping => damping_for(((t - pd) * 2.0).max(0.0) as f64, rt as f64, sr as f64),
            };
            setter.set_parameter(param, value);
            // a purely sideways drag leaves the mix alone
            if resp.total_drag_delta().is_some_and(|d| d.y.abs() > 1.0) {
                let db = (pos.y - plot.top()) / plot.height() * DECAY_DB_MIN;
                setter.set_parameter(&params.mix, mix_of(db + drop_of(grab)));
            }
        }
        if held && resp.drag_stopped() {
            st.drag = None;
            setter.end_set_parameter(param);
            setter.end_set_parameter(&params.mix);
        }
        if resp.double_clicked() {
            edit(setter, &mut st.held, param, param.default_normalized_value());
            edit(setter, &mut st.held, &params.mix, params.mix.default_normalized_value());
        }
        if resp.hovered() {
            let scroll = wheel(ui);
            if scroll != 0.0 {
                let v = (param.unmodulated_normalized_value() + scroll * 0.02).clamp(0.0, 1.0);
                edit(setter, &mut st.held, param, v);
            }
        }
        if resp.clicked() || resp.drag_started() {
            st.node = i;
        }
        let resp = resp.on_hover_text(match grab {
            Grab::PreDelay => "Pre-delay: drag sideways (up and down for mix) or scroll, double-click to reset",
            Grab::Time => "Reverb time: drag sideways (up and down for mix) or scroll, double-click to reset",
            Grab::Damping => "Damping: drag sideways (up and down for mix) or scroll, double-click to reset",
        });
        paint_node(&p, c, i + 1, held || st.node == i, resp.hovered(), SIGNAL);
    }

    let top = r.top() + 16.0;
    p.text(pos2(plot.left() + 4.0, top), Align2::LEFT_CENTER, "Reverb", font(11.0), TRACE);
    p.text(pos2(plot.left() + 50.0, top), Align2::LEFT_CENTER, "8 kHz", font(11.0), SIGNAL);
    let readout = format!("Pre-delay {:.1} ms     Time {rt:.2} s", pd * 1000.0);
    p.text(pos2(r.right() - 12.0, top), Align2::RIGHT_CENTER, readout, font(11.0), TRACE);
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

fn set_f(setter: &ParamSetter, held: &mut Vec<Held>, p: &FloatParam, v: f32) {
    edit(setter, held, p, p.preview_normalized(v));
}

fn eq_graph(ui: &mut egui::Ui, setter: &ParamSetter, r: Rect, params: &PlateParams, st: &mut UiState, sr: f32) {
    display_frame(ui.painter(), r);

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
            p.text(pos2(xx, plot.bottom() + 8.0), Align2::CENTER_CENTER, label, font(10.0), VIZ_MUTED);
        }
        for db in [-18, -12, -6, 0, 6, 12, 18] {
            let yy = ax.eq_y(db as f32);
            let c = if db == 0 { AXIS } else { GRID };
            p.line_segment([pos2(plot.left(), yy), pos2(plot.right(), yy)], Stroke::new(1.0, c));
            p.text(pos2(plot.right() + 5.0, yy), Align2::LEFT_CENTER, format!("{db:+}"), font(10.0), VIZ_MUTED);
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
    fill_under(ui, &wet, plot.bottom(), SIGNAL.gamma_multiply(0.38), SIGNAL.gamma_multiply(0.02));
    ui.painter().add(Shape::line(wet, Stroke::new(1.0, SIGNAL.gamma_multiply(0.85))));
    let inp = trace(&st.input);
    ui.painter().add(Shape::line(inp, Stroke::new(1.0, TRACE.gamma_multiply(0.45))));

    // EQ response curve
    let bands: [BandParams; NUM_BANDS] = std::array::from_fn(|i| params.eq_bands[i].band());
    let curve: Vec<Pos2> = (0..=cols)
        .map(|i| {
            let f = ax.f_of(plot.left() + plot.width() * i as f32 / cols as f32);
            let db = eq::response_db(&bands, f as f64, sr as f64) as f32;
            pos2(plot.left() + plot.width() * i as f32 / cols as f32, ax.eq_y(db.clamp(-GAIN_RANGE_DB as f32, GAIN_RANGE_DB as f32)))
        })
        .collect();
    let curve_col = if eq_on { TRACE } else { VIZ_MUTED.gamma_multiply(0.6) };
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
        let left = egui::PointerButton::Primary;
        if resp.drag_started_by(left) {
            setter.begin_set_parameter(&b.freq);
            setter.begin_set_parameter(&b.gain);
        }
        if resp.dragged_by(left) {
            if let Some(pos) = resp.interact_pointer_pos() {
                let f = ax.f_of(pos.x).clamp(FREQ_MIN as f32, FREQ_MAX as f32);
                let g = ax.db_of_y(pos.y).clamp(-GAIN_RANGE_DB as f32, GAIN_RANGE_DB as f32);
                setter.set_parameter(&b.freq, f);
                setter.set_parameter(&b.gain, (g * 10.0).round() / 10.0);
            }
        }
        if resp.dragged_by(egui::PointerButton::Secondary) {
            st.selected = i;
            let q = b.q.value() * (-resp.drag_delta().y * 0.02).exp();
            set_f(setter, &mut st.held, &b.q, q.clamp(eq::Q_MIN as f32, eq::Q_MAX as f32));
        }
        if resp.drag_stopped_by(left) {
            setter.end_set_parameter(&b.freq);
            setter.end_set_parameter(&b.gain);
        }
        if resp.double_clicked() {
            set_f(setter, &mut st.held, &b.gain, 0.0);
        }
        if resp.hovered() {
            let scroll = wheel(ui);
            if scroll != 0.0 {
                st.selected = i;
                let q = (b.q.value() * (scroll * 0.2).exp()).clamp(eq::Q_MIN as f32, eq::Q_MAX as f32);
                set_f(setter, &mut st.held, &b.q, q);
            }
        }

        let sel = st.selected == i;
        let col = if eq_on { SIGNAL } else { VIZ_MUTED };
        let resp = resp.on_hover_text("Drag to set, right-drag or scroll for Q, double-click to reset gain");
        paint_node(ui.painter(), c, i + 1, sel, resp.hovered(), col);
    }

    // legend
    let p = ui.painter();
    p.text(pos2(plot.left() + 4.0, plot.top() + 4.0), Align2::LEFT_TOP, "EQ", font(11.0), SIGNAL);
    p.text(pos2(plot.left() + 56.0, plot.top() + 4.0), Align2::LEFT_TOP, "Input", font(10.0), TRACE.gamma_multiply(0.6));
}

fn reverb_strip(ui: &mut egui::Ui, setter: &ParamSetter, r: Rect, params: &PlateParams, st: &mut UiState) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.spacing_mut().item_spacing.x = 10.0;

    let mut on = params.reverb_on.load(Ordering::Relaxed);
    if child.checkbox(&mut on, "Reverb").changed() {
        params.reverb_on.store(on, Ordering::Relaxed);
    }
    child.separator();
    let name = ["pre-delay", "time", "damping"][st.node];
    child.label(egui::RichText::new(format!("Node {}, {name}", st.node + 1)).color(pal().ink).size(12.0));

    for (p, speed, suffix, decimals) in [(&params.predelay, 0.5, " ms", 1), (&params.time, 0.02, " s", 2), (&params.damping, 40.0, " Hz", 0)] {
        let mut v = p.value();
        let range = p.preview_plain(0.0)..=p.preview_plain(1.0);
        if child.add(egui::DragValue::new(&mut v).range(range).speed(speed).suffix(suffix).max_decimals(decimals)).changed() {
            set_f(setter, &mut st.held, p, v);
        }
    }
}

fn band_strip(ui: &mut egui::Ui, setter: &ParamSetter, r: Rect, params: &PlateParams, st: &mut UiState) {
    let selected = st.selected;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.spacing_mut().item_spacing.x = 10.0;

    let mut on = params.eq_on.load(Ordering::Relaxed);
    if child.checkbox(&mut on, "EQ").changed() {
        params.eq_on.store(on, Ordering::Relaxed);
    }
    child.separator();

    let b = &params.eq_bands[selected];
    let kind = match BAND_KINDS[selected] {
        eq::BandKind::LowShelf => "low shelf",
        eq::BandKind::Peak => "peak",
        eq::BandKind::HighShelf => "high shelf",
    };
    child.label(egui::RichText::new(format!("Band {}, {}", selected + 1, kind)).color(pal().ink).size(12.0));

    let mut f = b.freq.value();
    let f_speed = (f * 0.01).max(0.5);
    if child
        .add(egui::DragValue::new(&mut f).range(FREQ_MIN as f32..=FREQ_MAX as f32).speed(f_speed).suffix(" Hz").max_decimals(0))
        .changed()
    {
        set_f(setter, &mut st.held, &b.freq, f);
    }
    let mut g = b.gain.value();
    if child
        .add(egui::DragValue::new(&mut g).range(-GAIN_RANGE_DB as f32..=GAIN_RANGE_DB as f32).speed(0.1).suffix(" dB").max_decimals(1))
        .changed()
    {
        set_f(setter, &mut st.held, &b.gain, g);
    }
    let mut q = b.q.value();
    if child
        .add(egui::DragValue::new(&mut q).range(eq::Q_MIN as f32..=eq::Q_MAX as f32).speed(0.02).prefix("Q ").max_decimals(2))
        .changed()
    {
        set_f(setter, &mut st.held, &b.q, q);
    }
}

// ---------------------------------------------------------------------------------------------
// knobs

fn knob_panel(ui: &mut egui::Ui, setter: &ParamSetter, held: &mut Vec<Held>, r: Rect, title: &str, knobs: &[(&FloatParam, &str)]) {
    // a printed section heading with a rule running to the edge
    let p = ui.painter();
    let heading = p.text(pos2(r.left() + 4.0, r.top() + 9.0), Align2::LEFT_CENTER, title, font(14.0), pal().ink);
    p.line_segment(
        [pos2(heading.right() + 10.0, r.top() + 10.0), pos2(r.right() - 4.0, r.top() + 10.0)],
        Stroke::new(1.0, pal().rule),
    );
    let inner = Rect::from_min_max(pos2(r.left(), r.top() + 26.0), pos2(r.right(), r.bottom() - 4.0));
    let w = inner.width() / knobs.len() as f32;
    for (i, (param, label)) in knobs.iter().enumerate() {
        let cell = Rect::from_min_size(pos2(inner.left() + w * i as f32, inner.top()), vec2(w, inner.height()));
        knob(ui, setter, held, *param, cell, label);
    }
}

fn knob(ui: &mut egui::Ui, setter: &ParamSetter, held: &mut Vec<Held>, param: &FloatParam, cell: Rect, label: &str) {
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
        edit(setter, held, param, param.default_normalized_value());
    }
    if resp.hovered() {
        let scroll = wheel(ui);
        if scroll != 0.0 {
            let step = scroll * if fine { 0.002 } else { 0.02 };
            edit(setter, held, param, (param.unmodulated_normalized_value() + step).clamp(0.0, 1.0));
        }
    }

    // drawing
    let p = ui.painter();
    p.text(label_r.center(), Align2::CENTER_CENTER, label, font(12.0), pal().ink_soft);
    let pos = param.unmodulated_normalized_value();
    let value = param.normalized_value_to_string(pos, true);
    p.text(value_r.center(), Align2::CENTER_CENTER, value, font(12.0), pal().ink);

    let c = area.center();
    let r = d * 0.5 - 2.0;
    let (a0, a1) = (PI * 1.25, PI * 2.75);
    let ang = a0 + pos * (a1 - a0);
    let pt = |a: f32, rad: f32| pos2(c.x + rad * a.sin(), c.y - rad * a.cos());
    // scale printed on the panel
    for i in 0..=10 {
        let a = a0 + i as f32 / 10.0 * (a1 - a0);
        let long = if i % 5 == 0 { 0.0 } else { 2.0 };
        p.line_segment([pt(a, r * 0.84), pt(a, r - long)], Stroke::new(1.0, pal().ink_soft));
    }
    let hot = resp.hovered() || resp.dragged();
    p.circle_filled(c, r * 0.74, if hot { pal().knob_hot } else { pal().knob });
    p.circle_stroke(c, r * 0.74, Stroke::new(1.0, pal().rule));
    p.circle_filled(c, r * 0.56, pal().knob_cap);
    p.line_segment([pt(ang, r * 0.22), pt(ang, r * 0.70)], Stroke::new(2.5, TRACE));
}

#[cfg(test)]
mod tests;
