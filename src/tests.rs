use super::*;
#[test]
fn card_ids() {
    let manifest: Value = serde_json::from_str(include_str!("../plugin.json")).unwrap();
    let ids = manifest["actions"].as_array().unwrap();
    assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(ids.len(), 6);
    let mut seen = std::collections::BTreeSet::new();
    for item in ids {
        let id = item["id"].as_str().unwrap();
        assert!(
            (2..=32).contains(&id.len())
                && id.as_bytes()[0].is_ascii_alphanumeric()
                && id
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        );
        assert!(seen.insert(id));
    }
    assert_eq!(
        seen,
        ["ring-on", "ring-off", "eq-on", "eq-off", "status", "colors"]
            .into_iter()
            .collect()
    );
}
use effect::Sound;
fn defaults() -> Settings {
    Settings::parse(&json!({}))
}
fn music() -> Sound {
    Sound {
        bands: [0.31, 0.12, 0.77, 0.42, 0.68, 0.21, 0.87, 0.56],
        bass: 0.38,
        kick: 0.42,
        loud: 0.47,
    }
}
#[test]
fn default_ranges() {
    let s = defaults();
    assert_eq!((s.smooth, s.esmooth, s.sense, s.esense), (0., 0., 1., 1.));
    assert_eq!((s.style, s.source, s.mode, s.palette), (7, 2, 4, 13));
    assert!(!s.auto);
    assert_eq!((s.bright, s.ebright, s.bass), (1., 1., 1.75));
    assert!((s.floor - 0.1).abs() < 0.001 && (s.speed - 0.23).abs() < 0.001);
    let limited =
        Settings::parse(&json!({"bass":999,"eq_brightness":-10,"speed":121,"color":"wrong"}));
    assert_eq!(
        (limited.bass, limited.ebright, limited.speed, limited.color),
        (3., 0.01, 1., 0x22C6A8)
    );
}
#[test]
fn sensor_curve() {
    let mut s = defaults();
    s.auto = true;
    let dim = effect::ambient(Some(0.), &s);
    let room = effect::ambient(Some(25.), &s);
    assert!(dim > 0. && dim < room && room < 1.);
    assert_eq!(effect::ambient(None, &s), 1.);
    assert_eq!(effect::ambient(Some(2500.), &s), 1.);
    s.auto = false;
    assert_eq!(effect::ambient(Some(0.), &s), 1.);
}
#[test]
fn unrelated_requests_do_not_switch_effects() {
    let m: Value = serde_json::from_str(include_str!("../plugin.json")).unwrap();
    assert_eq!(m["command_prefixes"].as_array().unwrap().len(), 24);
    assert_eq!(m["provides"], json!(["events"]));
    assert_eq!(m["permissions"], json!(["events", "storage"]));
    let state = Arc::new(Mutex::new(Control::new(
        &Value::Null,
        json!({"eq":false,"ring":true}),
    )));
    let report = Arc::new(Mutex::new(Report::default()));
    for (method, params) in [
        ("command", json!("выключи кольцо")),
        (
            "tool",
            json!({"name":"plum_display_equalizer","arguments":{"enabled":true}}),
        ),
        ("event", json!({"type":"dialog.listening"})),
        ("event", json!({"type":"dialog.ended"})),
    ] {
        assert!(handle(method, &params, &state, &report).unwrap().is_null());
        let c = state.lock().unwrap();
        assert!(c.ring && !c.eq);
    }
    let status = handle("panel.action", &json!({"action":"status"}), &state, &report).unwrap();
    assert!(
        status["message"]
            .as_str()
            .unwrap()
            .contains("экран — выключен")
    );
}
#[test]
fn real_bass_measurement() {
    let pcm = |hz: f32, volume: f32| {
        (0..7680)
            .flat_map(|i| {
                let v = (volume * (i as f32 * hz * std::f32::consts::TAU / 48000.).sin()) as i32;
                [v, -v]
            })
            .collect::<Vec<i32>>()
    };
    let mut m = Meter::default();
    let high = m.sample(&pcm(6000., 7000.), 0.04);
    let low = m.sample(&pcm(60., 11000.), 0.04);
    assert!(low.bass > high.bass + 0.35 && low.kick > 0.3);
    assert_eq!(m.sample(&vec![0; 15360], 0.04).loud, 0.);
}
#[test]
fn adjustable_contrast() {
    let mut s = defaults();
    let mut a = Animation::default();
    s.mode = 1;
    let mut strength = |boost: f32, hit: f32| {
        let mut m = music();
        m.kick = hit;
        s.bass = boost;
        a.ring(&s, m, 0.033, 1.)
            .into_iter()
            .map(u32::from)
            .sum::<u32>()
    };
    assert_eq!(strength(0., 0.), strength(0., 0.9));
    assert!(strength(3., 0.9) > strength(1., 0.2));
    assert!(strength(3., 0.) < strength(0., 0.));
}
#[test]
fn gradients_and_modes() {
    let mut s = defaults();
    s.mode = 3;
    s.bright = 1.;
    s.speed = 0.;
    let mut a = Animation::default();
    let mut unique = std::collections::HashSet::new();
    for p in 0..18 {
        s.palette = p;
        let f = a.ring(&s, music(), 0.05, 1.);
        unique.insert(f);
        assert_eq!(f, a.ring(&s, music(), 0.05, 1.));
    }
    assert_eq!(unique.len(), 18);
    s.speed = 1.;
    assert_ne!(a.ring(&s, music(), 0.1, 1.), a.ring(&s, music(), 0.1, 1.));
    let mut modes = std::collections::HashSet::new();
    for m in 0..6 {
        s.mode = m;
        modes.insert(Animation::default().ring(&s, music(), 0.033, 1.));
    }
    assert_eq!(modes.len(), 6);
}
#[test]
fn screen_styles() {
    let mut s = defaults();
    let mut frames = std::collections::HashSet::new();
    for style in 1..11 {
        s.style = style;
        let mut a = Animation::default();
        let mut trace = vec![];
        for t in 0..12 {
            let mut sig = music();
            if t > 5 {
                sig.bands = [0.1; 8];
            }
            let f = a.screen(&s, sig, 0.035, 0.8);
            assert!(f.iter().all(|v| *v <= 204));
            trace.push(f);
        }
        assert!(trace.iter().flatten().any(|v| *v > 0));
        assert!(
            frames.insert(trace),
            "style {style} duplicates another style"
        );
    }
}
#[test]
fn protocol_roundtrip() {
    let mut bytes = Vec::new();
    let command = json!({"method":"panel.action","params":{"action":"eq-on"}});
    write(&mut bytes, command.clone()).unwrap();
    assert_eq!(read(&mut bytes.as_slice()).unwrap(), command);
    assert!(read(&mut [0xffu8; 4].as_slice()).is_err());
}

#[test]
fn voice_commands() {
    let m: Value = serde_json::from_str(include_str!("../plugin.json")).unwrap();
    let phrases = m["command_prefixes"].as_array().unwrap();
    for phrase in phrases {
        let p = phrase.as_str().unwrap();
        let (target, on) = voice_action(p).unwrap();
        assert_eq!(on, p.starts_with("включ"));
        assert_eq!(
            target,
            if p.ends_with("кольцо") {
                Target::Ring
            } else if p.ends_with("эквалайзер") {
                Target::Eq
            } else {
                Target::Both
            }
        );
    }
    for p in [
        "Включи всё вместе!",
        "Включи кольцо и эквалайзер, пожалуйста",
        "включить эквалайзер и кольцо вместе",
    ] {
        assert_eq!(voice_action(p), Some((Target::Both, true)));
    }
    let control = Arc::new(Mutex::new(Control::new(&Value::Null, Value::Null)));
    let report = Arc::new(Mutex::new(Report::default()));
    for p in [
        "выключи всё",
        "включи свет",
        "не включай кольцо",
        "выключи кольцо через минуту",
        "включи эквалайзер и выключи кольцо",
        "отключи музыку",
        "",
    ] {
        assert_eq!(
            handle("voice.command", &json!({"text":p}), &control, &report).unwrap()["status"],
            "declined"
        );
    }
}

#[test]
fn choose_active_audio() {
    assert_eq!(defaults().source, 2);
    for (name, idx) in [
        ("Звук колонки", 0),
        ("Отдельный выход (Loopback)", 1),
        ("Только Soloist (Loopback)", 1),
    ] {
        assert_eq!(Settings::parse(&json!({"source":name})).source, idx);
    }
    let now = Instant::now();
    let mut inputs = [Input::default(), Input::default()];
    assert_eq!(audio_source(2, &inputs, now), None);
    inputs[0].signal = Some(now);
    assert_eq!(audio_source(2, &inputs, now), Some(0));
    assert_eq!(audio_source(1, &inputs, now), None);
    inputs[1].signal = Some(now);
    assert_eq!(audio_source(2, &inputs, now), Some(1));
    assert_eq!(audio_source(0, &inputs, now), Some(0));
    let later = now + Duration::from_millis(450);
    assert_eq!(audio_source(2, &inputs, later), None);
    inputs[0].signal = Some(later);
    assert_eq!(audio_source(2, &inputs, later), Some(0));
}

#[test]
fn commands_without_clock() {
    let mut c = Control::new(&Value::Null, Value::Null);
    c.hw.clock = false;
    c.eq = false;
    assert!(c.switch(Target::Eq, true).is_err());
    assert_eq!(c.switch(Target::Both, true).unwrap(), "Кольцо включено");
    assert!(c.ring && !c.eq);
    assert!(report_summary(&c, &Report::default()).contains("нет дисплея"));
}
