use serde_json::Value;

#[derive(Clone, Debug)]
pub struct Settings {
    pub source: usize,
    pub auto: bool,
    pub floor: f32,
    pub mode: usize,
    pub palette: usize,
    pub speed: f32,
    pub color: u32,
    pub end: u32,
    pub bass: f32,
    pub bright: f32,
    pub smooth: f32,
    pub sense: f32,
    pub style: usize,
    pub ebright: f32,
    pub esmooth: f32,
    pub esense: f32,
}
impl Settings {
    pub fn parse(input: &Value) -> Self {
        let doc: Value = serde_json::from_str(include_str!("../plugin.json")).unwrap();
        let field = |k: &str| {
            doc["settings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["key"] == k)
                .unwrap()
        };
        let val = |k: &str| {
            if input[k].is_null() {
                &field(k)["default"]
            } else {
                &input[k]
            }
        };
        let idx = |k: &str| {
            field(k)["options"]
                .as_array()
                .unwrap()
                .iter()
                .position(|v| v == val(k))
                .or_else(|| {
                    field(k)["options"]
                        .as_array()?
                        .iter()
                        .position(|v| v == &field(k)["default"])
                })
                .unwrap_or(0)
        };
        let pct = |k: &str| {
            let f = field(k);
            val(k)
                .as_f64()
                .unwrap_or_else(|| f["default"].as_f64().unwrap())
                .clamp(f["min"].as_f64().unwrap(), f["max"].as_f64().unwrap()) as f32
                * 0.01
        };
        Self {
            source: if val("source") == "Только Soloist (Loopback)" {
                1
            } else {
                idx("source")
            },
            auto: val("auto").as_bool().unwrap_or(false),
            floor: pct("floor"),
            mode: idx("mode"),
            palette: idx("palette"),
            speed: pct("speed"),
            color: crate::palette::DEFAULT_START,
            end: crate::palette::DEFAULT_END,
            bass: pct("bass"),
            bright: pct("brightness"),
            smooth: pct("smooth"),
            sense: pct("sensitivity"),
            style: idx("style") + 1,
            ebright: pct("eq_brightness"),
            esmooth: pct("eq_smooth"),
            esense: pct("eq_sensitivity"),
        }
    }
}

pub fn ambient(lux: Option<f32>, s: &Settings) -> f32 {
    match lux.filter(|x| x.is_finite() && *x >= 0.) {
        Some(x) if s.auto => s.floor + (1. - s.floor) * (x.ln_1p() / 201f32.ln()).min(1.),
        _ => 1.,
    }
}
fn unit(v: f32) -> f32 {
    v.clamp(0., 1.)
}
fn blend(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn follow(a: f32, b: f32, smooth: f32, dt: f32) -> f32 {
    if smooth <= 0. {
        return b;
    }
    let tau = if b >= a { 0.12 } else { 0.35 };
    blend(a, b, 1. - (-dt / (tau * smooth)).exp())
}
#[derive(Default)]
pub struct Meter {
    avg: [f32; 8],
    bass_env: f32,
    kick: f32,
    ready: bool,
}
#[derive(Default, Clone, Copy)]
pub struct Sound {
    pub bands: [f32; 8],
    pub bass: f32,
    pub kick: f32,
    pub loud: f32,
}
impl Meter {
    // Eight band energies from the stereo playback sum. Process channels
    // separately so opposite-phase stereo signals never disappear.
    pub fn sample(&mut self, pcm: &[i32], dt: f32) -> Sound {
        // Second-order low passes at 95, 175, 340, 660, 1300, 2650 and 5500 Hz.
        let alpha = [0.01236, 0.02265, 0.04353, 0.08275, 0.15649, 0.2931, 0.5132];
        let mut energy = [0f32; 8];
        for ch in 0..2 {
            let (mut a, mut b) = ([0f32; 7], [0f32; 7]);
            for (i, pair) in pcm.as_chunks::<2>().0.iter().enumerate() {
                let x = pair[ch].clamp(-65535, 65535) as f32;
                let mut last = 0.;
                for k in 0..7 {
                    a[k] += alpha[k] * (x - a[k]);
                    b[k] += alpha[k] * (a[k] - b[k]);
                    let v = b[k] - last;
                    last = b[k];
                    if i >= 96 {
                        energy[k] += v * v;
                    }
                }
                if i >= 96 {
                    energy[7] += (x - last) * (x - last);
                }
            }
        }
        let count = (pcm.len().saturating_sub(192)).max(1) as f32;
        let rms = energy.map(|v| (v / count).sqrt());
        let sum = rms.iter().sum::<f32>();
        if sum < 9. {
            self.bass_env *= 0.86;
            self.kick = 0.;
            return Sound::default();
        }
        let mut bands = [0.; 8];
        for k in 0..8 {
            let x = (rms[k] - 1.5).max(0.);
            let a = &mut self.avg[k];
            if !self.ready {
                *a = x;
            }
            *a = blend(*a, x, 1. - (-dt / 1.35).exp());
            // Relative level plus a quiet floor. Limit bleed from adjacent bands.
            bands[k] = unit(0.52 * x / (*a + 3.0)) * unit(16. * rms[k] / sum);
        }
        let low = rms[0] + 0.55 * rms[1];
        if !self.ready {
            self.bass_env = low;
            self.ready = true;
        }
        let hit = unit((low / (self.bass_env + 5.) - 1.10) * 0.85) * unit(4. * low / sum);
        self.kick = hit.max(self.kick * (-dt / 0.125).exp());
        self.bass_env = blend(self.bass_env, low, 1. - (-dt / 0.33).exp());
        let bass = (bands[0] * 0.75 + bands[1] * 0.25) * unit(4. * low / sum);
        Sound {
            bands,
            bass,
            kick: self.kick,
            loud: bands.iter().sum::<f32>() / 8.,
        }
    }
}
fn rgb(v: u32) -> [f32; 3] {
    [(v >> 16) as f32, ((v >> 8) & 255) as f32, (v & 255) as f32]
}
fn gradient(stops: &[u32], phase: f32) -> [f32; 3] {
    let x = phase.rem_euclid(1.) * stops.len() as f32;
    let i = x as usize % stops.len();
    let a = rgb(stops[i]);
    let b = rgb(stops[(i + 1) % stops.len()]);
    let t = x.fract();
    std::array::from_fn(|k| blend(a[k], b[k], t * t * (3. - 2. * t)))
}
fn color(s: &Settings, p: f32) -> [f32; 3] {
    let stops: &[u32] = match s.palette {
        1 => return rgb(0x1ed760),
        2 => return rgb(0xffdaae),
        3 => return rgb(0x12e0de),
        4 => return rgb(0xba72ff),
        5 => return rgb(0xff8524),
        6 => &[0xff004a, 0xff9200, 0x89ff00, 0x00ffca, 0x1771ff, 0xa600ff],
        7 => return rgb(s.color),
        8 => &[0xff7624, 0xff285e, 0x9624ef],
        9 => &[0xdaffff, 0x05bfff, 0x2040ff],
        10 => &[0xffcf38, 0xff4000, 0xb00023],
        11 => &[0xfd00be, 0x562bff, 0x03f1ff],
        12 => &[0x09ffd9, 0x0c85ff, 0x122591],
        13 => &[0xffe6d9, 0xff70ba, 0xb736eb],
        14 => &[0x08dda8, 0xa8ff22, 0xffbf00],
        15 => &[0x3620d4, 0x9835ff, 0xda1983],
        16 => &[0xffbb70, 0xff747f, 0xffead8],
        17 => return gradient(&[s.color, s.end], p),
        _ => &[0x22ed94, 0x16bffe, 0x955cff],
    };
    gradient(stops, p)
}
#[derive(Default)]
pub struct Animation {
    phase: f32,
    travel: f32,
    ring: [f32; 3],
    levels: [f32; 8],
    peak: [f32; 5],
    hold: [f32; 5],
    history: [f32; 5],
    step: f32,
}
pub type Screen = [u8; 31]; // A-G on four digits plus DH, DM and DL.
impl Animation {
    pub fn ring(&mut self, s: &Settings, sound: Sound, dt: f32, light: f32) -> [u8; 9] {
        self.phase = (self.phase + dt * s.speed * (0.43 + 0.38 * sound.kick)).fract();
        self.travel = (self.travel + dt * (0.19 + sound.kick * 1.35)).fract();
        let b = sound.bands;
        let zones = [
            sound.bass,
            (b[2] + b[3] + b[4]) / 3.,
            (b[5] + b[6] + b[7]) / 3.,
        ];
        let mut fb = [0; 9];
        for z in 0..3 {
            let p = z as f32 / 3.;
            let wave = 0.5 + 0.5 * ((self.travel - p) * std::f32::consts::TAU).cos();
            let main = match s.mode {
                1 => sound.bass,
                2 => sound.loud,
                4 => sound.bass * (0.12 + 0.88 * wave * wave),
                5 => sound.loud * (0.3 + 0.7 * wave),
                _ => zones[z],
            };
            let accent = unit(sound.kick * 0.85 + (sound.bass - 0.42).max(0.) * 0.62);
            // Accentuate the transient instead of raising the entire noise floor.
            let focus = if s.mode == 4 { wave } else { 1. };
            let v = if s.mode == 3 {
                1.
            } else {
                unit(s.sense * (main * (1. - s.bass * 0.14) + s.bass * accent * focus * 0.62))
            };
            self.ring[z] = follow(self.ring[z], v, s.smooth, dt);
            let c = color(s, self.phase + p);
            for k in 0..3 {
                fb[3 * z + 2 - k] = (c[k] * self.ring[z] * s.bright * light).round() as u8;
            }
        }
        fb
    }
    pub fn screen(&mut self, s: &Settings, sound: Sound, dt: f32, light: f32) -> Screen {
        for i in 0..8 {
            self.levels[i] = follow(
                self.levels[i],
                unit(sound.bands[i] * s.esense),
                s.esmooth,
                dt,
            );
        }
        let b = self.levels;
        let cols = [b[0].max(b[1]), b[2], b[3].max(b[4]), b[5], b[6].max(b[7])];
        let mut out = [0u8; 31];
        let pix = |v: f32| (unit(v) * s.ebright * light * 255.).round() as u8;
        for (i, &v) in cols.iter().enumerate() {
            if v >= self.peak[i] {
                self.peak[i] = v;
                self.hold[i] = 0.28;
            } else if self.hold[i] > 0. {
                self.hold[i] -= dt;
            } else {
                self.peak[i] = (self.peak[i] - dt * 0.95).max(v);
            }
        }
        self.step += dt;
        if self.step >= 0.105 {
            self.step %= 0.105;
            self.history.rotate_right(1);
            self.history[0] = unit(sound.loud * s.esense + 0.40 * sound.kick);
        }
        // Horizontal segments plus three centre dots form a 5 by 3 matrix.
        if matches!(s.style, 5 | 6 | 8 | 10) {
            for c in 0..5 {
                let ids = if c == 2 {
                    [30, 29, 28]
                } else {
                    let base = 7 * if c > 2 { c - 1 } else { c };
                    [base + 3, base + 6, base]
                };
                let h = match s.style {
                    8 => self.history[c],
                    _ => cols[c],
                };
                for (y, &id) in ids.iter().enumerate() {
                    let level = h * 3. - y as f32;
                    let peak = if self.peak[c] > 0.05 && y == (self.peak[c] * 2.98) as usize {
                        0.37
                    } else {
                        0.
                    };
                    out[id] = pix(match s.style {
                        5 => {
                            if y == 1 {
                                h.sqrt()
                            } else {
                                unit((h - 0.43) * 1.8)
                            }
                        }
                        6 => unit(1. - (2. * h - y as f32).abs()) * unit(h * 6.),
                        10 => unit(level).max(peak * 1.8),
                        _ => unit(level),
                    });
                }
            }
        } else {
            for d in 0..4 {
                let h = b[2 * d].max(b[2 * d + 1]);
                let rows = [4., 3., 1., 0., 1., 3., 2.];
                for (j, &y) in rows.iter().enumerate() {
                    let v = match s.style {
                        2 => unit(1. - (4. * h - y).abs()) * unit(6. * h),
                        3 => 3. * h - (y - 2f32).abs(),
                        4 => match j {
                            1 => 2. * b[2 * d + 1] - 1.,
                            2 => 2. * b[2 * d + 1],
                            4 => 2. * b[2 * d],
                            5 => 2. * b[2 * d] - 1.,
                            _ => 0.,
                        },
                        7 => {
                            let m = if d == 1 || d == 2 {
                                unit((sound.bass + sound.kick * 0.55) * s.esense)
                            } else {
                                (b[5] + b[6] + b[7]) / 3.
                            };
                            5. * m - y
                        }
                        9 => {
                            if j == 6 {
                                0.
                            } else {
                                h * 6. - [3., 2., 1., 0., 5., 4., 0.][j]
                            }
                        }
                        _ => h * 5. - y,
                    };
                    out[d * 7 + j] = pix(v);
                }
            }
        }
        out
    }
}
