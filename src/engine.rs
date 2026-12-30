//! Dattorro-style plate reverb engine (Dattorro, "Effect Design Part 1", JAES 1997).
//! Pure Rust, no plugin-framework dependency. Stereo in / stereo out, 64-bit internally.
use crate::eq::{self, BandParams, StereoEq, NUM_BANDS};
use std::f64::consts::PI;

struct Delay {
    buf: Vec<f64>,
    mask: usize,
    pos: usize,
}

impl Delay {
    fn new() -> Self {
        Self { buf: vec![0.0; 1], mask: 0, pos: 0 }
    }
    fn init(&mut self, max_samples: usize) {
        let mut n = 1;
        while n < max_samples + 8 {
            n <<= 1;
        }
        self.buf = vec![0.0; n];
        self.mask = n - 1;
        self.pos = 0;
    }
    fn clear(&mut self) {
        self.buf.fill(0.0);
    }
    #[inline]
    fn write(&mut self, v: f64) {
        self.buf[self.pos] = v;
        self.pos = (self.pos + 1) & self.mask;
    }
    /// `d = 1` is the most recently written sample.
    #[inline]
    fn read(&self, d: usize) -> f64 {
        self.buf[self.pos.wrapping_sub(d) & self.mask]
    }
    /// 4-point Hermite interpolation (`d >= 2`): far less high-frequency loss and modulation
    /// noise than linear interpolation.
    #[inline]
    fn read_frac(&self, d: f64) -> f64 {
        let i = d as usize;
        let f = d - i as f64;
        let (xm, x0, x1, x2) = (self.read(i - 1), self.read(i), self.read(i + 1), self.read(i + 2));
        let c1 = 0.5 * (x1 - xm);
        let c2 = xm - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
        let c3 = 0.5 * (x2 - xm) + 1.5 * (x0 - x1);
        ((c3 * f + c2) * f + c1) * f + x0
    }
}

struct Allpass {
    d: Delay,
    n: usize,
}

impl Allpass {
    fn new() -> Self {
        Self { d: Delay::new(), n: 1 }
    }
    fn init(&mut self, len: usize, max_extra: usize) {
        self.n = len.max(2);
        self.d.init(self.n + max_extra + 4);
    }
    #[inline]
    fn process(&mut self, x: f64, g: f64) -> f64 {
        let z = self.d.read(self.n);
        let w = x - g * z;
        self.d.write(w);
        z + g * w
    }
    #[inline]
    fn process_mod(&mut self, x: f64, g: f64, m: f64) -> f64 {
        let z = self.d.read_frac(self.n as f64 + m);
        let w = x - g * z;
        self.d.write(w);
        z + g * w
    }
}

#[derive(Clone, Copy, Default)]
struct OnePoleLp {
    z: f64,
}

impl OnePoleLp {
    /// `a` is the pole.
    #[inline]
    fn process(&mut self, x: f64, a: f64) -> f64 {
        self.z = (1.0 - a) * x + a * self.z;
        self.z
    }
    fn coeff(hz: f64, sr: f64) -> f64 {
        (-2.0 * PI * hz.min(0.49 * sr) / sr).exp()
    }
}

/// Level-independent de-esser for the reverb send: when the band above ~4 kHz dominates the
/// signal (sibilants, hats, pick clicks), only that band is turned down.
#[derive(Clone, Copy, Default)]
struct DeEsser {
    lp: OnePoleLp,
    env_hf: f64,
    env_all: f64,
}

impl DeEsser {
    #[inline]
    fn process(&mut self, x: f64, amount: f64, split_a: f64, att: f64, rel: f64) -> f64 {
        let hf = x - self.lp.process(x, split_a);
        let follow = |env: &mut f64, v: f64| {
            let a = if v > *env { att } else { rel };
            *env = v + a * (*env - v);
        };
        follow(&mut self.env_hf, hf.abs());
        follow(&mut self.env_all, x.abs());
        let limit = 0.15 * self.env_all;
        let gain = if self.env_hf > limit { limit / self.env_hf } else { 1.0 };
        x - amount * (1.0 - gain) * hf
    }
}

/// Tank delay lengths (allpasses and delay lines) at Dattorro's 29761 Hz reference rate.
const LOOP_SAMPLES: f64 = 21589.0;

/// Approximate RT60 in seconds at `hz`, including the loss from the two damping filters.
/// `reverb_time` is the low/mid RT60. Used by the editor's decay display.
pub fn decay_time(reverb_time: f64, damp_hz: f64, hz: f64, sr: f64) -> f64 {
    let loop_sec = LOOP_SAMPLES / 29761.0;
    let a = OnePoleLp::coeff(damp_hz, sr);
    let w = 2.0 * PI * hz.min(0.49 * sr) / sr;
    let power = (1.0 - a).powi(2) / (1.0 - 2.0 * a * w.cos() + a * a);
    // dB lost per trip round the tank: feedback gain, then two damping filters
    let loss = 60.0 * loop_sec / reverb_time - 20.0 * power.log10();
    60.0 * loop_sec / loss
}

#[derive(Clone, Copy, Debug)]
pub struct Params {
    pub predelay_ms: f64,
    /// Seconds (RT60, low/mid frequencies).
    pub reverb_time: f64,
    /// Tank high-frequency damping.
    pub damp_hz: f64,
    /// Input lowpass.
    pub bandwidth_hz: f64,
    pub diffusion: f64,
    /// How many echoes the plate produces, 0 (separate repeats) to 1 (the classic smooth plate).
    pub density: f64,
    /// Amount of sibilance/transient taming on the reverb input, 0..1.
    pub deess: f64,
    pub mod_depth: f64,
    pub low_cut_hz: f64,
    pub high_cut_hz: f64,
    pub width: f64,
    pub mix: f64,
    pub eq_on: bool,
    pub eq: [BandParams; NUM_BANDS],
}

impl Default for Params {
    fn default() -> Self {
        Self {
            predelay_ms: 10.0,
            reverb_time: 2.5,
            damp_hz: 5000.0,
            bandwidth_hz: 10000.0,
            diffusion: 1.0,
            density: 1.0,
            mod_depth: 0.35,
            deess: 0.7,
            low_cut_hz: 80.0,
            high_cut_hz: 10000.0,
            width: 1.0,
            mix: 0.3,
            eq_on: true,
            eq: eq::default_bands(),
        }
    }
}

const EQ_UPDATE_INTERVAL: u32 = 16;

pub struct PlateReverb {
    sr: f64,
    scale: f64,
    smooth_a: f64,
    lfo_phase: f64,
    lfo2_phase: f64,
    pre_r: Delay,
    in_ap_r: [Allpass; 4],
    bw_r: OnePoleLp,
    ess_l: DeEsser,
    ess_r: DeEsser,
    eq_mix: f64,
    loop_sec: f64,
    cur: Params,
    target: Params,
    pre: Delay,
    in_ap: [Allpass; 4],
    apf1_l: Allpass,
    apf1_r: Allpass,
    apf2_l: Allpass,
    apf2_r: Allpass,
    dl1_l: Delay,
    dl1_r: Delay,
    dl2_l: Delay,
    dl2_r: Delay,
    n_dl1_l: usize,
    n_dl1_r: usize,
    n_dl2_l: usize,
    n_dl2_r: usize,
    t_l: [usize; 7],
    t_r: [usize; 7],
    bw: OnePoleLp,
    damp_l: OnePoleLp,
    damp_r: OnePoleLp,
    hp_l: OnePoleLp,
    hp_r: OnePoleLp,
    lp_l: OnePoleLp,
    lp_r: OnePoleLp,
    last_l: f64,
    last_r: f64,
    eq: StereoEq,
    eq_counter: u32,
    /// Wet signal of the most recent `process` call (after filters + EQ, before width/mix).
    pub wet_l: f64,
    pub wet_r: f64,
}

impl Default for PlateReverb {
    fn default() -> Self {
        Self::new()
    }
}

impl PlateReverb {
    pub fn new() -> Self {
        let mut r = Self {
            sr: 44100.0,
            scale: 1.0,
            smooth_a: 0.99,
            lfo_phase: 0.0,
            lfo2_phase: 0.0,
            pre_r: Delay::new(),
            in_ap_r: [Allpass::new(), Allpass::new(), Allpass::new(), Allpass::new()],
            bw_r: Default::default(),
            ess_l: Default::default(),
            ess_r: Default::default(),
            eq_mix: 1.0,
            loop_sec: 0.72,
            cur: Params::default(),
            target: Params::default(),
            pre: Delay::new(),
            in_ap: [Allpass::new(), Allpass::new(), Allpass::new(), Allpass::new()],
            apf1_l: Allpass::new(),
            apf1_r: Allpass::new(),
            apf2_l: Allpass::new(),
            apf2_r: Allpass::new(),
            dl1_l: Delay::new(),
            dl1_r: Delay::new(),
            dl2_l: Delay::new(),
            dl2_r: Delay::new(),
            n_dl1_l: 1,
            n_dl1_r: 1,
            n_dl2_l: 1,
            n_dl2_r: 1,
            t_l: [0; 7],
            t_r: [0; 7],
            bw: Default::default(),
            damp_l: Default::default(),
            damp_r: Default::default(),
            hp_l: Default::default(),
            hp_r: Default::default(),
            lp_l: Default::default(),
            lp_r: Default::default(),
            last_l: 0.0,
            last_r: 0.0,
            eq: StereoEq::default(),
            eq_counter: 0,
            wet_l: 0.0,
            wet_r: 0.0,
        };
        r.prepare(44100.0);
        r
    }

    pub fn prepare(&mut self, sample_rate: f64) {
        self.sr = sample_rate;
        let sr = sample_rate;
        let k = sr / 29761.0; // Dattorro's reference rate
        let s = |v: f64| ((v * k).round() as usize).max(2);
        let t = |v: f64| ((v * k).round() as usize).max(1);
        self.scale = k;

        self.pre.init((0.3 * sr) as usize + 4);
        for (ap, len) in self.in_ap.iter_mut().zip([142.0, 107.0, 379.0, 277.0]) {
            ap.init(s(len), 0);
        }

        self.pre_r.init((0.3 * sr) as usize + 4);
        for (ap, len) in self.in_ap_r.iter_mut().zip([151.0, 113.0, 367.0, 293.0]) {
            ap.init(s(len), 0);
        }

        let mod_room = (14.0 * k).ceil() as usize + 2;
        self.apf1_l.init(s(672.0), mod_room);
        self.apf1_r.init(s(908.0), mod_room);
        self.dl1_l.init(s(4453.0));
        self.dl1_r.init(s(4217.0));
        self.apf2_l.init(s(1800.0), 0);
        self.apf2_r.init(s(2656.0), 0);
        self.dl2_l.init(s(3720.0));
        self.dl2_r.init(s(3163.0));
        self.n_dl1_l = s(4453.0);
        self.n_dl1_r = s(4217.0);
        self.n_dl2_l = s(3720.0);
        self.n_dl2_r = s(3163.0);

        for (d, v) in self.t_l.iter_mut().zip([266.0, 2974.0, 1913.0, 1996.0, 1990.0, 187.0, 1066.0]) {
            *d = t(v);
        }
        for (d, v) in self.t_r.iter_mut().zip([353.0, 3627.0, 1228.0, 2673.0, 2111.0, 335.0, 121.0]) {
            *d = t(v);
        }

        self.loop_sec = (self.apf1_l.n
            + self.n_dl1_l
            + self.apf2_l.n
            + self.n_dl2_l
            + self.apf1_r.n
            + self.n_dl1_r
            + self.apf2_r.n
            + self.n_dl2_r) as f64
            / sr;
        self.smooth_a = (-1.0 / (0.03 * sr)).exp();
        self.reset();
        self.cur = self.target;
        self.eq.set(&self.cur.eq, sr);
        self.eq_mix = if self.cur.eq_on { 1.0 } else { 0.0 };
    }

    pub fn reset(&mut self) {
        self.pre.clear();
        self.pre_r.clear();
        for a in &mut self.in_ap_r {
            a.d.clear();
        }
        self.bw_r = Default::default();
        self.ess_l = Default::default();
        self.ess_r = Default::default();
        self.lfo2_phase = 0.0;
        for a in &mut self.in_ap {
            a.d.clear();
        }
        for a in [&mut self.apf1_l, &mut self.apf1_r, &mut self.apf2_l, &mut self.apf2_r] {
            a.d.clear();
        }
        for d in [&mut self.dl1_l, &mut self.dl1_r, &mut self.dl2_l, &mut self.dl2_r] {
            d.clear();
        }
        self.bw = Default::default();
        self.damp_l = Default::default();
        self.damp_r = Default::default();
        self.hp_l = Default::default();
        self.hp_r = Default::default();
        self.lp_l = Default::default();
        self.lp_r = Default::default();
        self.last_l = 0.0;
        self.last_r = 0.0;
        self.lfo_phase = 0.0;
        self.eq.reset();
        self.eq_counter = 0;
    }

    pub fn set_params(&mut self, p: &Params) {
        self.target = *p;
    }

    pub fn sample_rate(&self) -> f64 {
        self.sr
    }

    pub fn process(&mut self, in_l: f64, in_r: f64) -> (f64, f64) {
        // parameter smoothing
        let a = self.smooth_a;
        let a_smooth = a;
        let sm = |c: &mut f64, t: f64| *c = t + a * (*c - t);
        let (c, t) = (&mut self.cur, &self.target);
        // slower glide: a fast-moving delay line is audible as a zip
        c.predelay_ms = t.predelay_ms + (0.2 * a + 0.8) * (c.predelay_ms - t.predelay_ms);
        sm(&mut c.deess, t.deess);
        sm(&mut c.reverb_time, t.reverb_time);
        sm(&mut c.damp_hz, t.damp_hz);
        sm(&mut c.bandwidth_hz, t.bandwidth_hz);
        sm(&mut c.diffusion, t.diffusion);
        sm(&mut c.density, t.density);
        sm(&mut c.mod_depth, t.mod_depth);
        sm(&mut c.low_cut_hz, t.low_cut_hz);
        sm(&mut c.high_cut_hz, t.high_cut_hz);
        sm(&mut c.width, t.width);
        sm(&mut c.mix, t.mix);
        for i in 0..NUM_BANDS {
            sm(&mut c.eq[i].freq, t.eq[i].freq);
            sm(&mut c.eq[i].gain_db, t.eq[i].gain_db);
            sm(&mut c.eq[i].q, t.eq[i].q);
        }
        c.eq_on = t.eq_on;

        // Feedback gain from RT60: one trip round the figure-eight takes loop_sec and passes
        // through 4 feedback gains (2 per branch), so  fb^4 = 10^(-3 * loop_sec / RT60).
        let sr = self.sr;
        let cur = self.cur;
        let rt = cur.reverb_time.max(0.05);
        let fb = 10f64.powf(-3.0 * self.loop_sec / (4.0 * rt)).min(0.997);
        let damp_a = OnePoleLp::coeff(cur.damp_hz, sr);
        let bw_a = OnePoleLp::coeff(cur.bandwidth_hz, sr);
        // Density sets how many echoes there are: it opens the tank allpasses and, with them, most
        // of the input smearing. Diffusion only softens the input. At 100% of both it is the
        // classic plate.
        let input = cur.diffusion * (0.1 + 0.9 * cur.density);
        let g1 = 0.75 * input;
        let g2 = 0.625 * input;
        let gd1 = 0.70 * cur.density;
        let gd2 = (fb + 0.15).clamp(0.25, 0.5) * cur.density;

        // input: two decorrelated diffuser chains keep some of the source's stereo image
        let pd = (cur.predelay_ms * 0.001 * sr).max(2.0);
        let mut xl = self.pre.read_frac(pd);
        let mut xr = self.pre_r.read_frac(pd);
        self.pre.write(0.75 * in_l + 0.25 * in_r);
        self.pre_r.write(0.75 * in_r + 0.25 * in_l);
        let split_a = OnePoleLp::coeff(4000.0, sr);
        let att = (-1.0 / (0.0005 * sr)).exp();
        let rel = (-1.0 / (0.06 * sr)).exp();
        xl = self.ess_l.process(xl, cur.deess, split_a, att, rel);
        xr = self.ess_r.process(xr, cur.deess, split_a, att, rel);
        xl = self.bw.process(xl, bw_a);
        xr = self.bw_r.process(xr, bw_a);
        for (i, g) in [g1, g1, g2, g2].into_iter().enumerate() {
            xl = self.in_ap[i].process(xl, g);
            xr = self.in_ap_r[i].process(xr, g);
        }

        // two incommensurate LFOs, so the modulation never repeats audibly
        self.lfo_phase = (self.lfo_phase + 0.71 / sr).fract();
        self.lfo2_phase = (self.lfo2_phase + 1.13 / sr).fract();
        let depth = cur.mod_depth * 12.0 * self.scale;
        let (p1, p2) = (2.0 * PI * self.lfo_phase, 2.0 * PI * self.lfo2_phase);
        let mod_l = depth * (0.7 * p1.sin() + 0.3 * p2.sin());
        let mod_r = depth * (0.7 * p1.cos() + 0.3 * p2.cos());

        // tank: left branch
        let a = self.apf1_l.process_mod(xl + self.last_r, -gd1, mod_l);
        let d1 = self.dl1_l.read(self.n_dl1_l);
        self.dl1_l.write(a);
        let b = self.damp_l.process(d1, damp_a) * fb;
        let c = self.apf2_l.process(b, gd2);
        let d2 = self.dl2_l.read(self.n_dl2_l);
        self.dl2_l.write(c);
        let new_l = d2 * fb;

        // tank: right branch
        let a2 = self.apf1_r.process_mod(xr + self.last_l, -gd1, mod_r);
        let e1 = self.dl1_r.read(self.n_dl1_r);
        self.dl1_r.write(a2);
        let b2 = self.damp_r.process(e1, damp_a) * fb;
        let c2 = self.apf2_r.process(b2, gd2);
        let e2 = self.dl2_r.read(self.n_dl2_r);
        self.dl2_r.write(c2);
        let new_r = e2 * fb;

        self.last_l = new_l;
        self.last_r = new_r;

        // output taps
        let (tl, tr) = (&self.t_l, &self.t_r);
        let mut wl = self.dl1_r.read(tl[0]) + self.dl1_r.read(tl[1]) - self.apf2_r.d.read(tl[2])
            + self.dl2_r.read(tl[3])
            - self.dl1_l.read(tl[4])
            - self.apf2_l.d.read(tl[5])
            - self.dl2_l.read(tl[6]);
        let mut wr = self.dl1_l.read(tr[0]) + self.dl1_l.read(tr[1]) - self.apf2_l.d.read(tr[2])
            + self.dl2_l.read(tr[3])
            - self.dl1_r.read(tr[4])
            - self.apf2_r.d.read(tr[5])
            - self.dl2_r.read(tr[6]);
        wl *= 0.6;
        wr *= 0.6;

        // wet filtering: highpass (LP-subtract) then lowpass
        let hp_a = OnePoleLp::coeff(cur.low_cut_hz, sr);
        let lp_a = OnePoleLp::coeff(cur.high_cut_hz, sr);
        wl -= self.hp_l.process(wl, hp_a);
        wr -= self.hp_r.process(wr, hp_a);
        wl = self.lp_l.process(wl, lp_a);
        wr = self.lp_r.process(wr, lp_a);

        // 5-band reverb EQ, crossfaded in/out so toggling it never clicks
        let want = if cur.eq_on { 1.0 } else { 0.0 };
        self.eq_mix = want + a_smooth * (self.eq_mix - want);
        if self.eq_counter == 0 {
            self.eq.set(&cur.eq, sr);
        }
        self.eq_counter = (self.eq_counter + 1) % EQ_UPDATE_INTERVAL;
        let (l, r) = self.eq.process(wl, wr);
        wl += self.eq_mix * (l - wl);
        wr += self.eq_mix * (r - wr);
        self.wet_l = wl;
        self.wet_r = wr;

        // width
        let m = 0.5 * (wl + wr);
        let s = 0.5 * (wl - wr) * cur.width;
        wl = m + s;
        wr = m - s;

        // equal-power mix
        let wet_g = (cur.mix * 0.5 * PI).sin();
        let dry_g = (cur.mix * 0.5 * PI).cos();
        (in_l * dry_g + wl * wet_g, in_r * dry_g + wr * wet_g)
    }
}
