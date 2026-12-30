//! Engine checks: stability + measured RT60 (port of the original C++ test), plus EQ and spectrum.
use plate_reverb::engine::{Params, PlateReverb};
use plate_reverb::eq::{self, BandKind, BandParams, Coeffs, StereoEq, NUM_BANDS};
use plate_reverb::spectrum::{Analyzer, SampleTap, FFT_SIZE};

fn measured_rt60(sr: f64, rt: f64) -> f64 {
    let mut r = PlateReverb::new();
    r.prepare(sr);
    let p = Params {
        mix: 1.0,
        reverb_time: rt,
        damp_hz: 20000.0,
        bandwidth_hz: 20000.0,
        low_cut_hz: 20.0,
        high_cut_hz: 20000.0,
        mod_depth: 0.0,
        ..Params::default()
    };
    r.set_params(&p);
    let n = (sr * (rt * 2.0 + 2.0)) as usize;
    let mut e = vec![0.0f64; n];
    for (i, v) in e.iter_mut().enumerate() {
        let x = if i == 0 { 1.0 } else { 0.0 };
        let (l, rr) = r.process(x, x);
        assert!(l.is_finite() && rr.is_finite(), "NaN/inf at sr={sr} rt={rt}");
        *v = l * l + rr * rr;
    }
    // Schroeder backward integration, fit -5..-35 dB, extrapolate to 60 dB
    let mut edc = vec![0.0f64; n];
    let mut acc = 0.0;
    for i in (0..n).rev() {
        acc += e[i];
        edc[i] = acc;
    }
    let (mut t5, mut t35) = (-1.0, -1.0);
    for i in 0..n {
        let db = 10.0 * (edc[i] / edc[0] + 1e-30).log10();
        if t5 < 0.0 && db <= -5.0 {
            t5 = i as f64 / sr;
        }
        if t35 < 0.0 && db <= -35.0 {
            t35 = i as f64 / sr;
            break;
        }
    }
    (t35 - t5) * 2.0
}

#[test]
fn rt60_tracks_setting() {
    for sr in [44100.0, 48000.0, 96000.0] {
        for rt in [0.5, 1.0, 2.5, 6.0] {
            let m = measured_rt60(sr, rt);
            println!("sr={sr:6.0}  set RT60={rt:.1}s  measured={m:.2}s");
            // Very short times run into the tank's own loop length, so they overshoot (the original
            // C++ engine behaves identically); longer times track the setting closely.
            let tol = if rt < 1.0 { 0.65 } else { 0.2 };
            assert!((m / rt - 1.0).abs() < tol, "sr={sr} rt={rt} measured={m}");
        }
    }
}

#[test]
fn stable_at_max_settings() {
    let mut r = PlateReverb::new();
    r.prepare(48000.0);
    let mut p = Params { mix: 1.0, reverb_time: 20.0, mod_depth: 1.0, ..Params::default() };
    for b in p.eq.iter_mut() {
        b.gain_db = eq::GAIN_RANGE_DB; // worst case: every band at full boost
    }
    r.set_params(&p);
    let mut peak = 0.0f64;
    for i in 0..48000 * 40 {
        let x = if i < 48000 { ((i * 7919 % 1000) as f64) / 500.0 - 1.0 } else { 0.0 };
        let (l, rr) = r.process(x, x);
        assert!(l.is_finite() && rr.is_finite());
        peak = peak.max(l.abs()).max(rr.abs());
    }
    println!("20 s / full-mod / full-EQ noise burst: peak out = {peak:.3}");
    assert!(peak < 40.0);
}

#[test]
fn flat_eq_is_transparent() {
    let run = |eq_on: bool| {
        let mut r = PlateReverb::new();
        r.prepare(48000.0);
        r.set_params(&Params { mix: 1.0, eq_on, ..Params::default() });
        (0..24000)
            .map(|i| r.process(if i == 0 { 1.0 } else { 0.0 }, 0.0).0)
            .collect::<Vec<_>>()
    };
    assert_eq!(run(true), run(false));
}

#[test]
fn eq_gain_matches_design_response() {
    let sr = 48000.0;
    for (band, f) in [(0usize, 60.0), (1, 400.0), (2, 1500.0), (3, 5000.0), (4, 14000.0)] {
        for gain in [-12.0, 9.0] {
            let mut bands = eq::default_bands();
            bands[band] = BandParams { freq: eq::DEFAULT_FREQS[band], gain_db: gain, q: eq::DEFAULT_QS[band] };
            let mut e = StereoEq::default();
            e.set(&bands, sr);
            let n = 48000;
            let mut peak = 0.0f64;
            for i in 0..n {
                let x = (2.0 * std::f64::consts::PI * f * i as f64 / sr).sin();
                let (y, _) = e.process(x, x);
                if i > n / 2 {
                    peak = peak.max(y.abs());
                }
            }
            let measured = 20.0 * peak.log10();
            let expected = Coeffs::design(eq::BAND_KINDS[band], bands[band], sr).magnitude_db(f, sr);
            assert!((measured - expected).abs() < 0.1, "band {band} {gain} dB @ {f} Hz: {measured} vs {expected}");
        }
    }
    // centre-frequency gain of a peaking band equals the set gain
    let c = Coeffs::design(BandKind::Peak, BandParams { freq: 1000.0, gain_db: 6.0, q: 1.0 }, sr);
    assert!((c.magnitude_db(1000.0, sr) - 6.0).abs() < 1e-6);
    assert_eq!(NUM_BANDS, 5);
}

#[test]
fn spectrum_finds_sine() {
    let sr = 48000.0f32;
    let tap = SampleTap::default();
    // 3 kHz, amplitude 0.5 => about -6 dBFS
    tap.push_block((0..FFT_SIZE * 2).map(|i| 0.5 * (2.0 * std::f32::consts::PI * 3000.0 * i as f32 / sr).sin()));
    let mut a = Analyzer::new();
    for _ in 0..40 {
        a.update(&tap, 0.016);
    }
    let (bin, db) = a.db.iter().cloned().enumerate().fold((0, -200.0), |m, (i, v)| if v > m.1 { (i, v) } else { m });
    let f = bin as f32 * sr / FFT_SIZE as f32;
    println!("peak at {f:.1} Hz, {db:.2} dBFS");
    assert!((f - 3000.0).abs() < 20.0);
    assert!((db + 6.0).abs() < 1.5);
}

#[test]
fn deess_tames_sibilance_only() {
    let energy = |hz: f64, deess: f64| {
        let mut r = PlateReverb::new();
        r.set_params(&Params { mix: 1.0, deess, ..Params::default() });
        r.prepare(48000.0);
        (0..48000)
            .map(|i| {
                let x = (2.0 * std::f64::consts::PI * hz * i as f64 / 48000.0).sin();
                r.process(x, x).0.powi(2)
            })
            .sum::<f64>()
    };
    let high = 10.0 * (energy(8000.0, 1.0) / energy(8000.0, 0.0)).log10();
    let low = 10.0 * (energy(500.0, 1.0) / energy(500.0, 0.0)).log10();
    println!("de-ess change: 8 kHz {high:.1} dB, 500 Hz {low:.1} dB");
    assert!(high < -4.0 && low.abs() < 0.5);
}

#[test]
fn density_changes_how_many_echoes_there_are() {
    // normalised echo density (Abel & Huang): near 0 = separate echoes, near 1 = smooth wash
    let echo_density = |density: f64| {
        let mut r = PlateReverb::new();
        r.set_params(&Params { mix: 1.0, density, predelay_ms: 0.0, ..Params::default() });
        r.prepare(48000.0);
        let h: Vec<f64> = (0..19200).map(|i| r.process(if i == 0 { 1.0 } else { 0.0 }, 0.0).0).collect();
        let h = &h[4800..];
        let sd = (h.iter().map(|v| v * v).sum::<f64>() / h.len() as f64).sqrt();
        h.iter().filter(|v| v.abs() > sd).count() as f64 / h.len() as f64 / 0.3173
    };
    let d: Vec<f64> = [0.0, 0.5, 1.0].map(echo_density).to_vec();
    println!("echo density at 0 / 50 / 100 %: {d:.2?}");
    assert!(d[0] < 0.3 && d[1] > d[0] + 0.15 && d[2] > d[1]);
}
