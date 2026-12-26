//! 함수, 임포트, 패치

use std::collections::HashMap;

use daun::{eval_one, Context, Value};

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
fn err(text: &str) -> daun::Error {
    let src = &src(text);
    match eval_one(src) {
        Ok(v) => panic!("오류여야 하는데 성공: {v:?}\n--- 소스 ---\n{src}"),
        Err(e) => body(e),
    }
}
fn at<'a>(v: &'a Value, path: &str) -> &'a Value {
    v.pointer(path)
        .unwrap_or_else(|| panic!("경로 없음: {path} in {v:?}"))
}
fn int(i: i64) -> Value {
    Value::Int(i)
}
fn s(x: &str) -> Value {
    Value::Str(x.into())
}

/// 메모리 안의 파일들로 임포트하는 환경
fn files(list: &[(&str, &str)]) -> Context {
    let map: HashMap<String, String> = list.iter().map(|(k, v)| (k.to_string(), src(v))).collect();
    let mut ctx = Context::new();
    ctx.set_loader(move |p| map.get(p).cloned().ok_or_else(|| "없는 파일".to_string()));
    ctx
}

/// 패치 파일 머리 줄을 붙인다
fn patch_src(s: &str) -> String {
    format!("#!DaUN {} patch\n{s}", daun::SPEC_VERSION)
}

fn one(r: Result<Vec<(Option<String>, Value)>, daun::Error>) -> Value {
    let mut docs = r.unwrap_or_else(|e| panic!("평가 실패:\n{e}"));
    assert_eq!(docs.len(), 1, "{docs:?}");
    docs.pop().unwrap().1
}

fn patched(base: &str, patches: &[&str]) -> Value {
    let named: Vec<(String, String)> = patches
        .iter()
        .enumerate()
        .map(|(i, p)| (format!("p{i}.daun"), patch_src(p)))
        .collect();
    let refs: Vec<(&str, &str)> = named
        .iter()
        .map(|(n, p)| (n.as_str(), p.as_str()))
        .collect();
    one(Context::new().eval_patched(("base.daun", &src(base)), &refs))
}

fn patch_err(base: &str, patch: &str) -> daun::Error {
    let (base, patch) = (src(base), patch_src(patch));
    match Context::new().eval_patched(("base.daun", &base), &[("p.daun", &patch)]) {
        Ok(v) => panic!("오류여야 하는데 성공: {v:?}"),
        Err(e) => body(e),
    }
}

// ── 함수 ────────────────────────────────────────────────────

#[test]
fn 함수를_정의하고_호출한다() {
    let v = ok(r#"
_shade: (fn [c amount] (fmt "{}/{}" c amount))
_double: (fn [x] (* x 2))
a: (@_shade "blue" 3)
b: (calc (@_double 4) + 1)
c: (let [f (fn [x] (+ x 1))] (f 10))
"#);
    assert_eq!(at(&v, "a"), &s("blue/3"));
    assert_eq!(at(&v, "b"), &Value::Float(9.0));
    assert_eq!(at(&v, "c"), &Value::Float(11.0));
}

#[test]
fn 함수는_정의한_자리의_맵과_문서를_본다() {
    let v = ok(r#"
_base: 10
theme:
  _step: 2
  _scale: (fn [n] (calc @_base + n * @._step))
  sizes: [(@._scale 1), (@._scale 2)]
"#);
    assert_eq!(at(&v, "theme.sizes.0"), &Value::Float(12.0));
    assert_eq!(at(&v, "theme.sizes.1"), &Value::Float(14.0));
}

#[test]
fn 함수는_다른_함수를_받고_돌려준다() {
    let v = ok(r#"
_twice: (fn [f x] (f (f x)))
_adder: (fn [n] (fn [x] (+ x n)))
a: (@_twice (@_adder 3) 1)
b: (for x in [1, 2] (@_twice (fn [y] (* y 10)) x))
"#);
    assert_eq!(at(&v, "a"), &Value::Float(7.0));
    assert_eq!(at(&v, "b.1"), &Value::Float(200.0));
}

#[test]
fn 묶음과_호출을_구분한다() {
    let v = ok(r#"
_f: (fn [x] (+ x 1))
n: 2
a: (calc (@n + 1) * 2)
b: (calc (@_f 1) * 2)
c: (@_f -1)
"#);
    assert_eq!(at(&v, "a"), &Value::Float(6.0));
    assert_eq!(at(&v, "b"), &Value::Float(4.0));
    assert_eq!(at(&v, "c"), &Value::Float(0.0));
}

#[test]
fn 재귀_호출은_오류다() {
    let e = err("_f: (fn [n] (@_f n))\na: (@_f 1)");
    assert!(e.message.contains("재귀"), "{e}");
    assert_eq!(e.chain, vec!["_f", "_f"]);

    // 서로 부르는 함수
    let e = err("_f: (fn [n] (@_g n))\n_g: (fn [n] (@_f n))\na: (@_f 1)");
    assert!(e.message.contains("재귀"), "{e}");
    assert_eq!(e.chain, vec!["_f", "_g", "_f"]);

    // 지연 맵을 거쳐도 같은 호출로 본다
    let e = err("_f: (fn [n] { x: (@_f n) })\na: (@_f 1)");
    assert!(e.message.contains("재귀"), "{e}");

    // 자기 자신을 받아 부르기
    let e = err("_w: (fn [g] (g g))\na: (@_w @_w)");
    assert!(e.message.contains("재귀"), "{e}");
}

#[test]
fn 같은_함수를_나란히_부르는_것은_재귀가_아니다() {
    let v = ok("_f: (fn [n] (+ n 1))\na: (@_f (@_f 1))");
    assert_eq!(at(&v, "a"), &Value::Float(3.0));
}

#[test]
fn 함수_오류() {
    let e = err("_f: (fn [a b] a)\nx: (@_f 1)");
    assert!(e.message.contains("인자 2개"), "{e}");
    assert_eq!((e.line, e.column), (2, 4));

    let e = err("f: (fn [x] x)");
    assert!(e.message.contains("결과 값으로 쓸 수 없습니다"), "{e}");
    assert_eq!((e.line, e.column), (1, 4));

    let e = err("_n: 3\nx: (@_n 1)");
    assert!(e.message.contains("함수가 아닌 값"), "{e}");

    let e = err("x: (fn [a a] a)");
    assert!(e.message.contains("겹칩니다"), "{e}");

    let e = err("x: (fn [1] 1)");
    assert!(e.message.contains("이름"), "{e}");

    let e = err("_f: (fn [x] x)\nx: (== @_f @_f)");
    assert!(e.message.contains("비교"), "{e}");
}

#[test]
fn 함수와_import_는_호스트_함수_이름으로_쓸_수_없다() {
    for name in ["fn", "import"] {
        let r = std::panic::catch_unwind(|| {
            Context::new().register(name, |_| Ok(Value::Null));
        });
        assert!(r.is_err(), "{name}");
    }
}

// ── 임포트 ──────────────────────────────────────────────────

#[test]
fn 파일을_임포트한다() {
    let ctx = files(&[
        (
            "ui/theme.daun",
            "_hue: 220\naccent: (fmt \"hsl({})\" @_hue)\n_shade: (fn [x] (* x 2))",
        ),
        (
            "ui/parts/btn.daun",
            "_t: (import \"../theme.daun\")\ncolor: @_t.accent",
        ),
    ]);
    let v = one(ctx.eval_named(
        "ui/main.daun",
        &src(r#"
_t: (import "theme.daun")
hue: @_t._hue
accent: @_t.accent
big: (@_t._shade 4)
btn: (import "parts/btn.daun")
"#),
    ));
    assert_eq!(at(&v, "hue"), &int(220));
    assert_eq!(at(&v, "accent"), &s("hsl(220)"));
    assert_eq!(at(&v, "big"), &Value::Float(8.0));
    assert_eq!(at(&v, "btn.color"), &s("hsl(220)"));
}

#[test]
fn 여러_문서_파일은_레이블로_고른다() {
    let ctx = files(&[(
        "lib.daun",
        "--- light\nbg: \"white\"\n--- dark\nbg: @@_base.bg\n--- _base\nbg: \"black\"",
    )]);
    let v = one(ctx.eval_named("main.daun", &src("d: (import \"lib.daun\" \"dark\")")));
    assert_eq!(at(&v, "d.bg"), &s("black"));

    let e = ctx
        .eval_named("main.daun", &src("d: (import \"lib.daun\")"))
        .unwrap_err();
    assert!(e.message.contains("하나가 아닙니다"), "{e}");
    let e = ctx
        .eval_named("main.daun", &src("d: (import \"lib.daun\" \"nope\")"))
        .unwrap_err();
    assert!(e.message.contains("light, dark, _base"), "{e}");
}

#[test]
fn 밑줄_문서만_더_있으면_레이블_없이_임포트한다() {
    let ctx = files(&[("lib.daun", "--- main\nx: @@_h.y\n--- _h\ny: 1")]);
    let v = one(ctx.eval_named("main.daun", &src("a: (import \"lib.daun\")")));
    assert_eq!(at(&v, "a.x"), &int(1));
}

#[test]
fn 순환_임포트는_경로와_함께_오류다() {
    let ctx = files(&[
        ("a.daun", "x: (import \"b.daun\")"),
        ("b.daun", "y: (import \"a.daun\")"),
    ]);
    let e = ctx
        .eval_named("main.daun", &src("m: (import \"a.daun\")"))
        .unwrap_err();
    assert!(e.message.contains("순환 임포트"), "{e}");
    assert_eq!(e.chain, vec!["a.daun", "b.daun", "a.daun"]);
    assert_eq!(e.file.as_deref(), Some("b.daun"));

    let e = ctx
        .eval_named("a.daun", &src("x: (import \"a.daun\")"))
        .unwrap_err();
    assert_eq!(e.chain, vec!["a.daun", "a.daun"]);
}

#[test]
fn 임포트_오류는_그_파일_이름과_위치를_보인다() {
    let ctx = files(&[
        ("bad.daun", "a: 1\nb: (+ 1 \"x\")"),
        ("syntax.daun", "a: [1,"),
    ]);
    let e = ctx
        .eval_named("main.daun", &src("m: (import \"bad.daun\")"))
        .unwrap_err();
    assert_eq!(e.file.as_deref(), Some("bad.daun"));
    // 머리 줄까지 센 줄
    assert_eq!(e.line, 3);

    let e = ctx
        .eval_named("main.daun", &src("m: (import \"syntax.daun\")"))
        .unwrap_err();
    assert_eq!(e.file.as_deref(), Some("syntax.daun"));

    let e = ctx
        .eval_named("main.daun", &src("a: 1\nm: (import \"missing.daun\")"))
        .unwrap_err();
    assert_eq!(e.file.as_deref(), Some("main.daun"));
    assert_eq!((e.line, e.column), (3, 4));
    assert!(e.message.contains("missing.daun"), "{e}");

    let e = ctx
        .eval_named("main.daun", &src("p: \"x.daun\"\nm: (import @p)"))
        .unwrap_err();
    assert!(e.message.contains("문자열 리터럴"), "{e}");
}

#[test]
fn 임포트한_파일_목록을_돌려준다() {
    let ctx = files(&[
        ("a/x.daun", "y: (import \"../y.daun\")"),
        ("y.daun", "v: 1"),
    ]);
    let list = ctx
        .imports(
            Some("main.daun"),
            &src("x: (import \"a/x.daun\")\ny: (import \"y.daun\")"),
        )
        .unwrap();
    assert_eq!(list, vec!["a/x.daun", "y.daun"]);
}

#[test]
fn 임포트는_파일_시스템에서_읽는다() {
    let dir = std::env::temp_dir().join(format!("daun-import-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("sub/lib.daun"), src("v: 42")).unwrap();
    std::fs::write(dir.join("main.daun"), src("x: (import \"sub/lib.daun\")")).unwrap();
    let v = Context::new().eval_file(dir.join("main.daun")).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(at(&v[0], "x.v"), &int(42));
}

#[test]
fn 읽어_둔_임포트_파일은_비울_때까지_다시_쓴다() {
    use std::cell::Cell;
    use std::rc::Rc;
    let count = Rc::new(Cell::new(0));
    let c = count.clone();
    let mut ctx = Context::new();
    ctx.set_loader(move |_| {
        c.set(c.get() + 1);
        Ok(src(&format!("v: {}", c.get())))
    });
    let main = src("x: (import \"lib.daun\")");
    assert_eq!(at(&one(ctx.eval_named("m.daun", &main)), "x.v"), &int(1));
    assert_eq!(at(&one(ctx.eval_named("m.daun", &main)), "x.v"), &int(1));
    ctx.clear_cache();
    assert_eq!(at(&one(ctx.eval_named("m.daun", &main)), "x.v"), &int(2));
    assert_eq!(count.get(), 2);
}

// ── 패치 ────────────────────────────────────────────────────

const BASE: &str = r#"
_hue: 220
accent: (fmt "hsl({})" @_hue)
font:
  size: 14
  family: "sans"
  ligatures: true
keys: { "ctrl+w": "close", "ctrl+q": "quit" }
pad: [4, 8]
"#;

#[test]
fn 맵은_깊게_합치고_원본에서_계산한_값도_바뀐다() {
    let v = patched(BASE, &["_hue: 10\nfont:\n  size: 16"]);
    assert_eq!(at(&v, "accent"), &s("hsl(10)"));
    assert_eq!(at(&v, "font.size"), &int(16));
    assert_eq!(at(&v, "font.family"), &s("sans"));
}

#[test]
fn 키_앞_표시로_추가_교체_삭제한다() {
    let v = patched(
        BASE,
        &[r#"
font:
  size: (calc self + 2)
  +weight: 700
  !ligatures
keys: { !"ctrl+q", +"ctrl+t": "new" }
=pad: { x: 1 }
"#],
    );
    assert_eq!(at(&v, "font.size"), &Value::Float(16.0));
    assert_eq!(at(&v, "font.weight"), &int(700));
    assert!(v.pointer("font.ligatures").is_none());
    assert!(v.pointer("keys.ctrl+q").is_none());
    assert_eq!(at(&v, "keys.ctrl+t"), &s("new"));
    assert_eq!(at(&v, "pad.x"), &int(1));
}

#[test]
fn 리스트는_대입으로_고친다() {
    let v = patched(BASE, &["=pad: [0, ...self, 12]", "pad: [...self, 16]"]);
    assert_eq!(
        at(&v, "pad"),
        &Value::List(vec![int(0), int(4), int(8), int(12), int(16)])
    );
}

#[test]
fn 패치를_차례로_겹친다() {
    let v = patched(
        BASE,
        &["font:\n  size: (* self 2)", "font:\n  size: (+ self 1)"],
    );
    assert_eq!(at(&v, "font.size"), &Value::Float(29.0));
}

#[test]
fn 지운_키를_참조하면_없는_키와_같은_오류다() {
    let base = "font: { size: 14, family: \"sans\" }\nlabel: @font.family";
    let e = patch_err(base, "font:\n  !family");
    assert!(e.message.contains("키 'family' 가 없습니다"), "{e}");
    let v = patched(
        "a: { x: 1, y: 2 }\nn: (len @a)\nk: (keys @a)",
        &["a:\n  !y"],
    );
    assert_eq!(at(&v, "n"), &int(1));
    assert_eq!(at(&v, "k"), &Value::List(vec![s("x")]));
}

#[test]
fn 펼친_맵과_식_위에도_겹친다() {
    let base = r#"
_btn: { color: "gray", size: 2 }
spread:
  ...@_btn
  extra: 1
ref: @_btn
"#;
    let v = patched(
        base,
        &["spread:\n  color: \"red\"\n  !size\nref:\n  size: (* self 3)\n  !color"],
    );
    assert_eq!(at(&v, "spread.color"), &s("red"));
    assert!(v.pointer("spread.size").is_none());
    assert_eq!(at(&v, "ref.size"), &Value::Float(6.0));
    assert!(v.pointer("ref.color").is_none());
    // 원본의 _btn 은 그대로
    let v = patched(base, &["ref:\n  color: \"red\""]);
    assert_eq!(at(&v, "spread.color"), &s("gray"));

    let e = patch_err(base, "ref:\n  nope: 1");
    assert!(e.message.contains("원본에 없는 키"), "{e}");
    assert!(e.message.contains("color, size"), "{e}");
    assert_eq!(e.file.as_deref(), Some("p.daun"));
    let e = patch_err(base, "spread:\n  !nope");
    assert!(e.message.contains("원본에 없는 키"), "{e}");
    let e = patch_err(base, "spread:\n  +color: 1");
    assert!(e.message.contains("이미 있는 키"), "{e}");
    let e = patch_err(base, "spread:\n  color: [1]");
    assert!(e.message.contains("원본은 값인데 패치는 리스트"), "{e}");
}

#[test]
fn 레이블로_문서를_짝짓는다() {
    let base = "--- light\nbg: \"white\"\n--- dark\nbg: \"black\"";
    let r = Context::new()
        .eval_patched(
            ("b.daun", &src(base)),
            &[("p.daun", &patch_src("--- dark\nbg: \"navy\""))],
        )
        .unwrap();
    assert_eq!(at(&r[1].1, "bg"), &s("navy"));
    assert_eq!(at(&r[0].1, "bg"), &s("white"));

    let e = Context::new()
        .eval_patched(
            ("b.daun", &src(base)),
            &[("p.daun", &patch_src("bg: \"navy\""))],
        )
        .unwrap_err();
    assert!(e.message.contains("원본 문서가 하나일 때만"), "{e}");
    let e = Context::new()
        .eval_patched(
            ("b.daun", &src(base)),
            &[("p.daun", &patch_src("--- dim\nbg: 1"))],
        )
        .unwrap_err();
    assert!(e.message.contains("'dim'"), "{e}");
}

#[test]
fn 패치_오류는_패치_위치와_원본_키를_보인다() {
    let e = patch_err(BASE, "font:\n  szie: 16");
    assert_eq!(e.file.as_deref(), Some("p.daun"));
    assert_eq!((e.line, e.column), (2, 3));
    assert!(e.message.contains("font.szie"), "{e}");
    assert!(e.message.contains("family, ligatures, size"), "{e}");
    assert!(e.message.contains("base.daun"), "{e}");

    let e = patch_err(BASE, "font: 3");
    assert!(e.message.contains("원본은 맵인데 패치는 값"), "{e}");
    let e = patch_err(BASE, "pad: { x: 1 }");
    assert!(e.message.contains("원본은 리스트인데 패치는 맵"), "{e}");
    let e = patch_err(BASE, "font:\n  +size: 1");
    assert!(e.message.contains("이미 있는 키"), "{e}");
    let e = patch_err(BASE, "font:\n  !nope");
    assert!(e.message.contains("원본에 없는 키"), "{e}");
    let e = patch_err(BASE, "=nope: 1");
    assert!(e.message.contains("원본에 없는 키"), "{e}");
    let e = patch_err(BASE, "font:\n  +w: self");
    assert!(e.message.contains("self"), "{e}");
    let e = patch_err(BASE, "=font: { +size: 1 }");
    assert!(e.message.contains("키 앞 표시"), "{e}");
    let e = patch_err(BASE, "font:\n  ...@x");
    assert!(e.message.contains("펼치기"), "{e}");
    let e = patch_err(BASE, "font:\n  (\"k\"): 1");
    assert!(e.message.contains("계산된 키"), "{e}");
    let e = patch_err(BASE, "font:\n  !size: 1");
    assert!(e.line == 2, "{e}");

    // 평가할 때 드러나는 오류도 패치 파일 위치
    let e = patch_err("_b: { a: 1 }\nx: @_b", "x: [1]");
    assert!(e.message.contains("원본은 맵인데 패치는 리스트"), "{e}");
    assert_eq!(e.file.as_deref(), Some("p.daun"));
}

#[test]
fn self_는_패치에서만_쓴다() {
    let e = err("a: self");
    assert!(e.message.contains("패치 파일에서만"), "{e}");
    let e = err("a: (let [self 1] 1)");
    assert!(e.message.contains("패치 파일에서만"), "{e}");
    // 키 이름으로는 쓸 수 있다
    assert_eq!(at(&ok("self: 1\nb: @self"), "b"), &int(1));
    // 패치 안에서도 이름으로 묶을 수 없다
    let e = patch_err(BASE, "font:\n  size: (let [self 1] self)");
    assert!(e.message.contains("예약어"), "{e}");
    // 표시는 패치 파일에서만
    let e = err("+a: 1");
    assert!(!e.message.is_empty());
}

#[test]
fn 패치_안에서_임포트와_함수를_쓴다() {
    // 임포트 경로는 패치 파일 기준: ui/../extra.daun = extra.daun
    let ctx = files(&[("extra.daun", "_inc: (fn [x] (+ x 1))")]);
    let v = one(ctx.eval_patched(
        ("ui/base.daun", &src("font:\n  size: 14")),
        &[(
            "ui/p.daun",
            &patch_src("font:\n  size: (@._e._inc self)\n  +_e: (import \"../extra.daun\")"),
        )],
    ));
    assert_eq!(at(&v, "font.size"), &Value::Float(15.0));
}

#[test]
fn 문서의_예시() {
    // README
    let theme = "_hue: 220\n_shade: (fn [l] (fmt \"hsl({} 60% {}%)\" @_hue l))\naccent: (@_shade 50)\nhover: (@_shade 60)";
    let ctx = files(&[("theme.daun", theme)]);
    let v = one(ctx.eval_named(
        "bar.daun",
        &src("_t: (import \"theme.daun\")\nbackground: @_t.accent"),
    ));
    assert_eq!(at(&v, "background"), &s("hsl(220 60% 50%)"));
    let v = patched(theme, &["_hue: 10\nhover: \"red\""]);
    assert_eq!(at(&v, "accent"), &s("hsl(10 60% 50%)"));
    assert_eq!(at(&v, "hover"), &s("red"));

    // SPEC 9장
    let v = patched(
        BASE,
        &[r#"
_hue: 10
font:
  size: (calc self + 2)
  +weight: 700
  !ligatures
=pad: [0, ...self]
"#],
    );
    assert_eq!(at(&v, "accent"), &s("hsl(10)"));
    assert_eq!(at(&v, "pad.0"), &int(0));
}

#[test]
fn 패치_let_블록은_원본과_겹치지_않는_지역_변수다() {
    let base = "k: 1\n_k: 2\nfont: { size: 10, line: 20 }\nref: @_btn\n_btn: { w: 4 }\npad: [4, 8]";
    let v = patched(
        base,
        &[r#"
let:
  k: 1.5
  big: (calc 20 * k)
font:
  size: (calc self * k)
  line: big
ref:
  w: (* self k)
=pad: [(* 4 k)]
_k: (+ k 1)
"#],
    );
    assert_eq!(at(&v, "k"), &int(1)); // 원본 k 는 그대로
    assert_eq!(at(&v, "font.size"), &Value::Float(15.0));
    assert_eq!(at(&v, "font.line"), &Value::Float(30.0));
    assert_eq!(at(&v, "ref.w"), &Value::Float(6.0));
    assert_eq!(at(&v, "pad.0"), &Value::Float(6.0));
    assert!(v.pointer("let").is_none());
    // 흐름 맵도
    let v = patched("a: 1", &["{ let: { n: 5 }, a: n }"]);
    assert_eq!(at(&v, "a"), &int(5));
    // 따옴표 "let" 은 원본의 let 키
    let v = patched("let: 1", &["\"let\": 2"]);
    assert_eq!(at(&v, "let"), &int(2));
}

#[test]
fn 패치_let_블록_오류() {
    let base = "a: 1\nb: { c: 1 }";
    let e = patch_err(base, "a: 2\nlet:\n  n: 1");
    assert!(e.message.contains("맨 처음"), "{e}");
    let e = patch_err(base, "b:\n  let:\n    n: 1\n  c: n");
    assert!(e.message.contains("맨 처음"), "{e}");
    let e = patch_err(base, "let:\n  n: self\na: n");
    assert!(e.message.contains("self"), "{e}");
    let e = patch_err(base, "let:\n  n: @.a\na: n");
    assert!(e.message.contains("상대 참조"), "{e}");
    let e = patch_err(base, "let:\n  self: 1\na: 2");
    assert!(e.message.contains("예약어"), "{e}");
    let e = patch_err(base, "let:\n  \"a-b\": 1\na: 2");
    assert!(e.message.contains("식별자"), "{e}");
    let e = patch_err(base, "let: 3\na: 2");
    assert!(e.message.contains("이름: 값"), "{e}");
    // 뒤에 선언한 것은 앞에서 볼 수 없다
    let e = patch_err(base, "let:\n  x: y\n  y: 1\na: x");
    assert!(e.message.contains("'y'"), "{e}");
    // 원본 파일에서 let: 은 평범한 키
    assert_eq!(at(&ok("let: 1"), "let"), &int(1));
}

#[test]
fn 문서의_let_예시() {
    let v = patched(
        "font: { size: 16 }\npad: [4, 8]",
        &["let:\n  k: 1.25\n  line: (calc 20 * k)\nfont:\n  size: (calc self * k)\n  +height: line\n=pad: [(* 4 k), (* 8 k)]"],
    );
    assert_eq!(at(&v, "font.size"), &Value::Float(20.0));
    assert_eq!(at(&v, "font.height"), &Value::Float(25.0));
    assert_eq!(at(&v, "pad.1"), &Value::Float(10.0));
}

#[test]
fn 파일_시스템의_임포트는_바뀌면_다시_읽는다() {
    let dir = std::env::temp_dir().join(format!("daun-stale-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("lib.daun");
    let main = dir.join("main.daun");
    std::fs::write(&lib, src("v: 1")).unwrap();
    std::fs::write(&main, src("x: (import \"lib.daun\")")).unwrap();
    let ctx = Context::new();
    assert_eq!(at(&ctx.eval_file(&main).unwrap()[0], "x.v"), &int(1));
    assert_eq!(at(&ctx.eval_file(&main).unwrap()[0], "x.v"), &int(1));
    std::fs::write(&lib, src("v: 22")).unwrap();
    assert_eq!(at(&ctx.eval_file(&main).unwrap()[0], "x.v"), &int(22));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn 읽기_함수로_읽은_파일은_하나씩_비울_수_있다() {
    use std::cell::RefCell;
    use std::rc::Rc;
    let files = Rc::new(RefCell::new(HashMap::from([
        ("a.daun".to_string(), src("v: 1")),
        ("b.daun".to_string(), src("v: 1")),
    ])));
    let f = files.clone();
    let mut ctx = Context::new();
    ctx.set_loader(move |p| f.borrow().get(p).cloned().ok_or_else(|| "없는 파일".into()));
    let main = src("a: (import \"a.daun\")\nb: (import \"b.daun\")");
    let run = |ctx: &Context| one(ctx.eval_named("m.daun", &main));
    run(&ctx);
    files.borrow_mut().insert("a.daun".into(), src("v: 2"));
    files.borrow_mut().insert("b.daun".into(), src("v: 2"));
    ctx.invalidate("a.daun");
    let v = run(&ctx);
    assert_eq!((at(&v, "a.v"), at(&v, "b.v")), (&int(2), &int(1)));
}

#[test]
fn 준비해_둔_문서는_임포트를_다시_찾지_않고_같은_결과를_낸다() {
    let mut ctx = files(&[("lib.daun", "v: 1")]);
    ctx.set_param("n", Value::Int(2));
    let text = src("--- a\nx: (import \"lib.daun\")\ny: $n\n--- _b\nz: 1");
    let docs = daun::parse(&text).unwrap();
    let p = daun::Prepared::new("m.daun", text.clone(), docs.clone());
    let want = ctx.eval_parsed_named("m.daun", &text, &docs).unwrap();
    assert_eq!(ctx.eval_prepared(&p).unwrap(), want);
    ctx.set_param("n", Value::Int(3));
    let v = ctx.eval_prepared(&p).unwrap();
    assert_eq!(at(&v[0].1, "y"), &int(3));
    // 임포트를 찾다 난 오류는 평가할 때 알린다
    let text = src("p: \"x\"\nm: (import @p)");
    let p = daun::Prepared::new("m.daun", text.clone(), daun::parse(&text).unwrap());
    let e = ctx.eval_prepared(&p).unwrap_err();
    assert!(e.message.contains("문자열 리터럴"), "{e}");
}

#[test]
fn 호스트_값의_경로_오류는_그대로다() {
    let mut ctx = Context::new();
    ctx.set_param(
        "t",
        Value::Map(vec![
            ("a".into(), Value::List(vec![Value::Int(1)])),
            ("s".into(), Value::Int(5)),
        ]),
    );
    let e = |s: &str| body(ctx.eval_one(&src(s)).unwrap_err()).message;
    assert_eq!(
        ctx.eval_one(&src("x: $t.a.0")).unwrap().get("x"),
        Some(&int(1))
    );
    assert!(e("x: $t.b").contains("키 'b' 가 없습니다"));
    assert!(e("x: $t.a.3").contains("인덱스 3 가 범위를 벗어났습니다"));
    assert!(e("x: $t.a.k").contains("리스트에는 키 'k'"));
    assert!(e("x: $t.s.k").contains("int 값 안으로는"));
    assert_eq!(
        ctx.eval_one(&src("x: (default $t.a.0 9)"))
            .unwrap()
            .get("x"),
        Some(&int(1))
    );
}
