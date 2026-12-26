//! Rust 타입과 함수에서 만든 스키마 단언.

use std::collections::BTreeMap;

use daun::{Context, Module, Schema, Value};
use serde::Deserialize;

#[derive(Deserialize, Schema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct Row {
    /// 자식 사이 간격 (px)
    #[serde(default)]
    gap: f32,
    align: Align,
    #[serde(rename = "use")]
    use_: Option<String>,
    size: [Size; 2],
    any: Value,
    children: Vec<Row>,
    slots: BTreeMap<String, Row>,
    #[serde(skip)]
    hidden: u8,
}

/// 정렬
#[derive(Deserialize, Schema)]
#[serde(rename_all = "kebab-case")]
enum Align {
    /// 앞에 붙인다
    Start,
    SpaceBetween,
}

/// 숫자(px)나 "fill"
#[derive(Schema)]
#[daun(schema = "int | float | \"fill\"")]
struct Size;

impl<'de> Deserialize<'de> for Size {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Size, D::Error> {
        Value::deserialize(d).map(|_| Size)
    }
}

/// 놓는 방법
#[derive(Deserialize, Schema)]
#[serde(rename_all = "lowercase")]
#[allow(dead_code)]
enum Layout {
    /// 한 줄로
    Row(Row),
    Grid {
        cells: (u16, u16),
    },
}

#[derive(Deserialize, Schema)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
#[allow(dead_code)]
enum Surface {
    Window { page_name: String },
    Hidden,
}

#[derive(Deserialize, Schema)]
#[serde(untagged)]
#[allow(dead_code)]
enum Region {
    Path(String),
    Rects(Vec<[f32; 4]>),
}

#[derive(Deserialize, Schema)]
#[allow(dead_code)]
struct Model {
    surface: Surface,
    region: Option<Region>,
    wrapped: Wrapper<bool>,
}
#[derive(Deserialize, Schema)]
struct Wrapper<T>(#[allow(dead_code)] T);

/// 더한다: (add a b)
#[daun::function]
fn add(a: i64, b: Option<i64>) -> i64 {
    a + b.unwrap_or(1)
}

mod inner {
    /// 나눈다
    #[daun::function]
    pub fn ratio(a: f64, by: f64) -> Result<Vec<f64>, String> {
        if by == 0.0 {
            return Err("0 으로 나눌 수 없습니다".into());
        }
        Ok(vec![a / by])
    }
}
use inner::ratio;

/// 원본 파일 머리 줄을 붙인다
fn src(s: &str) -> String {
    format!("#!DaUN {}\n{s}", daun::SPEC_VERSION)
}

fn module() -> Module {
    Module::new("app")
        .document::<Layout>("layout")
        .placeholder::<Model>("model")
        .functions(daun::functions![add, ratio])
}

#[test]
fn 타입과_함수를_단언으로_옮긴다() {
    let want = r#"#!DaUN s0.5.0
# Rust 코드에서 생성한 파일. 직접 고치지 않는다.
# 임포트: ...(import "@app" "$$이름")

$$let:
  Row:
    # 자식 사이 간격 (px)
    gap?: int | float
    # 정렬
    # - "start": 앞에 붙인다
    align: "start" | "space-between"
    use?: str?
    # 숫자(px)나 "fill"
    size: [int | float | "fill"]
    any: null | bool | int | float | str | list | map
    children: [Row]
    slots: map

$$functions:
  # 더한다: (add a b)
  add: fn(int; int) -> int
  # 나눈다
  ratio: fn(int | float, int | float) -> [int | float]

$$placeholders:
  $model: { surface: { kind: "window", pageName: str, ... } | { kind: "hidden", ... }, region?: str | [[int | float]] | null, wrapped: bool, ... }

# 놓는 방법
$$layout:
  # 한 줄로
  row: Row
  grid: { cells: [int], ... }
"#;
    assert_eq!(module().source(), want);
}

fn eval(src: &str) -> Result<Value, String> {
    let mut ctx = Context::new();
    ctx.add_module(&module());
    ctx.eval_one(&self::src(src)).map_err(|e| e.to_string())
}

#[test]
fn 등록한_모듈의_함수를_부르고_단언을_임포트한다() {
    let v = eval("a: (add 1)\nb: (add 1 2)\nc: (ratio 1 2)").unwrap();
    assert_eq!(v.get("a"), Some(&Value::Int(2)));
    assert_eq!(v.get("b"), Some(&Value::Int(3)));
    assert_eq!(v.pointer("c.0"), Some(&Value::Float(0.5)));
    let import =
        "$$: { ...(import \"@app\" \"$$functions\"), ...(import \"@app\" \"$$layout\") }\n";
    eval(&format!("{import}a: (add 1)\ngrid: {{ cells: [1, 2] }}")).unwrap();
    let e = eval(&format!("{import}a: (add \"1\")")).unwrap_err();
    assert!(e.contains("fn(int; int) -> int"), "{e}");
    // 자기 안에 다시 나오는 타입도 이름으로 검사한다
    let row = |align: &str| {
        format!("{{ align: {align:?}, size: [1, \"fill\"], any: 1, children: [], slots: {{}} }}")
    };
    let good = format!(
        "{import}row: {{ align: \"start\", size: [], any: 1, slots: {{}}, children: [{}] }}",
        row("start")
    );
    eval(&good).unwrap();
    let bad = good.replace("[{ align: \"start\"", "[{ align: \"left\"");
    let e = eval(&bad).unwrap_err();
    assert!(e.contains("row.children.0.align"), "{e}");
    let e = eval(&format!("{import}grid: {{ cells: 1 }}")).unwrap_err();
    assert!(e.contains("grid.cells") && e.contains("@app"), "{e}");
}

#[test]
fn 함수의_인자가_잘못되면_어느_인자인지_알린다() {
    let e = |s: &str| eval(s).unwrap_err();
    assert!(e("a: (add)").contains("사용법: (add a b?)"));
    assert!(e("a: (add 1 2 3)").contains("사용법: (add a b?)"));
    assert!(e("a: (add 1 \"x\")").contains("2번째 인자(b)"));
    assert!(e("a: (ratio 1 0)").contains("0 으로 나눌 수 없습니다"));
}

#[test]
fn 등록하지_않은_모듈은_오류다() {
    let e = eval("a: (import \"@none\")").unwrap_err();
    assert!(
        e.contains("@none") && e.contains("등록하지 않은 모듈"),
        "{e}"
    );
}

#[test]
fn 파일은_내용이_바뀔_때만_쓴다() {
    let dir = std::env::temp_dir().join(format!("daun-module-{}", std::process::id()));
    let path = module().write(&dir).unwrap();
    let time = |p: &std::path::Path| std::fs::metadata(p).unwrap().modified().unwrap();
    let first = time(&path);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), module().source());
    module().write(&dir).unwrap();
    assert_eq!(time(&path), first);
    std::fs::remove_dir_all(&dir).unwrap();
}
