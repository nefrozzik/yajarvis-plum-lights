mod device;
mod effect;
mod palette;
mod soloist;
#[cfg(test)]
mod tests;
use effect::{Animation, Meter, Settings};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Read, Write},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

fn load(name: &str) -> Value {
    fs::read(name)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
fn save(name: &str, v: &Value) -> Result<(), String> {
    let next = format!("{name}.new");
    fs::write(&next, v.to_string())
        .and_then(|_| fs::rename(next, name))
        .map_err(|_| "Не удалось сохранить состояние в каталоге плагина".into())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Ring,
    Eq,
    Both,
}

fn voice_action(text: &str) -> Option<(Target, bool)> {
    let text = text.to_lowercase().replace('ё', "е");
    let words = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    let words = words.strip_suffix(&["пожалуйста"]).unwrap_or(&words);
    let (verb, object) = words.split_first()?;
    let on = match *verb {
        "включи" | "включить" => true,
        "выключи" | "выключить" | "отключи" | "отключить" => false,
        _ => return None,
    };
    let target = match object {
        ["кольцо"] => Target::Ring,
        ["эквалайзер"] => Target::Eq,
        ["светомузыку"] | ["все", "вместе"] => Target::Both,
        ["кольцо", "и", "эквалайзер", tail @ ..] | ["эквалайзер", "и", "кольцо", tail @ ..]
            if tail.is_empty() || tail == ["вместе"] =>
        {
            Target::Both
        }
        _ => return None,
    };
    Some((target, on))
}
#[derive(Clone)]
struct Control {
    hw: device::Hardware,
    cfg: Settings,
    ring: bool,
    eq: bool,
    until: Instant,
    stop: bool,
}
impl Control {
    fn new(params: &Value, old: Value) -> Self {
        Self {
            hw: device::Hardware {
                ring: true,
                clock: true,
            },
            cfg: palette::configured(params),
            ring: old["ring"].as_bool().unwrap_or(true),
            eq: old["eq"].as_bool().unwrap_or(true),
            until: Instant::now(),
            stop: false,
        }
    }
    fn switch(&mut self, target: Target, on: bool) -> Result<String, String> {
        let target = match target {
            Target::Both if !self.hw.clock => Target::Ring,
            Target::Both if !self.hw.ring => Target::Eq,
            Target::Eq if !self.hw.clock => return Err("Дисплей часов недоступен".into()),
            Target::Ring if !self.hw.ring => return Err("Кольцо недоступно".into()),
            t => t,
        };
        let r = if target == Target::Eq { self.ring } else { on };
        let e = if target == Target::Ring { self.eq } else { on };
        if r != self.ring || e != self.eq {
            save("power.json", &json!({"ring":r,"eq":e}))?;
        }
        self.ring = r;
        self.eq = e;
        Ok(match (target, on) {
            (Target::Both, true) if self.cfg.style == 11 => {
                "Кольцо включено. Для эквалайзера выберите рисунок вместо штатного экрана Алисы."
            }
            (Target::Both, true) => "Кольцо и эквалайзер включены",
            (Target::Both, false) => "Кольцо и эквалайзер выключены",
            (Target::Eq, true) if self.cfg.style == 11 => {
                "Выбран штатный экран Алисы. Для полос выберите рисунок в настройках."
            }
            (Target::Eq, true) => "Эквалайзер включён",
            (Target::Eq, false) => "Эквалайзер выключен",
            (Target::Ring, true) => "Кольцо включено",
            (Target::Ring, false) => "Кольцо выключено",
        }
        .into())
    }
    fn event(&mut self, name: &str) {
        let ms = match name {
            "dialog.listening" | "dialog.thinking" | "dialog.speaking_start" => 90_000,
            "dialog.ended" => 500,
            "dialog.speaking_end" => 12_000,
            _ => return,
        };
        self.until = Instant::now() + Duration::from_millis(ms);
    }
}
#[derive(Default)]
struct Report {
    light: Option<f32>,
    factor: f32,
    input: Option<usize>,
    ring: bool,
    eq: bool,
    blocked: bool,
    other: bool,
    frames: u64,
}
fn report_summary(c: &Control, r: &Report) -> String {
    let light = if !c.cfg.auto {
        "вручную".to_owned()
    } else if r.light.is_none() {
        "датчик недоступен, вручную".to_owned()
    } else {
        format!("{:.0}% от заданной", r.factor * 100.)
    };
    let ring = if !c.hw.ring {
        "недоступно"
    } else if !c.ring {
        "выключено"
    } else if r.blocked {
        "ожидает освобождения"
    } else if r.other {
        "занято системой"
    } else if r.ring {
        "работает"
    } else {
        "включено"
    };
    let eq = if !c.hw.clock {
        "нет дисплея"
    } else if !c.eq {
        "выключен"
    } else if c.cfg.style == 11 {
        "штатный режим"
    } else if r.eq {
        "работает"
    } else {
        "включён"
    };
    let signal = match r.input {
        Some(1) => "Есть сигнал с Loopback",
        Some(0) => "Есть сигнал с общего выхода",
        _ => "Ожидание музыки",
    };
    format!("{signal}. Кольцо — {ring}, экран — {eq}. Яркость — {light}.")
}
type Shared = Arc<Mutex<Control>>;
type Diagnostics = Arc<Mutex<Report>>;

#[derive(Default)]
struct Input {
    audio: device::Audio,
    meter: Meter,
    signal: Option<Instant>,
    sound: effect::Sound,
    changed: Option<Instant>,
}
impl Input {
    fn poll(&mut self, src: usize, now: Instant, dt: f32) {
        if self.audio.refresh(src) {
            self.changed = Some(now);
            self.sound = self.meter.sample(&self.audio.pcm, dt);
            if self.sound.loud > 0.005 {
                self.signal = Some(now);
            }
        } else if self
            .changed
            .is_some_and(|t| now.duration_since(t) > Duration::from_millis(155))
        {
            self.sound = effect::Sound::default();
        }
        if self
            .signal
            .is_some_and(|t| now.duration_since(t) >= Duration::from_millis(425))
        {
            self.signal = None;
            self.meter = Meter::default();
        }
    }
}
fn audio_source(mode: usize, inputs: &[Input; 2], now: Instant) -> Option<usize> {
    [1, 0].into_iter().find(|&i| {
        (mode == 2 || mode == i)
            && inputs[i]
                .signal
                .is_some_and(|t| now.duration_since(t) < Duration::from_millis(425))
    })
}
fn worker(control: Shared, report: Diagnostics, dry: bool) {
    let mut inputs = [Input::default(), Input::default()];
    let mut ring = device::Ring::default();
    let mut lease = soloist::Lease::default();
    let mut last_request = None;
    let mut clock = device::Clock::default();
    let mut anim = Animation::default();
    let start = Instant::now();
    let (mut last, mut sensor_at, mut guard_at, mut screen_at, mut grace) =
        (start, start, start, start, start);
    let mut ambient = None;
    let mut factor = 0f32;
    let mut blocked = false;
    let mut source = usize::MAX;
    let mut active = false;
    let mut frames = 0u64;
    loop {
        let now = Instant::now();
        let c = control.lock().unwrap().clone();
        if c.stop {
            break;
        }
        let s = &c.cfg;
        let dt = (now - last).as_secs_f32().clamp(0.005, 0.12);
        last = now;
        if now >= sensor_at {
            ambient = device::lux();
            sensor_at = now + Duration::from_millis(800);
        }
        let target = effect::ambient(ambient, s);
        if factor == 0. || !s.auto {
            factor = target;
        } else {
            factor += (target - factor) * (1. - (-dt / 1.65).exp());
        }
        if !dry && (now >= guard_at || last_request != Some(c.ring)) {
            if !c.ring {
                ring.release();
            }
            blocked = !lease.sync(c.ring);
            last_request = Some(c.ring);
            guard_at = now + Duration::from_millis(if blocked { 80 } else { 220 });
        }
        if device::ducking() {
            grace = now + Duration::from_millis(450);
        }
        let want_ring = c.ring && !blocked;
        let want_clock = c.eq && s.style != 11;
        let allow = (want_ring || want_clock) && now >= c.until && now >= grace;
        let mode = if allow { s.source } else { usize::MAX };
        if source != mode {
            source = mode;
            inputs = Default::default();
            anim = Animation::default();
        }
        if allow {
            for (i, input) in inputs.iter_mut().enumerate() {
                if mode == 2 || mode == i {
                    input.poll(i, now, dt);
                }
            }
        }
        let selected = audio_source(mode, &inputs, now);
        let playing = selected.is_some();
        let last_sound = selected.map(|i| inputs[i].sound).unwrap_or_default();
        let (mut ring_ok, mut eq_ok) = (false, false);
        if playing {
            if want_ring {
                let fb = anim.ring(s, last_sound, dt, factor);
                ring_ok = dry || ring.show(fb);
            } else {
                ring.release();
            }
            if want_clock {
                if now >= screen_at {
                    let frame = anim.screen(s, last_sound, dt, factor);
                    screen_at = now + Duration::from_millis(32);
                    eq_ok = dry || clock.show(frame);
                } else {
                    eq_ok = report.lock().unwrap().eq;
                }
            } else {
                clock.release();
            }
            frames += 1;
        } else if active {
            ring.release();
            clock.release();
            anim = Animation::default();
        }
        active = playing;
        *report.lock().unwrap() = Report {
            light: ambient,
            factor,
            input: selected,
            ring: ring_ok,
            eq: eq_ok,
            blocked,
            other: playing && want_ring && !ring_ok,
            frames,
        };
        let period = if playing { 33 } else { 115 };
        thread::sleep(Duration::from_millis(period).saturating_sub(now.elapsed()));
    }
    ring.release();
    clock.release();
    if !dry {
        lease.finish();
    }
}

fn handle(
    method: &str,
    p: &Value,
    control: &Shared,
    report: &Diagnostics,
) -> Result<Value, String> {
    match method {
        "configure" => {
            control.lock().unwrap().cfg = palette::configured(p);
            Ok(Value::Null)
        }
        "event" => {
            control
                .lock()
                .unwrap()
                .event(p["type"].as_str().unwrap_or(""));
            Ok(Value::Null)
        }
        "voice.command" => {
            let Some((target, on)) = p["text"].as_str().and_then(voice_action) else {
                return Ok(json!({"status":"declined"}));
            };
            Ok(match control.lock().unwrap().switch(target, on) {
                Ok(answer) => json!({"status":"handled","answer":answer}),
                Err(answer) => json!({"status":"failed","answer":answer}),
            })
        }
        "panel.action" => {
            let a = p["action"].as_str().unwrap_or("");
            if a == "colors" {
                return palette::choose(&mut control.lock().unwrap().cfg, p);
            }
            let message = match a {
                "eq-on" | "eq-off" | "ring-on" | "ring-off" => control.lock().unwrap().switch(
                    if a.starts_with("eq-") {
                        Target::Eq
                    } else {
                        Target::Ring
                    },
                    a.ends_with("-on"),
                )?,
                "status" => report_summary(&control.lock().unwrap(), &report.lock().unwrap()),
                _ => return Err("Действие недоступно".into()),
            };
            Ok(json!({"message":message}))
        }
        _ => Ok(Value::Null),
    }
}
// YaJarvis process API 1. u32 little-endian length and one JSON object per call.
fn read(r: &mut impl Read) -> io::Result<Value> {
    let mut len = [0; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if !(1..=4 << 20).contains(&len) {
        return Err(io::Error::other("invalid frame"));
    }
    let mut b = vec![0; len];
    r.read_exact(&mut b)?;
    serde_json::from_slice(&b).map_err(io::Error::other)
}
fn write(w: &mut impl Write, v: Value) -> io::Result<()> {
    let b = v.to_string();
    w.write_all(&(b.len() as u32).to_le_bytes())?;
    w.write_all(b.as_bytes())?;
    w.flush()
}
fn main() -> io::Result<()> {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let dry = mode == "--dry-run" || mode == "--check";
    let hw = device::Hardware::detect(std::path::Path::new("/"));
    if mode == "--check" {
        let mut extra = Input::default();
        let mut a = device::Audio::default();
        let mut meter = Meter::default();
        let mut changed = 0;
        let mut sound = 0;
        for _ in 0..15 {
            extra.poll(1, Instant::now(), 0.04);
            if a.refresh(0) {
                changed += 1;
                if meter.sample(&a.pcm, 0.04).loud > 0.005 {
                    sound += 1;
                }
            }
            thread::sleep(Duration::from_millis(40));
        }
        println!(
            "{}",
            json!({"supported":hw.ring||hw.clock,"ring":hw.ring,"clock":hw.clock,"sensor":device::lux(),"blocked":soloist::blocked(),
            "loopback_frames":extra.audio.pcm.len()/2,"loopback_signal":extra.signal.is_some(),"playback_frames":a.pcm.len()/2,"changed":changed,"signal":sound,"dialog":device::ducking()})
        );
        return Ok(());
    }
    let (mut r, mut w) = (io::stdin().lock(), io::stdout().lock());
    let first = read(&mut r)?;
    if first["method"] != "init" || first["params"]["api"] != 1 {
        return write(&mut w, json!({"error":"Нужен YaJarvis API 1"}));
    }
    if !dry && !hw.ring && !hw.clock {
        return write(
            &mut w,
            json!({"error":"На Лайт 2 не найдено совместимое кольцо или дисплей часов."}),
        );
    }
    let c = Arc::new(Mutex::new(Control::new(
        &first["params"]["settings"],
        load("power.json"),
    )));
    if !dry {
        let mut ctl = c.lock().unwrap();
        ctl.hw = hw;
        ctl.ring &= hw.ring;
        ctl.eq &= hw.clock;
    }
    let state = Arc::new(Mutex::new(Report::default()));
    let (a, b) = (c.clone(), state.clone());
    let render = thread::spawn(move || worker(a, b, dry));
    let result = (|| -> io::Result<()> {
        write(&mut w, json!({"result":{"api":1,"tools":[]}}))?;
        while let Ok(req) = read(&mut r) {
            let method = req["method"].as_str().unwrap_or("");
            if method == "shutdown" {
                break;
            }
            let reply = match handle(method, &req["params"], &c, &state) {
                Ok(result) => json!({"result":result}),
                Err(err) => json!({"error":err}),
            };
            write(&mut w, reply)?;
        }
        Ok(())
    })();
    c.lock().unwrap().stop = true;
    let _ = render.join();
    if dry {
        eprintln!("dry-run frames: {}", state.lock().unwrap().frames);
    }
    result
}
