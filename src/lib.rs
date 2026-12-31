mod editor;
pub mod engine;
pub mod eq;
mod preset;
pub mod spectrum;
pub mod standalone;
pub mod update;

use atomic_float::AtomicF32;
use nice_plug::prelude::*;
use nice_plug_egui::EguiEditorState;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use eq::{BandParams, DEFAULT_FREQS, DEFAULT_QS, GAIN_RANGE_DB, NUM_BANDS};
use spectrum::SampleTap;

pub struct PlateReverb {
    params: Arc<PlateParams>,
    engine: engine::PlateReverb,
    shared: Arc<Shared>,
    /// 1.0 = active, 0.0 = bypassed; ramped to avoid clicks.
    active: f64,
    in_scratch: Vec<f32>,
    wet_scratch: Vec<f32>,
}

/// State shared between the audio thread and the editor.
pub struct Shared {
    pub sample_rate: AtomicF32,
    pub input_tap: SampleTap,
    pub wet_tap: SampleTap,
    /// Largest output sample per channel since the editor last read it.
    pub out_peak: [AtomicF32; 2],
}

#[derive(Params)]
pub struct BandParamSet {
    #[id = "freq"]
    pub freq: FloatParam,
    #[id = "gain"]
    pub gain: FloatParam,
    #[id = "q"]
    pub q: FloatParam,
}

impl BandParamSet {
    fn new(n: usize) -> Self {
        let freq_range = FloatRange::Skewed {
            min: eq::FREQ_MIN as f32,
            max: eq::FREQ_MAX as f32,
            factor: FloatRange::skew_factor(-2.0),
        };
        Self {
            freq: FloatParam::new(format!("EQ {} Freq", n + 1), DEFAULT_FREQS[n] as f32, freq_range)
                .with_value_to_string(formatters::v2s_f32_hz_then_khz(1))
                .with_string_to_value(formatters::s2v_f32_hz_then_khz()),
            gain: FloatParam::new(
                format!("EQ {} Gain", n + 1),
                0.0,
                FloatRange::Linear { min: -GAIN_RANGE_DB as f32, max: GAIN_RANGE_DB as f32 },
            )
            .with_unit(" dB")
            .with_step_size(0.1)
            .with_value_to_string(formatters::v2s_f32_rounded(1)),
            q: FloatParam::new(
                format!("EQ {} Q", n + 1),
                DEFAULT_QS[n] as f32,
                FloatRange::Skewed {
                    min: eq::Q_MIN as f32,
                    max: eq::Q_MAX as f32,
                    factor: FloatRange::skew_factor(-1.5),
                },
            )
            .with_value_to_string(formatters::v2s_f32_rounded(2)),
        }
    }

    pub fn band(&self) -> BandParams {
        BandParams {
            freq: self.freq.value() as f64,
            gain_db: self.gain.value() as f64,
            q: self.q.value() as f64,
        }
    }
}

#[derive(Params)]
pub struct PlateParams {
    pub editor_state: Arc<EguiEditorState>,
    /// Name of the last loaded or saved preset, stored with the project.
    #[persist = "preset"]
    pub preset_name: Arc<RwLock<String>>,

    /// Host bypass (Cubase's bypass button).
    #[id = "bypass"]
    pub bypass: BoolParam,
    /// The editor's power button. Saved with the project but not a host parameter: a parameter
    /// edit only takes effect once the host echoes it back while audio is processing.
    #[persist = "power_on"]
    pub power_on: Arc<AtomicBool>,
    #[id = "predelay"]
    pub predelay: FloatParam,
    #[id = "time"]
    pub time: FloatParam,
    #[id = "damping"]
    pub damping: FloatParam,
    #[id = "bandwidth"]
    pub bandwidth: FloatParam,
    #[id = "diffusion"]
    pub diffusion: FloatParam,
    #[id = "density"]
    pub density: FloatParam,
    #[id = "deess"]
    pub deess: FloatParam,
    #[id = "mod"]
    pub modulation: FloatParam,
    #[id = "lowcut"]
    pub lowcut: FloatParam,
    #[id = "highcut"]
    pub highcut: FloatParam,
    #[id = "width"]
    pub width: FloatParam,
    #[id = "mix"]
    pub mix: FloatParam,

    /// The reverb's own switch; off leaves only the dry signal.
    #[persist = "reverb_on"]
    pub reverb_on: Arc<AtomicBool>,

    /// Saved with the project. Not a host parameter, so the checkbox never waits on the host.
    #[persist = "eq_on"]
    pub eq_on: Arc<AtomicBool>,
    #[nested(array, group = "Reverb EQ")]
    pub eq_bands: [BandParamSet; NUM_BANDS],
}

impl PlateParams {
    pub fn enabled(&self) -> bool {
        self.power_on.load(Ordering::Relaxed) && !self.bypass.value()
    }
}

fn pct(name: &str, default: f32) -> FloatParam {
    FloatParam::new(name, default, FloatRange::Linear { min: 0.0, max: 1.0 })
        .with_unit(" %")
        .with_value_to_string(formatters::v2s_f32_percentage(0))
        .with_string_to_value(formatters::s2v_f32_percentage())
}

fn hz(name: &str, default: f32, min: f32, max: f32, skew: f32) -> FloatParam {
    FloatParam::new(name, default, FloatRange::Skewed { min, max, factor: skew })
        .with_value_to_string(formatters::v2s_f32_hz_then_khz(1))
        .with_string_to_value(formatters::s2v_f32_hz_then_khz())
}

impl Default for PlateParams {
    fn default() -> Self {
        Self {
            editor_state: EguiEditorState::from_size(editor::size(), 1.0),
            preset_name: Arc::new(RwLock::new("Init".to_string())),
            bypass: BoolParam::new("Bypass", false).make_bypass(),
            power_on: Arc::new(AtomicBool::new(true)),
            predelay: FloatParam::new(
                "Pre-Delay",
                10.0,
                FloatRange::Skewed { min: 0.0, max: 250.0, factor: 0.5 },
            )
            .with_unit(" ms")
            .with_value_to_string(formatters::v2s_f32_rounded(1)),
            time: FloatParam::new(
                "Reverb Time",
                2.5,
                FloatRange::Skewed { min: 0.1, max: 20.0, factor: 0.4 },
            )
            .with_unit(" s")
            .with_value_to_string(formatters::v2s_f32_rounded(2)),
            damping: hz("Damping", 5000.0, 500.0, 20000.0, 0.3),
            bandwidth: hz("Bandwidth", 10000.0, 500.0, 20000.0, 0.3),
            diffusion: pct("Diffusion", 1.0),
            density: pct("Density", 1.0),
            modulation: pct("Modulation", 0.35),
            deess: pct("De-Ess", 0.7),
            lowcut: hz("Low Cut", 80.0, 20.0, 1000.0, 0.4),
            highcut: hz("High Cut", 10000.0, 1000.0, 20000.0, 0.4),
            width: pct("Width", 1.0),
            mix: pct("Mix", 0.3),
            reverb_on: Arc::new(AtomicBool::new(true)),
            eq_on: Arc::new(AtomicBool::new(true)),
            eq_bands: std::array::from_fn(BandParamSet::new),
        }
    }
}

impl Default for PlateReverb {
    fn default() -> Self {
        crate::update::Updater::shared().check_on_startup();
        Self {
            params: Arc::new(PlateParams::default()),
            engine: engine::PlateReverb::new(),
            shared: Arc::new(Shared {
                sample_rate: AtomicF32::new(44100.0),
                input_tap: SampleTap::default(),
                wet_tap: SampleTap::default(),
                out_peak: [AtomicF32::new(0.0), AtomicF32::new(0.0)],
            }),
            active: 1.0,
            in_scratch: Vec::new(),
            wet_scratch: Vec::new(),
        }
    }
}

impl PlateReverb {
    fn engine_params(&self) -> engine::Params {
        let p = &self.params;
        engine::Params {
            predelay_ms: p.predelay.value() as f64,
            reverb_time: p.time.value() as f64,
            damp_hz: p.damping.value() as f64,
            bandwidth_hz: p.bandwidth.value() as f64,
            diffusion: p.diffusion.value() as f64,
            density: p.density.value() as f64,
            deess: p.deess.value() as f64,
            mod_depth: p.modulation.value() as f64,
            low_cut_hz: p.lowcut.value() as f64,
            high_cut_hz: p.highcut.value() as f64,
            width: p.width.value() as f64,
            mix: if p.reverb_on.load(Ordering::Relaxed) { p.mix.value() as f64 } else { 0.0 },
            eq_on: p.eq_on.load(Ordering::Relaxed),
            eq: std::array::from_fn(|i| p.eq_bands[i].band()),
        }
    }
}

impl Plugin for PlateReverb {
    const NAME: &'static str = "Plate Reverb";
    const VENDOR: &'static str = "Theplayer";
    const URL: &'static str = "https://github.com/Theplayernew/PlateReverb";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        },
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(1),
            main_output_channels: NonZeroU32::new(1),
            ..AudioIOLayout::const_default()
        },
    ];

    type Editor = editor::PlateEditor;
    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Self::Editor> {
        editor::create(self.params.clone(), self.shared.clone())
    }

    fn activate(
        &mut self,
        _layout: &AudioIOLayout,
        config: &BufferConfig,
        _ctx: &mut impl ActivateContext<Self>,
    ) -> bool {
        let sr = config.sample_rate as f64;
        self.engine.prepare(sr);
        self.active = if self.params.enabled() { 1.0 } else { 0.0 };
        self.engine.set_params(&self.engine_params());
        self.shared.sample_rate.store(config.sample_rate, Ordering::Relaxed);
        let cap = config.max_buffer_size as usize;
        self.in_scratch = Vec::with_capacity(cap);
        self.wet_scratch = Vec::with_capacity(cap);
        true
    }

    fn reset(&mut self) {
        self.engine.reset();
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        _ctx: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        self.engine.set_params(&self.engine_params());
        // Only feed the spectrum taps while the editor is open (and the scratch buffers fit).
        let n = buffer.samples();
        let gui = self.params.editor_state.is_open() && n <= self.in_scratch.capacity();
        self.in_scratch.clear();
        self.wet_scratch.clear();

        let on = self.params.enabled();
        let step = 1.0 / (0.01 * self.engine.sample_rate());
        if !on && self.active == 0.0 {
            // fully off: drop the tail so it cannot come back on re-enable
            self.engine.reset();
            self.engine.wet_l = 0.0;
            self.engine.wet_r = 0.0;
        }
        let channels = buffer.as_slice();
        let mono = channels.len() == 1;
        let mut peak = [0.0f32; 2];
        for i in 0..n {
            let l = channels[0][i] as f64;
            let r = if mono { l } else { channels[1][i] as f64 };
            // ~10 ms linear crossfade between processed and untouched audio
            self.active = (self.active + if on { step } else { -step }).clamp(0.0, 1.0);
            let (ol, or) = if self.active > 0.0 {
                let (wl, wr) = self.engine.process(l, r);
                (l + self.active * (wl - l), r + self.active * (wr - r))
            } else {
                (l, r)
            };
            channels[0][i] = ol as f32;
            if !mono {
                channels[1][i] = or as f32;
            }
            peak = [peak[0].max(ol.abs() as f32), peak[1].max(or.abs() as f32)];
            if gui {
                self.in_scratch.push((0.5 * (l + r)) as f32);
                self.wet_scratch.push((0.5 * (self.engine.wet_l + self.engine.wet_r)) as f32);
            }
        }

        for (shared, p) in self.shared.out_peak.iter().zip(peak) {
            shared.fetch_max(p, Ordering::Relaxed);
        }

        if gui {
            self.shared.input_tap.push_block(self.in_scratch.iter().copied());
            self.shared.wet_tap.push_block(self.wet_scratch.iter().copied());
        }
        let tail = self.params.time.value() + 0.25;
        ProcessStatus::Tail((tail * self.engine.sample_rate() as f32) as u32)
    }
}

impl ClapPlugin for PlateReverb {
    const CLAP_ID: &'static str = "audio.plate.plate-reverb";
    const CLAP_DESCRIPTION: Option<&'static str> =
        Some("Dattorro plate reverb with 5-band reverb EQ and spectrum view");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] =
        &[ClapFeature::AudioEffect, ClapFeature::Reverb, ClapFeature::Stereo, ClapFeature::Mono];
}

impl Vst3Plugin for PlateReverb {
    const VST3_CLASS_ID: [u8; 16] = *b"PlateAudioPlRv01";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] =
        &[Vst3SubCategory::Fx, Vst3SubCategory::Reverb];
}

nice_export_vst3!(PlateReverb);
