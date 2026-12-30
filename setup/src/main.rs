#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod install;

use eframe::egui;
use std::path::PathBuf;

struct Setup {
    vst3: bool,
    standalone: bool,
    vst3_dir: String,
    app_dir: String,
    result: Option<Result<(), String>>,
}

impl eframe::App for Setup {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Frame::central_panel(ui.style()).inner_margin(20.0).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.heading("Plate Reverb setup");
            ui.label("Running this again updates an existing install. Your presets are kept.");
            ui.add_space(16.0);
            ui.checkbox(&mut self.vst3, "VST3 plugin (for your DAW)");
            ui.add_enabled(self.vst3, egui::TextEdit::singleline(&mut self.vst3_dir).desired_width(f32::INFINITY));
            ui.add_space(10.0);
            ui.checkbox(&mut self.standalone, "Standalone app");
            ui.add_enabled(self.standalone, egui::TextEdit::singleline(&mut self.app_dir).desired_width(f32::INFINITY));
            ui.add_space(16.0);

            let ready = (self.vst3 || self.standalone)
                && (!self.vst3 || !self.vst3_dir.trim().is_empty())
                && (!self.standalone || !self.app_dir.trim().is_empty());
            if ui.add_enabled(ready, egui::Button::new("Install")).clicked() {
                let vst3 = self.vst3.then(|| PathBuf::from(self.vst3_dir.trim()));
                let app = self.standalone.then(|| PathBuf::from(self.app_dir.trim()));
                self.result = Some(install::install(vst3.as_deref(), app.as_deref()));
            }
            match &self.result {
                Some(Ok(())) => ui.label("Done. Restart your DAW if it was open."),
                Some(Err(e)) => ui.colored_label(ui.visuals().error_fg_color, e),
                None => ui.label(""),
            };
        });
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([520.0, 320.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Plate Reverb Setup",
        options,
        Box::new(|cc| {
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            Ok(Box::new(Setup {
                vst3: true,
                standalone: true,
                vst3_dir: install::vst3_dir().to_string_lossy().into_owned(),
                app_dir: install::app_dir().to_string_lossy().into_owned(),
                result: None,
            }))
        }),
    )
}
