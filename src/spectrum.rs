//! Lock-free sample tap (audio thread -> GUI thread) and an FFT analyser for the spectrum view.
use realfft::{num_complex::Complex32, RealFftPlanner, RealToComplex};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;

pub const FFT_SIZE: usize = 4096;
const RING_SIZE: usize = 8192;
pub const NUM_BINS: usize = FFT_SIZE / 2 + 1;
pub const FLOOR_DB: f32 = -100.0;

/// Single-producer ring buffer of mono samples. The audio thread writes, the GUI reads the most
/// recent `FFT_SIZE` samples. Occasional torn reads only affect the visualisation.
pub struct SampleTap {
    buf: Vec<AtomicU32>,
    write: AtomicUsize,
}

impl Default for SampleTap {
    fn default() -> Self {
        Self { buf: (0..RING_SIZE).map(|_| AtomicU32::new(0)).collect(), write: AtomicUsize::new(0) }
    }
}

impl SampleTap {
    /// Audio thread only.
    #[inline]
    pub fn push_block(&self, samples: impl Iterator<Item = f32>) {
        let mut w = self.write.load(Ordering::Relaxed);
        for s in samples {
            self.buf[w & (RING_SIZE - 1)].store(s.to_bits(), Ordering::Relaxed);
            w = w.wrapping_add(1);
        }
        self.write.store(w, Ordering::Release);
    }

    pub fn read_latest(&self, out: &mut [f32; FFT_SIZE]) {
        let w = self.write.load(Ordering::Acquire);
        let start = w.wrapping_sub(FFT_SIZE);
        for (i, o) in out.iter_mut().enumerate() {
            *o = f32::from_bits(self.buf[start.wrapping_add(i) & (RING_SIZE - 1)].load(Ordering::Relaxed));
        }
    }
}

/// GUI-side analyser: Hann-windowed FFT, magnitude in dBFS (full-scale sine = 0 dB), with fast
/// attack and slow release smoothing.
pub struct Analyzer {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    norm: f32,
    time: Box<[f32; FFT_SIZE]>,
    spec: Vec<Complex32>,
    scratch: Vec<Complex32>,
    pub db: Vec<f32>,
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl Analyzer {
    pub fn new() -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FFT_SIZE);
        let window: Vec<f32> = (0..FFT_SIZE)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / FFT_SIZE as f32).cos())
            .collect();
        let norm = 2.0 / window.iter().sum::<f32>();
        Self {
            spec: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
            window,
            norm,
            time: Box::new([0.0; FFT_SIZE]),
            db: vec![FLOOR_DB; NUM_BINS],
        }
    }

    /// Pull the latest samples from `tap` and update the smoothed spectrum. `dt` is the time since
    /// the previous call in seconds.
    pub fn update(&mut self, tap: &SampleTap, dt: f32) {
        tap.read_latest(&mut self.time);
        for (x, w) in self.time.iter_mut().zip(&self.window) {
            *x *= w;
        }
        if self.fft.process_with_scratch(&mut *self.time, &mut self.spec, &mut self.scratch).is_err() {
            return;
        }
        let release = 1.0 - (-dt / 0.25).exp();
        for (d, c) in self.db.iter_mut().zip(&self.spec) {
            let new = (20.0 * (c.norm() * self.norm).max(1e-9).log10()).max(FLOOR_DB);
            *d = if new > *d { *d + (new - *d) * 0.6 } else { *d + (new - *d) * release };
        }
    }

    /// Spectrum level in dB at a frequency range (max over covered bins), for log-axis drawing.
    pub fn level_db(&self, f_lo: f32, f_hi: f32, sample_rate: f32) -> f32 {
        let bin_hz = sample_rate / FFT_SIZE as f32;
        let lo = ((f_lo / bin_hz).floor() as usize).min(NUM_BINS - 1);
        let hi = ((f_hi / bin_hz).ceil() as usize).clamp(lo, NUM_BINS - 1);
        if hi - lo < 1 {
            // below one bin per pixel: interpolate between neighbours
            let pos = (0.5 * (f_lo + f_hi)) / bin_hz;
            let i = (pos.floor() as usize).min(NUM_BINS - 2);
            let fr = (pos - i as f32).clamp(0.0, 1.0);
            return self.db[i] + fr * (self.db[i + 1] - self.db[i]);
        }
        self.db[lo..=hi].iter().cloned().fold(FLOOR_DB, f32::max)
    }
}
