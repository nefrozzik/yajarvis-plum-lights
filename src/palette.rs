//! Stock YaJarvis card prompts. Draft gradient endpoints travel in the
//! validated step id so cancelling or opening a second tab cannot commit half a pair.
use crate::effect::Settings;
use serde_json::{Value, json};

pub const DEFAULT_START: u32 = 0x22C6A8;
pub const DEFAULT_END: u32 = 0x9E5BFF;
const CUSTOM: usize = 7;
const GRADIENT: usize = 17;
const FILE: &str = "colors.json";
const CHIPS: &[(&str, u32)] = &[
    ("🔴 Алый", 0xff2037),
    ("🔴 Клубника", 0xff415d),
    ("🟥 Коралловый", 0xff6951),
    ("🟠 Мандарин", 0xff8024),
    ("🟠 Персиковый", 0xffb98a),
    ("🟧 Янтарный", 0xffab10),
    ("🟡 Золотой", 0xffd21a),
    ("🟡 Лимонный", 0xfff438),
    ("🟨 Ванильный", 0xffedac),
    ("🟢 Лайм", 0xbaff26),
    ("🟢 Травяной", 0x47d631),
    ("🟩 Изумрудный", 0x0dc579),
    ("🟢 Мятный", 0x69ffbd),
    ("🟢 Морская волна", 0x22c6a8),
    ("🩵 Бирюзовый", 0x17e3db),
    ("🩵 Голубой лёд", 0xb4ffff),
    ("🩵 Небесный", 0x52c9ff),
    ("🔵 Лазурный", 0x008aff),
    ("🔵 Синий", 0x2545ff),
    ("🟦 Индиго", 0x492bdf),
    ("🟣 Фиалковый", 0x822afa),
    ("🟣 Лаванда", 0x9e5bff),
    ("🟪 Сиреневый", 0xd295ff),
    ("🟣 Орхидея", 0xde4cff),
    ("🩷 Фуксия", 0xff1aab),
    ("🩷 Розовый", 0xff70ba),
    ("🌸 Сакура", 0xffbad7),
    ("🟠 Тёплый белый", 0xffd7a8),
    ("⚪ Белый", 0xffffff),
    ("⚪ Холодный белый", 0xdbedff),
];
fn hex(s: &str) -> Option<u32> {
    let s = s.trim().strip_prefix('#').unwrap_or(s.trim());
    if s.len() != 6 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(s, 16).ok()
}
pub fn configured(params: &Value) -> Settings {
    let mut s = Settings::parse(params);
    let saved = crate::load(FILE);
    for (name, target) in [("color", &mut s.color), ("end", &mut s.end)] {
        if let Some(v) = saved[name]
            .as_str()
            .or_else(|| params[name].as_str())
            .and_then(hex)
        {
            *target = v;
        }
    }
    s
}
fn choices(step: &str, label: &str, current: u32, message: String) -> Value {
    let mut options = vec![
        json!({"value":format!("{current:06x}"),"label":format!("Оставить #{current:06X}")}),
        json!({"value":"custom","label":if step=="first"{"Вставить свой цвет или пару из цветового круга"}else{"Вставить цвет из цветового круга"}}),
    ];
    for &(name, v) in CHIPS {
        if v != current {
            options.push(json!({"label":name,"value":format!("{v:06x}")}));
        }
    }
    json!({"message":message,"prompt":{"step":step,"label":label,"type":"select","options":options}})
}
fn input(step: &str) -> Value {
    let label = if step == "first" {
        "Один цвет или два через пробел, например #22C6A8 #9E5BFF"
    } else {
        "Код цвета, например #22C6A8"
    };
    json!({"prompt":{"step":format!("hex-{step}"),"type":"text","label":label}})
}
fn selection(s: &Settings, step: &str, value: &str) -> Result<[u32; 2], Value> {
    if !matches!(s.palette, CUSTOM | GRADIENT) {
        return Err(
            json!({"message":"В разделе «Кольцо» выберите «Свой цвет» или «Свой градиент», сохраните настройки и снова нажмите «Выбрать цвет»."}),
        );
    }
    let solid = s.palette == CUSTOM;
    let start = if solid { "single" } else { "first" };
    if step.is_empty() {
        let label = if solid {
            "Цвет кольца"
        } else {
            "Первый цвет градиента"
        };
        let msg = if solid {
            format!("Сейчас #{:06X}", s.color)
        } else {
            format!("Сейчас #{:06X} → #{:06X}", s.color, s.end)
        };
        return Err(choices(start, label, s.color, msg));
    }
    let field = step.strip_prefix("hex-").unwrap_or(step);
    let prior = field.strip_prefix("to-").and_then(hex);
    if field != start && (solid || prior.is_none()) {
        return Err(json!({"message":"Палитра изменилась. Откройте выбор цвета заново."}));
    }
    if value == "custom" {
        return Err(input(field));
    }
    let mut parts = value.split_whitespace();
    let a = parts.next().and_then(hex);
    let b = parts.next();
    let fail = || {
        let mut p = input(field);
        p["message"] = json!("Проверьте код. Нужны шесть цифр HEX на каждый цвет.");
        p
    };
    let v = a.ok_or_else(fail)?;
    if let Some(raw) = b {
        if field != "first" || parts.next().is_some() {
            return Err(fail());
        }
        return Ok([v, hex(raw).ok_or_else(fail)?]);
    }
    if solid {
        return Ok([v, s.end]);
    }
    if let Some(from) = prior {
        return Ok([from, v]);
    }
    Err(choices(
        &format!("to-{v:06x}"),
        "Второй цвет градиента",
        s.end,
        format!("Первый цвет #{v:06X}"),
    ))
}
pub fn choose(s: &mut Settings, p: &Value) -> Result<Value, String> {
    match selection(
        s,
        p["step"].as_str().unwrap_or(""),
        p["value"].as_str().unwrap_or(""),
    ) {
        Err(reply) => Ok(reply),
        Ok([a, b]) => {
            crate::save(
                FILE,
                &json!({"color":format!("#{a:06X}"),"end":format!("#{b:06X}")}),
            )?;
            s.color = a;
            s.end = b;
            let msg = if s.palette == CUSTOM {
                format!("Цвет кольца #{a:06X} сохранён")
            } else {
                format!("Градиент #{a:06X} → #{b:06X} сохранён")
            };
            Ok(json!({"message":msg}))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn conditional_prompts() {
        let mut s = Settings::parse(&Value::Null);
        for i in 0..18 {
            s.palette = i;
            let r = selection(&s, "", "").unwrap_err();
            assert_eq!(r["prompt"].is_object(), matches!(i, CUSTOM | GRADIENT));
            if let Some(opts) = r["prompt"]["options"].as_array() {
                assert!(opts.len() <= 100);
                let mut seen = std::collections::BTreeSet::new();
                for opt in opts {
                    assert!(seen.insert(opt["value"].as_str().unwrap()));
                }
            }
        }
        s.palette = CUSTOM;
        assert_eq!(
            selection(&s, "single", "ff1234"),
            Ok([0xff1234, DEFAULT_END])
        );
        assert!(selection(&s, "single", "bad").is_err());
        assert_eq!(
            selection(&s, "single", "custom").unwrap_err()["prompt"]["type"],
            "text"
        );
        assert!(selection(&s, "to-112233", "00ff00").is_err());
    }
    #[test]
    fn gradient_is_atomic() {
        let mut s = Settings::parse(&Value::Null);
        s.palette = GRADIENT;
        let draft = selection(&s, "first", "6688ff").unwrap_err();
        assert_eq!(draft["prompt"]["step"], "to-6688ff");
        assert_eq!(
            selection(&s, "to-6688ff", "#04BBD8"),
            Ok([0x6688ff, 0x04bbd8])
        );
        assert_eq!(
            selection(&s, "hex-first", "#123456 #0033ff"),
            Ok([0x123456, 0x0033ff])
        );
        assert!(selection(&s, "hex-first", "#112233 #bad").is_err());
        assert!(selection(&s, "hex-first", "#112233 #332211 #445566").is_err());
    }
}
