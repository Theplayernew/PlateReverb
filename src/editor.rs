//! egui editor: decay preview, spectrum + 5-band graphical reverb EQ, and the knob panels.
use crate::eq::{self, BandParams, BAND_KINDS, FREQ_MAX, FREQ_MIN, GAIN_RANGE_DB, NUM_BANDS};
use crate::spectrum::{Analyzer, FLOOR_DB};
use crate::update::{Status, Updater};
use crate::{PlateParams, Shared};
use nice_plug::context::gui::GuiContext;
use nice_plug::prelude::*;
use egui::{
    self, epaint::{shape_transform::adjust_colors, StrokeKind}, pos2, vec2, Align2, Color32, FontId, Mesh, Pos2, Rect, Sense, Shape,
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

pub const WIDTH: u32 = 760;
pub const HEIGHT: u32 = 760;

pub fn size() -> nice_plug::editor::dpi::LogicalSize<f32> {
    nice_plug::editor::dpi::LogicalSize::new(WIDTH as f32, HEIGHT as f32)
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
}

pub type PlateEditor = EguiEditor<App>;

pub fn create(params: Arc<PlateParams>, shared: Arc<Shared>) -> Option<PlateEditor> {
    let st = UiState {
        wet: Analyzer::new(),
        input: Analyzer::new(),
        selected: 1,
        last_frame: Instant::now(),
        updater: Updater::default(),
    };
    create_egui_editor(
        params.editor_state.clone(),
        RepaintNotifier::new(),
        EguiNiceSettings::new(),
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
        let sr = shared.sample_rate.load(Ordering::Relaxed).max(8000.0);
        let on = !params.bypass.value();
        // keep the spectrum moving
        ui.ctx().request_repaint();

            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(BG))
                .show(ui, |ui| {
                    let mut r = ui.max_rect().shrink(14.0);
                    let header = take_top(&mut r, 44.0);
                    take_top(&mut r, 4.0);
                    let viz = take_top(&mut r, 88.0);
                    take_top(&mut r, 8.0);
                    let graph = take_top(&mut r, 236.0);
                    take_top(&mut r, 6.0);
                    let strip = take_top(&mut r, 26.0);
                    take_top(&mut r, 8.0);
                    let row1 = take_top(&mut r, 150.0);
                    take_top(&mut r, 8.0);
                    let row2 = take_top(&mut r, 150.0);

                    let mut header = header;
                    let power = Rect::from_min_size(header.min, vec2(44.0, header.height()));
                    header.min.x += 52.0;
                    paint_header(ui, header);
                    paint_decay(ui, viz, &*params);
                    let mut body = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
                    if !on {
                        body.disable();
                    }
                    let ui_top = ui;
                    let ui = &mut body;
                    eq_graph(ui, setter, graph, &*params, st, sr);
                    band_strip(ui, setter, strip, &*params, st.selected);

                    let (space, character) = split_h(row1, 0.5, 8.0);
                    knob_panel(
                        ui,
                        setter,
                        space,
                        "SPACE",
                        &[
                            (&params.predelay, "PRE-DELAY"),
                            (&params.time, "REVERB TIME"),
                            (&params.mix, "MIX"),
                        ],
                    );
                    knob_panel(
                        ui,
                        setter,
                        character,
                        "CHARACTER",
                        &[
                            (&params.diffusion, "DIFFUSION"),
                            (&params.modulation, "MOTION"),
                            (&params.width, "WIDTH"),
                        ],
                    );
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
                });
    }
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
    let on = !params.bypass.value();
    let area = Rect::from_center_size(r.center(), vec2(32.0, 32.0));
    let resp = ui
        .interact(area, egui::Id::unique("power"), Sense::click())
        .on_hover_text(if on { "Turn off" } else { "Turn on" });
    if resp.clicked() {
        setter.begin_set_parameter(&params.bypass);
        setter.set_parameter(&params.bypass, on);
        setter.end_set_parameter(&params.bypass);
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

fn paint_decay(ui: &egui::Ui, r: Rect, params: &PlateParams) {
    let p = ui.painter();
    p.rect_filled(r, 8.0, VIZ_BG);
    p.rect_stroke(r.shrink(0.5), 8.0, Stroke::new(1.0, PANEL_EDGE), StrokeKind::Inside);

    let mut plot = r.shrink2(vec2(16.0, 12.0));
    plot.max.y -= 14.0;

    let pd = params.predelay.value() * 0.001;
    let rt = params.time.value();
    let mix = params.mix.value();
    let wet_g = (mix * PI * 0.5).sin();
    let dry_g = (mix * PI * 0.5).cos();
    let t_max = pd + rt * 1.1 + 0.05;
    let x = |t: f32| plot.left() + t / t_max * plot.width();
    let y = |a: f32| plot.bottom() - a * plot.height();

    for i in 0..=4 {
        let yy = y(i as f32 / 4.0);
        p.line_segment([pos2(plot.left(), yy), pos2(plot.right(), yy)], Stroke::new(1.0, GRID));
    }

    let steps = 200;
    let pts: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let t = pd + (t_max - pd) * i as f32 / steps as f32;
            pos2(x(t), y(wet_g * 10f32.powf(-3.0 * (t - pd) / rt)))
        })
        .collect();
    fill_under(ui, &pts, plot.bottom(), ACCENT.gamma_multiply(0.40), ACCENT.gamma_multiply(0.02));
    p.add(Shape::line(pts, Stroke::new(1.6, ACCENT)));

    p.line_segment([pos2(x(0.0), y(0.0)), pos2(x(0.0), y(dry_g))], Stroke::new(2.0, TEXT.gamma_multiply(0.85)));

    let dash = Stroke::new(1.0, MUTED.gamma_multiply(0.6));
    for t in [pd, pd + rt] {
        p.extend(Shape::dashed_line(&[pos2(x(t), plot.top()), pos2(x(t), plot.bottom())], dash, 3.0, 3.0));
    }
    p.text(pos2(x(0.0), r.bottom() - 8.0), Align2::LEFT_CENTER, "DRY", font(11.0), MUTED);
    p.text(
        pos2(x(pd) + 4.0, plot.top() + 6.0),
        Align2::LEFT_CENTER,
        format!("PRE {:.0} ms", pd * 1000.0),
        font(11.0),
        MUTED,
    );
    p.text(
        pos2(x(pd + rt) - 4.0, plot.top() + 6.0),
        Align2::RIGHT_CENTER,
        format!("RT60 {:.*} s", if rt < 10.0 { 2 } else { 1 }, rt),
        font(11.0),
        ACCENT,
    );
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
    let eq_on = params.eq_on.value();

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

    let mut on = params.eq_on.value();
    if child.checkbox(&mut on, "REVERB EQ").changed() {
        setter.begin_set_parameter(&params.eq_on);
        setter.set_parameter(&params.eq_on, on);
        setter.end_set_parameter(&params.eq_on);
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
    panel_frame(ui, r);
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
