//! 5-band parametric EQ used on the reverb's wet path (framework-free, 64-bit).
//!
//! Band layout: low shelf, three peaking bands, high shelf. Biquads are RBJ cookbook designs in
//! transposed direct form II.
use std::f64::consts::PI;

pub const NUM_BANDS: usize = 5;
pub const GAIN_RANGE_DB: f64 = 18.0;
pub const FREQ_MIN: f64 = 20.0;
pub const FREQ_MAX: f64 = 20_000.0;
pub const Q_MIN: f64 = 0.2;
pub const Q_MAX: f64 = 10.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BandKind {
    LowShelf,
    Peak,
    HighShelf,
}

pub const BAND_KINDS: [BandKind; NUM_BANDS] = [
    BandKind::LowShelf,
    BandKind::Peak,
    BandKind::Peak,
    BandKind::Peak,
    BandKind::HighShelf,
];
pub const DEFAULT_FREQS: [f64; NUM_BANDS] = [100.0, 400.0, 1500.0, 5000.0, 10_000.0];
pub const DEFAULT_QS: [f64; NUM_BANDS] = [0.71, 1.0, 1.0, 1.0, 0.71];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BandParams {
    pub freq: f64,
    pub gain_db: f64,
    pub q: f64,
}

impl BandParams {
    pub const fn flat(freq: f64, q: f64) -> Self {
        Self { freq, gain_db: 0.0, q }
    }
}

pub fn default_bands() -> [BandParams; NUM_BANDS] {
    std::array::from_fn(|i| BandParams::flat(DEFAULT_FREQS[i], DEFAULT_QS[i]))
}

/// Normalised biquad coefficients (a0 = 1).
#[derive(Clone, Copy, Debug)]
pub struct Coeffs {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Coeffs {
    pub const IDENTITY: Coeffs = Coeffs { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 };

    pub fn is_identity(&self) -> bool {
        self.b0 == 1.0 && self.b1 == 0.0 && self.b2 == 0.0 && self.a1 == 0.0 && self.a2 == 0.0
    }

    pub fn design(kind: BandKind, p: BandParams, sr: f64) -> Coeffs {
        if p.gain_db.abs() < 0.005 {
            return Coeffs::IDENTITY;
        }
        let f = p.freq.clamp(10.0, 0.45 * sr);
        let q = p.q.clamp(Q_MIN, Q_MAX);
        let a = 10f64.powf(p.gain_db / 40.0);
        let w0 = 2.0 * PI * f / sr;
        let (sw, cw) = w0.sin_cos();
        let alpha = sw / (2.0 * q);
        let (b0, b1, b2, a0, a1, a2);
        match kind {
            BandKind::Peak => {
                b0 = 1.0 + alpha * a;
                b1 = -2.0 * cw;
                b2 = 1.0 - alpha * a;
                a0 = 1.0 + alpha / a;
                a1 = -2.0 * cw;
                a2 = 1.0 - alpha / a;
            }
            BandKind::LowShelf => {
                let beta = 2.0 * a.sqrt() * alpha;
                b0 = a * ((a + 1.0) - (a - 1.0) * cw + beta);
                b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cw);
                b2 = a * ((a + 1.0) - (a - 1.0) * cw - beta);
                a0 = (a + 1.0) + (a - 1.0) * cw + beta;
                a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cw);
                a2 = (a + 1.0) + (a - 1.0) * cw - beta;
            }
            BandKind::HighShelf => {
                let beta = 2.0 * a.sqrt() * alpha;
                b0 = a * ((a + 1.0) + (a - 1.0) * cw + beta);
                b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cw);
                b2 = a * ((a + 1.0) + (a - 1.0) * cw - beta);
                a0 = (a + 1.0) - (a - 1.0) * cw + beta;
                a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cw);
                a2 = (a + 1.0) - (a - 1.0) * cw - beta;
            }
        }
        Coeffs { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0 }
    }

    /// Magnitude response in dB at `f` Hz.
    pub fn magnitude_db(&self, f: f64, sr: f64) -> f64 {
        let w = 2.0 * PI * f / sr;
        let (c1, c2) = (w.cos(), (2.0 * w).cos());
        let num = self.b0 * self.b0
            + self.b1 * self.b1
            + self.b2 * self.b2
            + 2.0 * (self.b0 * self.b1 + self.b1 * self.b2) * c1
            + 2.0 * self.b0 * self.b2 * c2;
        let den = 1.0
            + self.a1 * self.a1
            + self.a2 * self.a2
            + 2.0 * (self.a1 + self.a1 * self.a2) * c1
            + 2.0 * self.a2 * c2;
        10.0 * (num.max(1e-30) / den.max(1e-30)).log10()
    }
}

/// Combined magnitude response (dB) of all bands at `f`, for drawing the EQ curve.
pub fn response_db(bands: &[BandParams; NUM_BANDS], f: f64, sr: f64) -> f64 {
    (0..NUM_BANDS)
        .map(|i| Coeffs::design(BAND_KINDS[i], bands[i], sr).magnitude_db(f, sr))
        .sum()
}

#[derive(Clone, Copy, Default)]
struct Biquad {
    z1: f64,
    z2: f64,
}

impl Biquad {
    #[inline]
    fn process(&mut self, c: &Coeffs, x: f64) -> f64 {
        let y = c.b0 * x + self.z1;
        self.z1 = c.b1 * x - c.a1 * y + self.z2;
        self.z2 = c.b2 * x - c.a2 * y;
        y
    }
}

/// Stereo 5-band EQ.
pub struct StereoEq {
    coeffs: [Coeffs; NUM_BANDS],
    state: [[Biquad; 2]; NUM_BANDS],
}

impl Default for StereoEq {
    fn default() -> Self {
        Self { coeffs: [Coeffs::IDENTITY; NUM_BANDS], state: [[Biquad::default(); 2]; NUM_BANDS] }
    }
}

impl StereoEq {
    pub fn reset(&mut self) {
        self.state = [[Biquad::default(); 2]; NUM_BANDS];
    }

    pub fn set(&mut self, bands: &[BandParams; NUM_BANDS], sr: f64) {
        for i in 0..NUM_BANDS {
            self.coeffs[i] = Coeffs::design(BAND_KINDS[i], bands[i], sr);
            if self.coeffs[i].is_identity() {
                self.state[i] = [Biquad::default(); 2]; // bypassed bands must not keep stale state
            }
        }
    }

    #[inline]
    pub fn process(&mut self, mut l: f64, mut r: f64) -> (f64, f64) {
        for i in 0..NUM_BANDS {
            let c = &self.coeffs[i];
            if c.is_identity() {
                continue;
            }
            l = self.state[i][0].process(c, l);
            r = self.state[i][1].process(c, r);
        }
        (l, r)
    }
}
