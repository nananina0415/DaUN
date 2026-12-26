use daun::{eval, eval_one, Context, Value};

/// 원본 파일 머리 줄을 붙인다
fn src(s: &str) -> String {
    format!("#!DaUN {}\n{s}", daun::SPEC_VERSION)
}
/// 머리 줄을 빼고 센 오류 위치 (원문의 첫 줄이 1)
fn body(mut e: daun::Error) -> daun::Error {
    if e.line > 0 {
        e.line -= 1;
    }
    e
}

fn ok(text: &str) -> Value {
    let src = &src(text);
    eval_one(src).unwrap_or_else(|e| panic!("평가 실패:\n{e}\n--- 소스 ---\n{src}"))
}
fn at<'a>(v: &'a Value, path: &str) -> &'a Value {
    v.pointer(path)
        .unwrap_or_else(|| panic!("경로 없음: {path} in {v:?}"))
}
fn err(text: &str) -> daun::Error {
    let src = &src(text);
    match eval_one(src) {
        Ok(v) => panic!("오류여야 하는데 성공: {v:?}\n--- 소스 ---\n{src}"),
        Err(e) => body(e),
    }
}
fn int(i: i64) -> Value {
    Value::Int(i)
}
fn float(f: f64) -> Value {
    Value::Float(f)
}
fn s(x: &str) -> Value {
    Value::Str(x.into())
}

// ── 데이터 문법 ──────────────────────────────────────────────

#[test]
fn block_and_flow_data() {
    let v = ok(r#"
# 주석
name: "violet"   # 줄 끝 주석
n: 32
f: 0.5
e: 1e3
neg: -4
yes: true
nothing: null
inline: { a: 1, b: "x" }
nocomma: { a: 1 b: 2 }
arr: [1, 2, 3]
multi: [
  1
  2,
]
list:
  - 1
  - "two"
  - { three: 3 }
nested:
  deep:
    deeper: "ok"
compact:
  - k: 1
    j: 2
  - k: 3
    j: 4
"quoted-key": 1
text: """
첫 줄
둘째 줄"""
"#);
    assert_eq!(at(&v, "name"), &s("violet"));
    assert_eq!(at(&v, "n"), &int(32));
    assert_eq!(at(&v, "f"), &float(0.5));
    assert_eq!(at(&v, "e"), &float(1000.0));
    assert_eq!(at(&v, "neg"), &int(-4));
    assert_eq!(at(&v, "yes"), &Value::Bool(true));
    assert_eq!(at(&v, "nothing"), &Value::Null);
    assert_eq!(at(&v, "inline.b"), &s("x"));
    assert_eq!(at(&v, "nocomma.b"), &int(2));
    assert_eq!(at(&v, "arr.2"), &int(3));
    assert_eq!(at(&v, "multi"), &Value::List(vec![int(1), int(2)]));
    assert_eq!(at(&v, "list.1"), &s("two"));
    assert_eq!(at(&v, "list.2.three"), &int(3));
    assert_eq!(at(&v, "nested.deep.deeper"), &s("ok"));
    assert_eq!(at(&v, "compact.1.j"), &int(4));
    assert_eq!(v.get("quoted-key"), Some(&int(1)));
    assert_eq!(at(&v, "text"), &s("첫 줄\n둘째 줄"));
}

#[test]
fn key_order_is_kept() {
    let v = ok("b: 1\na: 2\nc: 3");
    let Value::Map(m) = v else { panic!() };
    let keys: Vec<_> = m.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["b", "a", "c"]);
}

#[test]
fn multiple_documents() {
    let docs = eval(&src("a: 1\n---\na: 2\n---\n")).unwrap();
    assert_eq!(docs.len(), 3);
    assert_eq!(docs[1].get("a"), Some(&int(2)));
    assert_eq!(docs[2], Value::Map(vec![]));
}

#[test]
fn string_escapes() {
    let v = ok(r#"a: "탭\t줄\n따옴표\" 역슬래시\\ \u{AC00}""#);
    assert_eq!(at(&v, "a"), &s("탭\t줄\n따옴표\" 역슬래시\\ 가"));
}

// ── 따옴표 없는 문자열 금지 (YAML 함정) ─────────────────────

#[test]
fn bare_words_are_never_strings() {
    let e = err("position: top");
    assert!(e.message.contains("'top'"), "{e}");
    assert!(e.message.contains("\"top\""), "{e}");
    assert_eq!((e.line, e.column), (1, 11));
    err("a: no");
    err("a: violet-night");
}

#[test]
fn yaml_pitfalls_are_errors_or_unambiguous() {
    err("a: #7C5CFF"); // 주석 뒤 값 없음
    err("a: 12:30");
    err("a: 0755x");
    assert_eq!(at(&ok("a: \"#7C5CFF\""), "a"), &s("#7C5CFF"));
    assert_eq!(at(&ok("a: 0755"), "a"), &int(755)); // 8진수 아님
}

#[test]
fn syntax_errors_have_positions() {
    let e = err("a:\nb: 1");
    assert!(e.message.contains("값이 없습니다"), "{e}");
    assert_eq!(e.line, 1);
    let e = err("a: 1\n  b: 2");
    assert!(e.message.contains("들여쓰기"), "{e}");
    assert_eq!(e.line, 2);
    let e = err("a: 1\na: 2");
    assert!(e.message.contains("두 번"), "{e}");
    let e = err("a:\n\t- 1");
    assert!(e.message.contains("탭"), "{e}");
    err("a: (10 20)");
    err("a: [1, 2");
    err("a: \"줄\n바꿈\"");
}

// ── 참조 ─────────────────────────────────────────────────────

#[test]
fn absolute_and_relative_refs() {
    let v = ok(r#"
q:
  a: { name: "A" }
  b: { name: "B" }
list: [10, 20, 30]
x:
  base: 5
  same: @.base
  inner:
    up: @..base
    upup: @...q.a.name
  third: @list.2
  abs: @q.b.name
"#);
    assert_eq!(at(&v, "x.same"), &int(5));
    assert_eq!(at(&v, "x.inner.up"), &int(5));
    assert_eq!(at(&v, "x.inner.upup"), &s("A"));
    assert_eq!(at(&v, "x.third"), &int(30));
    assert_eq!(at(&v, "x.abs"), &s("B"));
}

#[test]
fn refs_are_order_independent_and_lazy() {
    let v = ok("a: @b.c\nb: { c: @d }\nd: 7");
    assert_eq!(at(&v, "a"), &int(7));
}

#[test]
fn private_keys_hidden_but_referable() {
    let v = ok(r#"
_shared: 10
abc:
  _q: (if (calc 10 == 11) @q.a @q.b)
  name: @._q.name
q:
  a: { name: "A" }
  b: { name: "B" }
total: (calc @_shared * 2)
"#);
    assert_eq!(v.get("_shared"), None);
    assert_eq!(at(&v, "abc.name"), &s("B"));
    assert_eq!(at(&v, "abc").get("_q"), None);
    assert_eq!(at(&v, "total"), &float(20.0));
}

#[test]
fn cycle_is_detected_with_chain() {
    // 계산 순환
    let e = err("a: @b\nb: @a");
    assert!(e.message.contains("순환"), "{e}");
    assert_eq!(e.chain, ["a", "b", "a"]);
    let e = err("x: { y: { z: @x.y.z } }");
    assert_eq!(e.chain, ["x.y.z", "x.y.z"]);
    // 값이 자기 자신을 담는 구조
    let e = err("a: @b\nb: { c: @a }");
    assert!(e.message.contains("순환"), "{e}");
    assert_eq!(e.chain, ["a.c"]);
    err("a: @.a");
}

#[test]
fn ref_errors() {
    assert!(err("a: @nope").message.contains("'nope'"));
    assert!(err("a: [1]\nb: @a.3").message.contains("범위"));
    err("- @.x"); // 리스트 최상위에서 상대 참조
}

// ── 숫자 ─────────────────────────────────────────────────────

#[test]
fn arithmetic_is_float() {
    let v = ok(r#"
a: (calc 1 + 2)
b: (calc 3 / 2)
c: (+ 2 2)
lit: 32
d: (calc -3)
"#);
    assert_eq!(at(&v, "a"), &float(3.0));
    assert_eq!(at(&v, "b"), &float(1.5));
    assert_eq!(at(&v, "c"), &float(4.0));
    assert_eq!(at(&v, "lit"), &int(32));
    assert_eq!(at(&v, "d"), &float(-3.0));
}

#[test]
fn integer_conversions() {
    let v = ok(r#"
t: (int -1.7)
fl: (floor -1.5)
ce: (ceil 1.2)
ro: (round 2.5)
ron: (round -2.5)
d1: (div 7 2)
d2: (div -7 2)
d3: (div 7.5 2)
m1: (mod -7 2)
m2: (mod 7 -2)
m3: (mod 7.5 2)
typed: (int 10 * 0.8)
"#);
    assert_eq!(at(&v, "t"), &int(-1));
    assert_eq!(at(&v, "fl"), &int(-2));
    assert_eq!(at(&v, "ce"), &int(2));
    assert_eq!(at(&v, "ro"), &int(3));
    assert_eq!(at(&v, "ron"), &int(-3));
    assert_eq!(at(&v, "d1"), &int(3));
    assert_eq!(at(&v, "d2"), &int(-4));
    assert_eq!(at(&v, "d3"), &int(3));
    assert_eq!(at(&v, "m1"), &int(1));
    assert_eq!(at(&v, "m2"), &int(-1));
    assert_eq!(at(&v, "m3"), &float(1.5));
    assert_eq!(at(&v, "typed"), &int(8));
}

#[test]
fn numeric_errors() {
    assert!(err("a: (calc 1 / 0)").message.contains("0 으로"));
    assert!(err("a: (div 1 0)").message.contains("0 으로"));
    assert!(err("a: (int 1e300)").message.contains("범위"));
    assert!(err("a: (calc 1 + \"x\")").message.contains("숫자"));
}

#[test]
fn int_float_compare() {
    let v = ok("a: (calc 2 == 2.0)\nb: (bool 10 == 12)\nc: (calc \"a\" < \"b\")");
    assert_eq!(at(&v, "a"), &Value::Bool(true));
    assert_eq!(at(&v, "b"), &Value::Bool(false));
    assert_eq!(at(&v, "c"), &Value::Bool(true));
}

// ── 중위식 ───────────────────────────────────────────────────

#[test]
fn calc_spacing_is_irrelevant() {
    let src =
        "a: 1\nb: 2\nx1: (calc @a+@b)\nx2: (calc @a+ @b)\nx3: (calc @a + @b)\nx4: (calc @a +@b)";
    let v = ok(src);
    for k in ["x1", "x2", "x3", "x4"] {
        assert_eq!(at(&v, k), &float(3.0), "{k}");
    }
}

#[test]
fn calc_precedence_grouping_and_calls() {
    let v = ok(r#"
u: { hp: 30 }
p: (calc 1 + 2 * 3)
g: (calc (1 + 2) * 3)
call: (calc (get @u "hp") / 10)
nested: (calc (calc 1 + 1) * 4)
neg: (calc 10 -3)
logic: (bool 1 < 2 and not 3 < 2 or false)
fn_neg: (calc (abs -3) + 1)
"#);
    assert_eq!(at(&v, "p"), &float(7.0));
    assert_eq!(at(&v, "g"), &float(9.0));
    assert_eq!(at(&v, "call"), &float(3.0));
    assert_eq!(at(&v, "nested"), &float(8.0));
    assert_eq!(at(&v, "neg"), &float(7.0));
    assert_eq!(at(&v, "logic"), &Value::Bool(true));
    assert_eq!(at(&v, "fn_neg"), &float(4.0));
}

#[test]
fn calc_is_sugar_for_prefix() {
    let a = daun::parse(&src("x: (calc a + b * 2)")).unwrap();
    let b = daun::parse(&src("x: (+ a (* b 2))")).unwrap();
    // 위치(span)만 다르고 구조는 같다
    fn shape(n: &daun::ast::Node) -> String {
        use daun::ast::NodeKind::*;
        match &n.kind {
            Call { head, args } => format!(
                "({head} {})",
                args.iter().map(shape).collect::<Vec<_>>().join(" ")
            ),
            Var { name, .. } => name.clone(),
            Int(i) => i.to_string(),
            Map(e) => e
                .iter()
                .map(|e| match e {
                    daun::ast::Entry::Pair { value, .. } => shape(value),
                    _ => String::new(),
                })
                .collect(),
            other => format!("{other:?}"),
        }
    }
    assert_eq!(shape(&a[0].body), shape(&b[0].body));
}

#[test]
fn bool_requires_bool() {
    assert!(err("a: (bool 1 + 1)").message.contains("true/false"));
    assert!(err("a: (if 1 2 3)").message.contains("true/false"));
}

// ── 식 ───────────────────────────────────────────────────────

#[test]
fn let_if_for() {
    let v = ok(r#"
items: [{ name: "a", hp: 5 }, { name: "b", hp: 50 }, { name: "c", hp: 15 }]
l: (let [x 2  y (calc x * 3)] (calc x + y))
names: (for i in @items i.name)
strong: (for i in @items where (bool i.hp > 10) { name: i.name, double: (calc i.hp * 2) })
pick: (if (bool (len @items) == 3) "three" "other")
"#);
    assert_eq!(at(&v, "l"), &float(8.0));
    assert_eq!(at(&v, "names"), &Value::List(vec![s("a"), s("b"), s("c")]));
    assert_eq!(at(&v, "strong.1.name"), &s("c"));
    assert_eq!(at(&v, "strong.0.double"), &float(100.0));
    assert_eq!(at(&v, "pick"), &s("three"));
}

#[test]
fn when_none_spread() {
    let v = ok(r#"
flag: false
unit:
  name: "goblin"
  maybe: (when @flag 1)
  ...(when (bool not @..flag) { regen: 2, aura: "fire" })
list: [1, (when @flag 2), 3, ...[4, 5], ...(when @flag [6])]
"#);
    assert_eq!(at(&v, "unit").get("maybe"), None);
    assert_eq!(at(&v, "unit.regen"), &int(2));
    assert_eq!(
        at(&v, "list"),
        &Value::List(vec![int(1), int(3), int(4), int(5)])
    );
}

#[test]
fn literal_keys_win_over_spreads() {
    let v = ok(r#"
_base: { hp: 100, speed: 1.0 }
_fast: { speed: 2.0 }
orc:  { ...@_base, hp: 150 }
first: { hp: 1, ...@_base }
two:  { ...@_base, ...@_fast }
self_ref:
  a: 1
  ...(when (bool @.a > 0) { b: 2 })
"#);
    assert_eq!(at(&v, "orc.hp"), &int(150));
    assert_eq!(at(&v, "orc.speed"), &float(1.0));
    assert_eq!(at(&v, "first.hp"), &int(1));
    assert_eq!(at(&v, "two.speed"), &float(2.0));
    assert_eq!(at(&v, "self_ref.b"), &int(2));
}

#[test]
fn computed_keys_and_merge() {
    let v = ok(r#"
list: [{ id: "a", n: 1 }, { id: "b", n: 2 }]
by_id: (merge (for u in @list { (u.id): u.n }))
m: (merge { a: 1, b: 1 } { b: 2 } (when false { c: 3 }))
"#);
    assert_eq!(at(&v, "by_id.b"), &int(2));
    assert_eq!(
        at(&v, "m"),
        &Value::Map(vec![("a".into(), int(1)), ("b".into(), int(2))])
    );
}

#[test]
fn builtins() {
    let v = ok(r#"
m: { a: 1, _p: 2, b: 3 }
k: (keys @m)
lm: (len @m)
ls: (len "가나다")
r: (range 1 4)
c: (concat [1] [2, 3])
cs: (concat "ab" "cd")
f: (fmt "HP {}/{} {{x}}" 3 4.0)
st: (str 1.5)
mn: (min 3 1.5 2)
mx: (max 3 1 2)
ab: (abs -2)
g: (get @m "b")
"#);
    assert_eq!(at(&v, "k"), &Value::List(vec![s("a"), s("b")]));
    assert_eq!(at(&v, "lm"), &int(2));
    assert_eq!(at(&v, "ls"), &int(3));
    assert_eq!(at(&v, "r"), &Value::List(vec![int(1), int(2), int(3)]));
    assert_eq!(at(&v, "c"), &Value::List(vec![int(1), int(2), int(3)]));
    assert_eq!(at(&v, "cs"), &s("abcd"));
    assert_eq!(at(&v, "f"), &s("HP 3/4.0 {x}"));
    assert_eq!(at(&v, "st"), &s("1.5"));
    assert_eq!(at(&v, "mn"), &float(1.5));
    assert_eq!(at(&v, "mx"), &int(3));
    assert_eq!(at(&v, "ab"), &float(2.0));
    assert_eq!(at(&v, "g"), &int(3));
}

// ── 호스트 연동 ──────────────────────────────────────────────

#[test]
fn params_and_defaults() {
    let mut ctx = Context::new();
    ctx.set_param("difficulty", 2.0);
    let v = ctx
        .eval_one(&src("hp: (int 100 * $difficulty)\nhard: (default $hardcore false)\nd: (default $difficulty 9)"))
        .unwrap();
    assert_eq!(at(&v, "hp"), &int(200));
    assert_eq!(at(&v, "hard"), &Value::Bool(false));
    assert_eq!(at(&v, "d"), &float(2.0));
    let e = Context::new().eval_one(&src("a: $missing")).unwrap_err();
    assert!(e.message.contains("$missing"), "{e}");
}

#[test]
fn host_functions() {
    let mut ctx = Context::new();
    ctx.register("twice", |a| match a {
        [Value::Int(i)] => Ok(Value::Int(i * 2)),
        _ => Err("정수 하나".into()),
    });
    let v = ctx
        .eval_one(&src("a: (twice 21)\nb: { c: (twice @a) }"))
        .unwrap();
    assert_eq!(at(&v, "a"), &int(42));
    assert_eq!(at(&v, "b.c"), &int(84));
    let e = ctx.eval_one(&src("a: (twice 1.5)")).unwrap_err();
    assert!(e.message.contains("twice: 정수 하나"), "{e}");
    assert!(Context::new()
        .eval_one(&src("a: (nope 1)"))
        .unwrap_err()
        .message
        .contains("'nope'"));
}

#[test]
#[should_panic(expected = "내장 이름")]
fn host_cannot_shadow_builtin() {
    Context::new().register("len", |_| Ok(Value::Null));
}

#[test]
fn error_display() {
    let e = err("a: @b\nb: @a").with_file("x.daun");
    let shown = e.to_string();
    assert!(shown.starts_with("x.daun:"), "{shown}");
    assert!(shown.contains("참조 경로: a → b → a"), "{shown}");
}

// ── serde ────────────────────────────────────────────────────

#[test]
fn deserialize_struct() {
    #[derive(serde::Deserialize, Debug, PartialEq)]
    #[serde(rename_all = "lowercase")]
    enum Pos {
        Top,
        Bottom,
    }
    #[derive(serde::Deserialize, Debug)]
    struct Bar {
        height: u32,
        opacity: f32,
        position: Pos,
        right: Vec<String>,
        label: Option<String>,
    }
    let bar: Bar = daun::from_str(&src(r#"
_base: 0.5
height: 32
opacity: (calc @_base + 0.1)
position: "top"
right: ["tray", "clock"]
label: null
"#))
    .unwrap();
    assert_eq!(bar.height, 32);
    assert!((bar.opacity - 0.6).abs() < 1e-6);
    assert_eq!(bar.position, Pos::Top);
    assert_eq!(bar.right, ["tray", "clock"]);
    assert_eq!(bar.label, None);

    let e = daun::from_str::<Bar>(&src(
        "height: (calc 30 + 2)\nopacity: 1\nposition: \"top\"\nright: []\nlabel: null",
    ))
    .unwrap_err();
    assert!(
        e.message.contains("float"),
        "계산 결과(float)는 u32 필드에 안 들어간다: {e}"
    );
}

#[test]
fn deserialize_single_key_map_enum() {
    #[derive(serde::Deserialize, Debug, PartialEq)]
    #[serde(rename_all = "lowercase", deny_unknown_fields)]
    enum Layout {
        Grid { cells: [u16; 2] },
        Layer(Vec<String>),
        Pair(u8, u8),
        Empty,
    }
    #[derive(serde::Deserialize, Debug)]
    struct Doc {
        items: Vec<Layout>,
    }
    let d: Doc = daun::from_str(&src(r#"
items:
  - grid: { cells: [12, 4] }
  - layer: ["a", "b"]
  - pair: [1, 2]
  - "empty"
  - empty: null
"#))
    .unwrap();
    assert_eq!(
        d.items,
        [
            Layout::Grid { cells: [12, 4] },
            Layout::Layer(vec!["a".into(), "b".into()]),
            Layout::Pair(1, 2),
            Layout::Empty,
            Layout::Empty,
        ]
    );

    let e = daun::from_str::<Doc>(&src("items:\n  - grid: {}\n    layer: []")).unwrap_err();
    assert!(e.message.contains("키 하나짜리"), "{e}");
    let e = daun::from_str::<Doc>(&src("items:\n  - tile: {}")).unwrap_err();
    assert!(e.message.contains("tile"), "{e}");
}

#[test]
fn param_paths() {
    let mut ctx = Context::new();
    ctx.set_param(
        "theme",
        Value::Map(vec![
            (
                "color".into(),
                Value::Map(vec![("accent".into(), s("#336699"))]),
            ),
            ("space".into(), Value::List(vec![int(0), int(4), int(8)])),
        ]),
    );
    let v = ctx
        .eval_one(&src(
            "a: $theme.color.accent\nb: (calc $theme.space.2 * 2)\nc: (default $props.x 1)",
        ))
        .unwrap();
    assert_eq!(at(&v, "a"), &s("#336699"));
    assert_eq!(at(&v, "b"), &float(16.0));
    assert_eq!(at(&v, "c"), &int(1));
    let e = ctx.eval_one(&src("a: $theme.color.nope")).unwrap_err();
    assert!(e.message.contains("nope"), "{e}");
}

#[test]
fn value_is_deserializable() {
    #[derive(serde::Deserialize)]
    struct Holder {
        props: Value,
        args: Vec<Value>,
    }
    let h: Holder =
        daun::from_str(&src("props: { a: 1, b: [true, null] }\nargs: [\"x\", 2.5]")).unwrap();
    assert_eq!(
        h.props,
        Value::Map(vec![
            ("a".into(), int(1)),
            (
                "b".into(),
                Value::List(vec![Value::Bool(true), Value::Null])
            ),
        ])
    );
    assert_eq!(h.args, [s("x"), float(2.5)]);
}

// ── 문서 레이블 ──────────────────────────────────────────────

fn labeled(text: &str) -> Vec<(Option<String>, Value)> {
    Context::new()
        .eval_labeled(&self::src(text))
        .unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn 레이블을_붙인_문서를_다른_문서에서_참조한다() {
    let docs = labeled(
        r##"--- tokens
accent: "#336699"
space: [0, 4, 8]
---
plain: 1
--- style
bg: @@tokens.accent
gap: @@tokens.space.2
all: @@tokens
"##,
    );
    let labels: Vec<Option<&str>> = docs.iter().map(|(l, _)| l.as_deref()).collect();
    assert_eq!(labels, [Some("tokens"), None, Some("style")]);
    let style = &docs[2].1;
    assert_eq!(at(style, "bg"), &s("#336699"));
    assert_eq!(at(style, "gap"), &int(8));
    assert_eq!(at(style, "all.space.1"), &int(4));
    // 레이블 없는 문서는 지금처럼 쓴다
    assert_eq!(at(&docs[1].1, "plain"), &int(1));
}

#[test]
fn 밑줄_레이블_문서는_결과에서_빠지고_참조는_된다() {
    let v = eval(&src("--- _shared\nradius: 8\n---\nr: @@_shared.radius")).unwrap();
    assert_eq!(v.len(), 1);
    assert_eq!(at(&v[0], "r"), &int(8));
}

#[test]
fn 다른_문서의_비공개_키와_밑줄_별칭을_쓴다() {
    let docs = labeled(
        "--- tokens\n_hue: 250\ncolor: { bg: { surface: \"#111\", hover: \"#222\" } }\n--- style\n_bg: @@tokens.color.bg\nhue: @@tokens._hue\nhover: @_bg.hover",
    );
    let style = &docs[1].1;
    assert_eq!(at(style, "hue"), &int(250));
    assert_eq!(at(style, "hover"), &s("#222"));
    assert!(style.get("_bg").is_none(), "별칭은 결과에 나오지 않는다");
}

#[test]
fn 참조된_문서_안의_절대_참조는_그_문서를_기준으로_한다() {
    let docs = labeled("--- a\nbase: 10\ndouble: (calc @base * 2)\n--- b\nbase: 1\nx: @@a.double");
    assert_eq!(at(&docs[1].1, "x"), &float(20.0));
}

#[test]
fn 리스트_문서도_레이블로_참조한다() {
    let docs =
        labeled("--- items\n- \"a\"\n- \"b\"\n--- use\nsecond: @@items.1\ncount: (len @@items)");
    assert_eq!(at(&docs[1].1, "second"), &s("b"));
    assert_eq!(at(&docs[1].1, "count"), &int(2));
}

#[test]
fn 문서_사이_순환은_경로와_함께_오류다() {
    let e = eval(&src("--- a\nx: @@b.y\n--- b\ny: @@a.x")).unwrap_err();
    assert!(e.message.contains("순환"), "{e}");
    let chain = e.chain.join(" → ");
    assert!(chain.contains("a.x") && chain.contains("b.y"), "{chain}");
}

#[test]
fn 없는_레이블과_겹치는_레이블은_오류다() {
    let e = eval(&src("--- a\nx: 1\n---\ny: @@nope.x")).unwrap_err();
    assert!(
        e.message.contains("'nope'") && e.message.contains("a"),
        "{e}"
    );
    let e = eval(&src("--- a\nx: 1\n--- a\ny: 2")).unwrap_err();
    assert!(e.message.contains("이미 있습니다"), "{e}");
    // 머리 줄까지 센 줄
    assert_eq!(e.line, 4);
}

#[test]
fn 레이블_뒤에는_주석만_올_수_있다() {
    assert!(eval(&src("--- a # 토큰\nx: 1")).is_ok());
    assert!(eval(&src("--- a b\nx: 1")).is_err());
}
