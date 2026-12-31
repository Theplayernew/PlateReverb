//! Drives the real editor with mouse events, against a stand-in for the DAW.
use super::*;
use nice_plug::context::gui::{GuiContext, GuiContextInner};
use nice_plug::context::PluginApi;
use nice_plug::params::internals::ParamPtr;
use nice_plug::prelude::PluginState;

static OPEN: std::sync::Mutex<Vec<(std::thread::ThreadId, ParamPtrKey)>> = std::sync::Mutex::new(Vec::new());
type ParamPtrKey = String;
/// Gestures this test thread has begun and not yet ended.
fn open_gestures() -> usize {
    OPEN.lock().unwrap().iter().filter(|g| g.0 == std::thread::current().id()).count()
}

struct Host;
impl GuiContextInner for Host {
    fn plugin_api(&self) -> PluginApi {
        PluginApi::Vst3
    }
    unsafe fn raw_begin_set_parameter(&self, p: ParamPtr) {
        let g = (std::thread::current().id(), format!("{p:?}"));
        let mut open = OPEN.lock().unwrap();
        assert!(!open.contains(&g), "gesture begun twice");
        open.push(g);
    }
    unsafe fn raw_set_parameter_normalized(&self, p: ParamPtr, v: f32) {
        unsafe { p._internal_set_normalized_value(v) };
    }
    unsafe fn raw_end_set_parameter(&self, p: ParamPtr) {
        let g = (std::thread::current().id(), format!("{p:?}"));
        let mut open = OPEN.lock().unwrap();
        let at = open.iter().position(|o| *o == g).expect("ended a gesture that was never begun");
        open.remove(at);
    }
    fn get_state(&self) -> PluginState {
        unimplemented!()
    }
    fn set_state(&self, _: PluginState) {}
    fn request_restart(&self) {}
}

struct Ui {
    ctx: egui::Context,
    app: App,
    params: Arc<PlateParams>,
    time: f64,
    nodes: Vec<(String, egui::accesskit::Role, Rect)>,
}

impl Ui {
    fn new() -> Self {
        let params = Arc::new(PlateParams::default());
        let shared = crate::PlateReverb::default().shared.clone();
        let app = App { params: params.clone(), shared, gui: Some(GuiContext::new(Arc::new(Host))), st: UiState::new() };
        let ctx = egui::Context::default();
        setup_visuals(&ctx);
        ctx.enable_accesskit();
        let mut ui = Self { ctx, app, params, time: 0.0, nodes: Vec::new() };
        ui.frame(vec![]);
        ui.frame(vec![]);
        ui
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIDTH as f32, HEIGHT as f32))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(input, |ui| app.draw(ui));
        out.textures_delta.clear();
        if let Some(update) = out.platform_output.accesskit_update {
            self.nodes = update
                .nodes
                .iter()
                .filter_map(|(_, n)| {
                    let b = n.bounds()?;
                    let label = n.label().or_else(|| n.value()).unwrap_or_default().to_string();
                    let rect = Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
                    Some((label, n.role(), rect))
                })
                .collect();
        }
    }

    fn at(&self, id: egui::Id) -> Pos2 {
        self.ctx.read_response(id).expect("widget not shown").rect.center()
    }

    fn labelled(&self, label: &str) -> Pos2 {
        let found = self.nodes.iter().find(|n| n.0 == label);
        found.unwrap_or_else(|| panic!("no widget {label:?}: {:?}", self.nodes)).2.center()
    }

    fn button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
    }

    /// Lets enough time pass that the next click is not a double-click.
    fn rest(&mut self) {
        self.time += 2.0;
    }

    /// Two quiet frames, so widgets that just moved are where `at` says they are.
    fn settle(&mut self) {
        self.frame(vec![]);
        self.frame(vec![]);
    }

    fn click(&mut self, p: Pos2) {
        self.rest();
        self.frame(vec![egui::Event::PointerMoved(p)]);
        self.frame(vec![]);
        self.frame(vec![Self::button(p, true)]);
        self.frame(vec![Self::button(p, false)]);
        self.settle();
    }

    fn double_click(&mut self, p: Pos2) {
        self.rest();
        self.frame(vec![egui::Event::PointerMoved(p)]);
        self.frame(vec![]);
        for _ in 0..2 {
            self.frame(vec![Self::button(p, true)]);
            self.frame(vec![Self::button(p, false)]);
        }
        self.settle();
    }

    fn drag(&mut self, from: Pos2, by: egui::Vec2) {
        self.rest();
        self.frame(vec![egui::Event::PointerMoved(from)]);
        self.frame(vec![]);
        self.frame(vec![Self::button(from, true)]);
        for i in 1..=10 {
            self.frame(vec![egui::Event::PointerMoved(from + by * (i as f32 / 10.0))]);
        }
        self.frame(vec![Self::button(from + by, false)]);
        self.settle();
    }

    fn scroll(&mut self, p: Pos2, notches: f32) {
        self.rest();
        self.frame(vec![egui::Event::PointerMoved(p)]);
        self.frame(vec![]);
        self.frame(vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, notches),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Default::default(),
        }]);
        self.settle();
    }
}

fn knobs(p: &PlateParams) -> [&FloatParam; 12] {
    [
        &p.predelay, &p.time, &p.mix, &p.diffusion, &p.density, &p.modulation, &p.width, &p.damping,
        &p.bandwidth, &p.deess, &p.lowcut, &p.highcut,
    ]
}

#[test]
fn every_knob_drags_scrolls_and_resets() {
    let mut ui = Ui::new();
    let params = ui.params.clone();
    for p in knobs(&params) {
        let id = egui::Id::unique(("knob", p.name()));
        let value = || p.unmodulated_normalized_value();
        ui.drag(ui.at(id), vec2(0.0, 300.0));
        assert_eq!(value(), 0.0, "{} drag down", p.name());
        ui.drag(ui.at(id), vec2(0.0, -110.0));
        assert!((value() - 0.5).abs() < 0.06, "{} drag up: {}", p.name(), value());
        let before = value();
        ui.scroll(ui.at(id), 3.0);
        assert!(value() > before, "{} scroll", p.name());
        ui.double_click(ui.at(id));
        assert!((value() - p.default_normalized_value()).abs() < 1e-5, "{} reset", p.name());
    }
}

#[test]
fn power_button_and_host_bypass() {
    let mut ui = Ui::new();
    let params = ui.params.clone();
    let power = ui.at(egui::Id::unique("power"));
    for expected in [false, true, false, true] {
        ui.click(power);
        assert_eq!(params.enabled(), expected);
    }
    // nothing else responds while off
    ui.click(power);
    let mix = ui.at(egui::Id::unique(("knob", params.mix.name())));
    ui.drag(mix, vec2(0.0, -100.0));
    assert_eq!(params.mix.value(), 0.3);
    ui.click(power);

    unsafe { params.bypass.as_ptr()._internal_set_normalized_value(1.0) };
    assert!(!params.enabled(), "host bypass is ignored");
    ui.click(power);
    unsafe { params.bypass.as_ptr()._internal_set_normalized_value(0.0) };
    assert!(params.enabled(), "a click while bypassed must not change the power state");
}

#[test]
fn decay_graph_nodes() {
    let mut ui = Ui::new();
    let params = ui.params.clone();
    let node = |i: usize| egui::Id::unique(("decay_node", i));
    for (i, p) in [&params.predelay, &params.time, &params.damping].into_iter().enumerate() {
        let before = p.value();
        ui.drag(ui.at(node(i)), vec2(60.0, 0.0));
        assert!(p.value() > before, "node {} drag right: {before} -> {}", i + 1, p.value());
        let before = p.value();
        ui.drag(ui.at(node(i)), vec2(-30.0, 0.0));
        assert!(p.value() < before, "node {} drag left", i + 1);
        ui.double_click(ui.at(node(i)));
        assert!((p.unmodulated_normalized_value() - p.default_normalized_value()).abs() < 1e-5, "node {} reset", i + 1);
    }
}

#[test]
fn eq_nodes_fields_and_switch() {
    let mut ui = Ui::new();
    let params = ui.params.clone();
    for (i, b) in params.eq_bands.iter().enumerate() {
        let id = egui::Id::unique(("eq_node", i));
        let freq = b.freq.value();
        ui.drag(ui.at(id), vec2(20.0, -40.0));
        assert!(b.freq.value() > freq && b.gain.value() > 3.0, "band {} drag", i + 1);
        let q = b.q.value();
        ui.scroll(ui.at(id), 2.0);
        assert!(b.q.value() > q, "band {} scroll", i + 1);
        ui.double_click(ui.at(id));
        assert_eq!(b.gain.value(), 0.0, "band {} reset", i + 1);
    }

    // the three number fields under the graph edit the selected band
    ui.click(ui.at(egui::Id::unique(("eq_node", 2))));
    let mut fields: Vec<Pos2> =
        ui.nodes.iter().filter(|n| n.1 == egui::accesskit::Role::SpinButton).map(|n| n.2.center()).collect();
    assert_eq!(fields.len(), 6);
    // the lower strip's three
    fields.sort_by(|a, b| b.y.total_cmp(&a.y));
    fields.truncate(3);
    fields.sort_by(|a, b| a.x.total_cmp(&b.x));
    let b = &params.eq_bands[2];
    for (field, p) in fields.into_iter().zip([&b.freq, &b.gain, &b.q]) {
        let before = p.value();
        ui.drag(field, vec2(50.0, 0.0));
        assert!(p.value() > before, "{} field", p.name());
    }

    let switch = ui.labelled("EQ");
    ui.click(switch);
    assert!(!params.eq_on.load(Ordering::Relaxed));
    ui.click(switch);
    assert!(params.eq_on.load(Ordering::Relaxed));
}

#[test]
fn preset_buttons() {
    let dir = std::env::temp_dir().join(format!("plate-ui-test-{}", std::process::id()));
    let key = if cfg!(target_os = "windows") { "APPDATA" } else if cfg!(target_os = "macos") { "HOME" } else { "XDG_CONFIG_HOME" };
    // SAFETY: only this test reads or writes the preset folder
    unsafe { std::env::set_var(key, &dir) };
    let mut ui = Ui::new();
    let params = ui.params.clone();
    let name = || params.preset_name.read().unwrap().clone();
    ui.click(ui.labelled(">"));
    assert_eq!((name().as_str(), params.time.value()), ("Vocal Plate", 1.8));
    ui.click(ui.labelled("<"));
    assert_eq!(name(), "Init");
    assert!((params.time.value() - 2.5).abs() < 1e-4);
    ui.click(ui.labelled("Save"));
    ui.click(ui.labelled("Cancel"));
    ui.click(ui.labelled("Save"));
    ui.click(ui.labelled("OK"));
    assert_eq!(name(), "User 1");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn right_drag_sets_q_only() {
    let mut ui = Ui::new();
    let params = ui.params.clone();
    let b = &params.eq_bands[2];
    let from = ui.at(egui::Id::unique(("eq_node", 2)));
    let before = (b.freq.value(), b.gain.value(), b.q.value());
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: Default::default(),
    };
    ui.frame(vec![egui::Event::PointerMoved(from)]);
    ui.frame(vec![press(from, true)]);
    for i in 1..=10 {
        ui.frame(vec![egui::Event::PointerMoved(from - vec2(0.0, i as f32 * 5.0))]);
    }
    ui.frame(vec![press(from - vec2(0.0, 50.0), false)]);
    assert!(b.q.value() > before.2 * 1.5, "Q {} -> {}", before.2, b.q.value());
    assert_eq!((b.freq.value(), b.gain.value()), (before.0, before.1));
}

#[test]
fn one_shot_edits_stay_open_then_end() {
    let mut ui = Ui::new();
    let params = ui.params.clone();
    let node = ui.at(egui::Id::unique(("eq_node", 1)));
    ui.scroll(node, 1.0);
    assert_eq!(open_gestures(), 1, "Q gesture should still be open");
    for _ in 0..30 {
        ui.frame(vec![]);
    }
    // wall-clock timed
    std::thread::sleep(std::time::Duration::from_millis(350));
    ui.frame(vec![]);
    assert_eq!(open_gestures(), 0);
    // a drag right after a one-shot edit must not nest gestures (the host asserts)
    ui.scroll(node, 1.0);
    ui.drag(node, vec2(10.0, -10.0));
    assert!(params.eq_bands[1].gain.value() > 0.0);
    assert_eq!(open_gestures(), 0);
}

#[test]
fn reverb_switch() {
    let mut ui = Ui::new();
    let params = ui.params.clone();
    let switch = ui.labelled("Reverb");
    ui.click(switch);
    assert!(!params.reverb_on.load(Ordering::Relaxed));
    ui.click(switch);
    assert!(params.reverb_on.load(Ordering::Relaxed));
}

#[test]
fn decay_nodes_move_vertically_for_mix() {
    let mut ui = Ui::new();
    let params = ui.params.clone();
    for i in 0..3 {
        let id = egui::Id::unique(("decay_node", i));
        let before = params.mix.value();
        ui.drag(ui.at(id), vec2(0.0, -10.0));
        assert!(params.mix.value() > before, "node {} up: {before} -> {}", i + 1, params.mix.value());
        let before = params.mix.value();
        ui.drag(ui.at(id), vec2(0.0, 15.0));
        assert!(params.mix.value() < before, "node {} down", i + 1);
        ui.double_click(ui.at(id));
    }
}
