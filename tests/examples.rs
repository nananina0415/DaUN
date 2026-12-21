//! examples/*.syml 이 실제로 평가되는지 확인한다.

use syml::{Context, Value};

fn path(name: &str) -> String {
    format!("{}/examples/{name}", env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn units_example() {
    let mut ctx = Context::new();
    ctx.set_param("difficulty", 1.5).set_param("hardcore", true);
    let docs = ctx
        .eval_file(path("units.syml"))
        .unwrap_or_else(|e| panic!("{e}"));
    let v = &docs[0];
    assert_eq!(v.get("_mult"), None);
    assert_eq!(v.pointer("units.goblin.hp"), Some(&Value::Int(120)));
    assert_eq!(v.pointer("units.goblin.speed"), Some(&Value::Float(1.2)));
    assert_eq!(v.pointer("units.goblin.armor"), Some(&Value::Int(0)));
    assert_eq!(v.pointer("units.orc.hp"), Some(&Value::Int(225)));
    assert_eq!(v.pointer("units.orc.regen"), Some(&Value::Int(2)));
    assert_eq!(
        v.pointer("units.boss.title"),
        Some(&Value::Str("Boss (late)".into()))
    );
    assert_eq!(v.pointer("loot.2.gold"), Some(&Value::Int(180)));

    // 플레이스홀더 없이: 기본값 사용, hardcore 키 없음
    let v = &Context::new().eval_file(path("units.syml")).unwrap()[0];
    assert_eq!(v.pointer("units.goblin.hp"), Some(&Value::Int(80)));
    assert_eq!(v.pointer("units.orc.regen"), None);
}

#[test]
fn theme_example() {
    // 애플리케이션이 등록할 색 함수의 흉내: 색을 "oklch(l c h)" 문자열로 다룬다.
    let mut ctx = Context::new();
    ctx.register("oklch", |a| {
        let n: Vec<f64> = a
            .iter()
            .map(|x| x.as_f64().ok_or("숫자 3개"))
            .collect::<Result<_, _>>()?;
        Ok(Value::Str(format!("oklch({} {} {})", n[0], n[1], n[2])))
    })
    .register("tone", |a| match a {
        [Value::Str(c), Value::Int(step), Value::Str(mode)] => {
            Ok(Value::Str(format!("{c}@{step}/{mode}")))
        }
        _ => Err("(tone 색 단계 모드)".into()),
    })
    .register("mix", |a| match a {
        [Value::Str(x), Value::Str(y), amount] => Ok(Value::Str(format!(
            "mix({x},{y},{})",
            amount.as_f64().ok_or("비율은 숫자")?
        ))),
        _ => Err("(mix 색 색 비율)".into()),
    });
    let docs = ctx
        .eval_file(path("theme.syml"))
        .unwrap_or_else(|e| panic!("{e}"));
    let v = &docs[0];
    let primary = v.pointer("palette.primary").unwrap();
    assert!(matches!(primary, Value::List(l) if l.len() == 12));
    assert_eq!(
        v.pointer("color.accent"),
        Some(&Value::Str("oklch(0.62 0.19 285)@9/dark".into()))
    );
    let active = v
        .pointer("taskbar.tab.bg.active.opacity")
        .and_then(Value::as_f64)
        .unwrap();
    assert!((active - 0.18).abs() < 1e-9);
    assert_eq!(v.pointer("taskbar.tab.text_color"), v.pointer("color.text"));
}

#[test]
fn readme_example() {
    let readme =
        std::fs::read_to_string(format!("{}/README.md", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let start = readme.find("```syml\n").unwrap() + "```syml\n".len();
    let src = &readme[start..start + readme[start..].find("```").unwrap()];
    let mut ctx = Context::new();
    ctx.set_param("difficulty", 1.5)
        .set_param("hardcore", false);
    let v = ctx.eval_one(src).unwrap_or_else(|e| panic!("{e}"));
    let expected = Value::Map(vec![
        (
            "units".into(),
            Value::Map(vec![
                (
                    "goblin".into(),
                    Value::Map(vec![
                        ("hp".into(), Value::Int(120)),
                        ("speed".into(), Value::Float(1.0)),
                    ]),
                ),
                (
                    "orc".into(),
                    Value::Map(vec![
                        ("hp".into(), Value::Int(150)),
                        ("speed".into(), Value::Float(1.0)),
                    ]),
                ),
            ]),
        ),
        (
            "loot".into(),
            Value::List(vec![
                Value::Map(vec![
                    ("unit".into(), Value::Str("goblin".into())),
                    ("gold".into(), Value::Int(12)),
                ]),
                Value::Map(vec![
                    ("unit".into(), Value::Str("orc".into())),
                    ("gold".into(), Value::Int(15)),
                ]),
            ]),
        ),
    ]);
    assert_eq!(v, expected);
}
