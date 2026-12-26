//! 스키마 단언 (`$$` 블록)

use std::collections::HashMap;

use daun::{Context, Error, Value};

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
fn run(ctx: &Context, text: &str) -> Result<Value, Error> {
    ctx.eval_named("main.daun", &src(text))
        .map(|mut d| d.remove(0).1)
        .map_err(body)
}
fn ok(src: &str) -> Value {
    ok_in(&Context::new(), src)
}
fn ok_in(ctx: &Context, src: &str) -> Value {
    run(ctx, src).unwrap_or_else(|e| panic!("평가 실패:\n{e}\n--- 소스 ---\n{src}"))
}
fn err(src: &str) -> Error {
    err_in(&Context::new(), src)
}
fn err_in(ctx: &Context, src: &str) -> Error {
    match run(ctx, src) {
        Ok(v) => panic!("오류여야 하는데 성공: {v:?}\n--- 소스 ---\n{src}"),
        Err(e) => e,
    }
}
#[track_caller]
fn has(e: &Error, text: &str) {
    assert!(e.message.contains(text), "'{text}' 가 없음: {e}");
}
fn map(list: &[(&str, Value)]) -> Value {
    Value::Map(
        list.iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    )
}
fn s(x: &str) -> Value {
    Value::Str(x.into())
}
fn theme(tab: Value) -> Value {
    map(&[("size", map(&[("tab", tab)]))])
}

// ── 대상 ─────────────────────────────────────────────────────

#[test]
fn 블록은_키의_앞뒤_어디에_두어도_되고_결과에_나가지_않는다() {
    for src in [
        "abc: 10\n$$:\n  abc: int",
        "$$:\n  abc: int\nabc: 10",
        "$$: { abc: int }\nabc: 10",
    ] {
        assert_eq!(ok(src), map(&[("abc", Value::Int(10))]));
    }
    assert_eq!(ok("$$types:\n  abc: int"), map(&[]));
}

#[test]
fn 모양이_다르면_값의_자리와_단언의_자리를_알려준다() {
    let e = err("abc: \"x\"\n$$:\n  abc: int");
    assert_eq!((e.line, e.column), (1, 6));
    has(&e, "abc: 단언은 int 인데 값은 str \"x\" 입니다");
    has(&e, "단언: main.daun:4:3");
    let e = err("--- a\nm: { x: [1, true] }\n$$:\n  m: { x: [int] }");
    assert_eq!((e.line, e.column), (2, 13));
    has(&e, "a.m.x.1:");
}

#[test]
fn 대상이_없으면_검사하지_않는다() {
    ok("a: 1\n$$:\n  point: int\n  a.b: int\n  c.d: int");
    ok("point: (when false \"x\")\n$$:\n  point: int");
}

#[test]
fn 일반_키의_단언은_최상위에만_해당한다() {
    ok("enemy: { point: \"x\" }\n$$:\n  point: int");
}

#[test]
fn 경로로_깊은_값을_검사한다() {
    let schema = "\n$$:\n  enemy.point: int\n  l.1: str\n  e.\"a.b\": int";
    ok(&format!("enemy: {{ point: 3, name: \"orc\" }}{schema}"));
    has(&err(&format!("enemy: {{ point: 3.5 }}{schema}")), "(int …)");
    has(&err(&format!("l: [1, 2]{schema}")), "l.1:");
    has(
        &err(&format!("e: {{ \"a.b\": \"x\" }}{schema}")),
        "e.\"a.b\":",
    );
}

#[test]
fn 맵_스키마는_키가_있어야_하고_경로는_없어도_된다() {
    has(
        &err("enemy: { name: \"orc\" }\n$$:\n  enemy: { point: int, ... }"),
        "키 'point' 가 없습니다",
    );
    ok("enemy: { name: \"orc\" }\n$$:\n  enemy.point: int");
    ok("$$:\n  enemy: { point: int, ... }\n  enemy.point: int");
}

#[test]
fn 단언은_문서마다_따로다() {
    let ctx = Context::new();
    let r = ctx.eval(&src("--- a\nx: 1\n$$:\n  x: int\n--- b\nx: \"s\""));
    assert_eq!(r.unwrap().len(), 2);
    let e = ctx
        .eval(&src(
            "--- a\nx: 1\n$$:\n  x: int\n--- b\nx: \"s\"\n$$:\n  x: int",
        ))
        .unwrap_err();
    has(&e, "b.x:");
}

#[test]
fn 비공개_키도_검사하고_참조한_비공개_문서도_검사한다() {
    has(&err("_a: \"x\"\nb: 1\n$$:\n  _a: int"), "_a:");
    let src = "--- main\na: @@_d.x\n--- _d\nx: 1\ny: \"s\"\n$$:\n  y: int";
    has(&err(src), "_d.y:");
    ok("--- main\na: 1\n--- _d\ny: \"s\"\n$$:\n  y: int");
}

// ── 플레이스홀더 ─────────────────────────────────────────────

#[test]
fn 플레이스홀더_단언은_파일_전체에_깊이와_상관없이_유효하다() {
    let src = "--- layout\nabc: { deep: [$theme] }\n--- style\nx: 1\n$$:\n  $theme: { size: { tab: int } }";
    let mut ctx = Context::new();
    ctx.set_param("theme", theme(Value::Int(3)));
    ok_in(&ctx, src);
    ctx.set_param("theme", theme(s("x")));
    let e = err_in(&ctx, src);
    has(&e, "$theme.size.tab: 단언은 int");
    assert_eq!((e.line, e.column), (2, 15));
}

#[test]
fn 쓰지_않은_플레이스홀더는_검사하지_않는다() {
    let mut ctx = Context::new();
    ctx.set_param("theme", s("x"));
    ok_in(&ctx, "a: 1\n$$:\n  $theme: int");
    ok_in(&ctx, "a: $theme\n$$:\n  $theme.size: int");
}

#[test]
fn 플레이스홀더의_기본값도_검사한다() {
    let schema = "\n$$:\n  $d: float\n  $t.size: int";
    ok(&format!("a: (default $d 1.0){schema}"));
    has(&err(&format!("a: (default $d 1){schema}")), "$d:");
    has(
        &err(&format!("a: (default $t.size \"x\"){schema}")),
        "$t.size:",
    );
    has(
        &err(&format!("a: (default $t {{ size: \"x\" }}){schema}")),
        "$t.size:",
    );
}

// ── 타입 ─────────────────────────────────────────────────────

#[test]
fn 기본_타입은_값을_변환하지_않는다() {
    ok("n: null\nb: true\ni: 1\nf: 1.0\ns: \"\"\nl: [1, \"a\"]\nm: { x: 1 }\n$$:\n  n: null\n  b: bool\n  i: int\n  f: float\n  s: str\n  l: list\n  m: map");
    has(
        &err("a: 1\n$$:\n  a: float"),
        "단언은 float 인데 값은 int 1",
    );
    has(&err("a: (calc 1 + 2)\n$$:\n  a: int"), "float 3.0");
}

#[test]
fn 적지_않은_키는_점_세_개가_있을_때만_허용한다() {
    has(
        &err("m: { a: 1, ph: 2 }\n$$:\n  m: { a: int }"),
        "m.ph: 단언에 없는 키",
    );
    ok("m: { a: 1, ph: 2 }\n$$:\n  m: { a: int, ... }");
    ok("m: { a: 1, ph: 2 }\n$$:\n  m:\n    a: int\n    ...");
    ok("m: { a: 1, _x: 2, gone: (when false 1) }\n$$:\n  m: { a: int }");
}

#[test]
fn 물음표는_키에_붙으면_없어도_되고_타입에_붙으면_null_이_된다() {
    let table = [
        ("{ gap?: int }", [true, false, true]),
        ("{ gap: int? }", [false, true, true]),
        ("{ gap?: int? }", [true, true, true]),
    ];
    for (schema, expected) in table {
        for (value, want) in ["{}", "{ gap: null }", "{ gap: 4 }"].iter().zip(expected) {
            let src = format!("m: {value}\n$$:\n  m: {schema}");
            assert_eq!(run(&Context::new(), &src).is_ok(), want, "{src}");
        }
    }
    ok("m: { gap: (when false 4) }\n$$:\n  m: { gap?: int }");
}

#[test]
fn 리스트와_허용값과_여러_타입() {
    ok("l: []\na: \"row\"\nn: 1.5\n$$:\n  l: [int]\n  a: \"row\" | \"column\"\n  n: int | float");
    has(
        &err("a: \"rwo\"\n$$:\n  a: \"row\" | \"column\""),
        "단언은 \"row\" | \"column\" 인데 값은 str \"rwo\"",
    );
    ok("l: [1, null]\n$$:\n  l: [int?]");
    has(&err("l: [1, null]\n$$:\n  l: [int]?"), "l.1:");
    ok("a: null\n$$:\n  a: (int | str)?");
    ok("a: { grid: 1 }\n$$:\n  a: { linear: int } | { grid: int }");
}

#[test]
fn 쓸_수_없는_스키마는_파싱할_때_오류다() {
    for (schema, text) in [
        ("a: number", "알 수 없는 타입 'number'"),
        ("a: int | !", "결과 타입에서만"),
        ("a: @b", "참조"),
        ("a: [int str]", "하나만"),
        ("a: { b.c: int }", "경로 키"),
        ("a: { $t: int }", "플레이스홀더"),
        ("a?: int", "대상에는 ?"),
        ("...", "맵 스키마 안에서만"),
        ("...@x", "만 펼칠 수"),
        ("a:", "스키마가 없습니다"),
        ("a: int\n  a: int", "두 번"),
        ("_f: fn(int)", "결과 타입이 없습니다"),
        ("_f: fn(...[float], int) -> str", "맨 뒤에 하나만"),
        ("_f: fn(str; int, ...[float], int) -> str", "맨 뒤에 하나만"),
        ("_f: fn(int; int; int) -> str", "한 번만"),
        ("...(for x in [1] { a: int })", "merge"),
    ] {
        has(&err(&format!("a: 1\n$$:\n  {schema}")), text);
    }
}

#[test]
fn 블록을_둘_수_없는_자리() {
    has(&err("a:\n  $$:\n    b: int"), "최상위");
    has(&err("a: { $$: { b: int } }"), "최상위");
    has(&err("a: 1\n$$:\n  a: int\n$$:\n  a: int"), "하나만");
    has(
        &err("$$t:\n  a: int\n--- b\n$$t:\n  a: int"),
        "이미 있습니다",
    );
    let e = Context::new()
        .eval_patched(("b", &src("a: 1")), &[("p", &patch_src("$$:\n  a: int"))])
        .unwrap_err();
    has(&e, "패치");
}

#[test]
fn 패치한_값도_원본의_단언으로_검사한다() {
    let base = "font: { size: 14 }\n$$:\n  font.size: int";
    let base = src(base);
    let run =
        |p: &str| Context::new().eval_patched(("b.daun", &base), &[("p.daun", &patch_src(p))]);
    run("font: { size: 16 }").unwrap();
    let e = run("font: { size: (calc self * 1.5) }").unwrap_err();
    has(&e, "font.size:");
    assert_eq!(e.file.as_deref(), Some("p.daun"));
}

// ── 함수 ─────────────────────────────────────────────────────

#[test]
fn 함수를_부를_때_인자와_결과를_검사한다() {
    let f = "_d: (fn [x] (int x * 2))\n$$:\n  _d: fn(int) -> int\n";
    ok(&format!("{f}a: (@_d 2)"));
    let e = err(&format!("{f}a: (@_d \"x\")"));
    has(&e, "_d: 1번째 인자: 단언은 int");
    has(&e, "단언: fn(int) -> int");
    has(
        &err("_d: (fn [x] (* x 2))\na: (@_d 2)\n$$:\n  _d: fn(int) -> int"),
        "결과:",
    );
    has(
        &err("_d: (fn [x y] x)\n$$:\n  _d: fn(int) -> int"),
        "2개를 받습니다",
    );
    has(
        &err("_d: 3\n$$:\n  _d: fn(int) -> int"),
        "단언은 fn(int) -> int 인데",
    );
}

#[test]
fn 느낌표가_있어야_결과가_nothing_일_수_있다() {
    let f = "_p: (fn [x] (when (> x 0) x))\nlist: [(@_p 1), (@_p -1), (@_p 3)]\n$$:\n";
    let v = ok(&format!("{f}  _p: fn(int) -> int | !"));
    assert_eq!(
        v.get("list"),
        Some(&Value::List(vec![Value::Int(1), Value::Int(3)]))
    );
    has(&err(&format!("{f}  _p: fn(int) -> int")), "nothing");
    has(&err(&format!("{f}  _p: fn(int) -> int?")), "nothing");
}

#[test]
fn 함수를_돌려주거나_받는_함수() {
    let f = "_add: (fn [a] (fn [b] (calc a + b)))\n_two: (@_add 2)\n$$:\n  _add: fn(int) -> fn(int) -> float\n";
    ok(&format!("{f}r: (@_two 3)"));
    has(&err(&format!("{f}r: (@_two \"x\")")), "1번째 인자");
    let f = "_ap: (fn [f x] (f x))\n_id: (fn [x] x)\n$$:\n  _ap: fn(fn(int) -> int, int | str) -> int | str\n";
    ok(&format!("{f}r: (@_ap @_id 4)"));
    has(&err(&format!("{f}r: (@_ap @_id \"s\")")), "1번째 인자");
    // 단언은 넘겨받은 함수에만 걸리고 원래 함수에는 걸리지 않는다
    ok(&format!("{f}r: (@_ap @_id 4)\nq: (@_id \"s\")"));
}

#[test]
fn 맵_안의_함수에도_단언을_건다() {
    for lib in [
        "_lib: { f: (fn [x] x) }",
        "_lib: (merge { f: (fn [x] x) })",
        "_lib: { ...{ f: (fn [x] x) } }",
    ] {
        for schema in ["_lib.f: fn(int) -> int", "_lib: { f: fn(int) -> int }"] {
            ok(&format!("{lib}\na: (@_lib.f 1)\n$$:\n  {schema}"));
            let e = err(&format!("{lib}\na: (@_lib.f \"x\")\n$$:\n  {schema}"));
            has(&e, "1번째 인자");
        }
    }
}

fn host() -> Context {
    let mut ctx = Context::new();
    ctx.register("count", |a| Ok(Value::Int(a.len() as i64)));
    ctx
}

#[test]
fn 세미콜론_뒤의_인자는_앞에서부터_채운다() {
    let ctx = host();
    let f = "$$:\n  count: fn(float, float, float; float, int) -> int\na: ";
    ok_in(&ctx, &format!("{f}(count 1.0 1.0 1.0)"));
    ok_in(&ctx, &format!("{f}(count 1.0 1.0 1.0 1.0)"));
    ok_in(&ctx, &format!("{f}(count 1.0 1.0 1.0 1.0 1)"));
    has(
        &err_in(&ctx, &format!("{f}(count 1.0 1.0 1.0 1)")),
        "4번째 인자",
    );
    has(&err_in(&ctx, &format!("{f}(count 1.0 1.0)")), "3~5개");
    has(
        &err_in(&ctx, &format!("{f}(count 1.0 1.0 1.0 1.0 1 1)")),
        "3~5개",
    );
}

#[test]
fn 나머지_인자는_몇_개든_온다() {
    let ctx = host();
    let f = "$$:\n  count: fn(str; int, ...[float]) -> int\na: ";
    ok_in(&ctx, &format!("{f}(count \"a\")"));
    ok_in(&ctx, &format!("{f}(count \"a\" 1 1.0 2.0 3.0)"));
    has(
        &err_in(&ctx, &format!("{f}(count \"a\" 1 1.0 2)")),
        "4번째 인자",
    );
    has(&err_in(&ctx, &format!("{f}(count)")), "1개 이상");
}

#[test]
fn 호스트_함수의_단언은_파일_전체에_유효하다() {
    let ctx = host();
    let src = "--- a\nx: (count 1)\n--- b\n$$:\n  count: fn(str) -> int";
    has(&err_in(&ctx, src), "count: 1번째 인자");
    has(
        &err_in(&ctx, "a: (count 1)\n$$:\n  count: fn(int) -> str"),
        "결과:",
    );
    has(
        &err("a: 1\n$$:\n  mix: fn(int) -> int | !"),
        "호스트 함수는",
    );
    has(
        &err("a: 1\n$$:\n  mix: fn(fn(int) -> int) -> int"),
        "호스트 함수는",
    );
    has(&err("a: 1\n$$:\n  merge: fn(map) -> map"), "내장 이름");
    // 등록하지 않은 함수의 단언은 검사하지 않는다
    ok("a: 1\n$$:\n  mix: fn(int) -> int");
}

#[test]
fn 함수_타입을_여럿_적으면_인자에_맞는_것으로_검사한다() {
    let f = "_id: (fn [x] x)\n$$:\n  _id: (fn(int) -> int) | (fn(str) -> str)\na: ";
    ok(&format!("{f}(@_id 1)\nb: (@_id \"s\")"));
    has(&err(&format!("{f}(@_id true)")), "맞는 단언이 없습니다");
}

// ── 이름, 임포트 ─────────────────────────────────────────────

const TYPES: &str = "$$types:\n  $theme: { size: { tab: int } }\n  point: { x: int, y: int }\n  count: fn(int) -> int\n";

#[test]
fn 이름_붙인_블록도_같은_문서를_검사한다() {
    has(&err("point: 1\n$$types:\n  point: str"), "point:");
}

#[test]
fn 임포트한_단언은_따로_적용하지_않아도_유효하다() {
    let mut ctx = files(&[("types.daun", TYPES)]);
    ctx.register("count", |a| Ok(Value::Int(a.len() as i64)));
    let head = "$$:\n  ...(import \"types.daun\" \"$$types\")\n";
    ctx.set_param("theme", theme(Value::Int(1)));
    ok_in(
        &ctx,
        &format!("{head}point: {{ x: 1, y: 2 }}\nabc: $theme\nc: (count 1)"),
    );
    let e = err_in(&ctx, &format!("{head}point: {{ x: 1 }}"));
    has(&e, "키 'y' 가 없습니다");
    has(&e, "단언: types.daun:4:3");
    assert_eq!(e.file.as_deref(), Some("main.daun"));
    has(&err_in(&ctx, &format!("{head}c: (count \"x\")")), "count:");
    ctx.set_param("theme", theme(s("x")));
    has(
        &err_in(&ctx, &format!("{head}abc: $theme")),
        "$theme.size.tab:",
    );
    // 임포트하지 않으면 유효하지 않다
    ok_in(&ctx, "point: 1\nabc: $theme");
}

#[test]
fn 직접_쓴_단언이_임포트한_단언보다_우선한다() {
    let ctx = files(&[("types.daun", TYPES)]);
    ok_in(
        &ctx,
        "$$:\n  point: str\n  ...(import \"types.daun\" \"$$types\")\npoint: \"p\"",
    );
}

#[test]
fn 임포트_오류() {
    let ctx = files(&[("types.daun", TYPES)]);
    let e = err_in(&ctx, "$$:\n  ...(import \"types.daun\" \"$$none\")");
    has(&e, "있는 블록: $$types");
    has(&err_in(&ctx, "$$:\n  ...(import \"types.daun\")"), "사용법");
    has(
        &err_in(&ctx, "a: (import \"types.daun\" \"$$types\")"),
        "값이 아닙니다",
    );
}

#[test]
fn 임포트한_문서는_그_파일의_단언으로_검사한다() {
    let ctx = files(&[(
        "lib.daun",
        "a: 1\nb: \"s\"\n_f: (fn [x] x)\n$$:\n  b: int\n  _f: fn(int) -> int",
    )]);
    let e = err_in(&ctx, "_l: (import \"lib.daun\")\nx: @_l.a");
    assert_eq!(e.file.as_deref(), Some("lib.daun"));
    has(
        &err_in(&ctx, "_l: (import \"lib.daun\")\nx: (@_l._f \"s\")"),
        "1번째 인자",
    );
}

#[test]
fn 임포트_목록에_타입_파일도_들어간다() {
    let ctx = files(&[("types.daun", TYPES)]);
    let src = "$$:\n  ...(import \"types.daun\" \"$$types\")";
    assert_eq!(
        ctx.imports(Some("main.daun"), &self::src(src)).unwrap(),
        ["types.daun"]
    );
}

// ── 조건, 반복 ───────────────────────────────────────────────

#[test]
fn 조건과_반복으로_만든_단언() {
    let src = r#"
units: { orc: { hp: 1 }, elf: { hp: "x" } }
$$:
  ...(merge (for id in (keys @units) { (fmt "units.{}.hp" id): int }))
"#;
    has(&err(src), "units.elf.hp:");
    ok(&src.replace("in (keys @units)", "in (keys @units) where (!= id \"elf\")"));
    let mut ctx = Context::new();
    let src = "a: 1\nb: 1\nm: {}\n$$:\n  ...(when $strict { a: str })\n  b: (if $strict str int)\n  m: { k: (when $strict int) }";
    ctx.set_param("strict", false);
    ok_in(&ctx, src);
    ctx.set_param("strict", true);
    has(&err_in(&ctx, src), "a:");
}

#[test]
fn 조건을_계산할_때도_조건_없는_함수_단언은_유효하다() {
    let ctx = host();
    let src = "a: 1\n$$:\n  ...(when (== (count \"x\") 1) { a: int })\n  count: fn(int) -> int";
    has(&err_in(&ctx, src), "count:");
}

#[test]
fn 명세의_예시() {
    let mut ctx = Context::new();
    ctx.set_param(
        "theme",
        map(&[
            (
                "size",
                map(&[("tab", Value::Int(8)), ("bar", Value::Int(1))]),
            ),
            ("color", s("red")),
        ]),
    );
    ctx.register("oklch", |_| Ok(Value::Str("#fff".into())));
    for (name, chapter) in [("SPEC.md", "## 10."), ("README.md", "## 스키마 단언")] {
        let text =
            std::fs::read_to_string(format!("{}/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let from = text.find(chapter).unwrap();
        let end = text[from + 3..]
            .find("\n## ")
            .map_or(text.len(), |i| from + 3 + i);
        let mut n = 0;
        for block in text[from..end].split("```daun\n").skip(1) {
            let src = block.split("```").next().unwrap();
            if !src.contains("(import") {
                ok_in(&ctx, src);
                n += 1;
            }
        }
        assert!(n > 0, "{name} 에서 예시를 찾지 못했다");
    }
}

// ── 이름 붙인 타입 ($$let) ───────────────────────────────────

#[test]
fn 이름_붙인_타입으로_단언한다() {
    let types =
        "$$let:\n  # 크기\n  Size: int | \"fill\"\n  Box: { w: Size, h?: Size, kids?: [Box] }\n";
    ok(&format!(
        "{types}b: {{ w: 1, kids: [{{ w: \"fill\", h: 2 }}] }}\n$$:\n  b: Box"
    ));
    let e = err(&format!(
        "{types}b: {{ w: 1, kids: [{{ w: \"wide\" }}] }}\n$$:\n  b: Box"
    ));
    has(
        &e,
        "b.kids.0.w: 단언은 int | \"fill\" 인데 값은 str \"wide\"",
    );
    // $$let 은 결과에 나가지 않고 단언 대상도 아니다
    assert_eq!(ok(&format!("{types}Size: \"x\"")), map(&[("Size", s("x"))]));
    // match 의 패턴에도 쓴다
    let v = ok(&format!("{types}a: (match \"fill\" Size -> 1 else -> 2)"));
    assert_eq!(v.get("a"), Some(&Value::Int(1)));
}

#[test]
fn 다른_파일의_타입을_임포트한다() {
    let ctx = files(&[
        ("t.daun", "$$let:\n  Size: int | \"fill\"\n  Pair: [Size]\n"),
        (
            "u.daun",
            "$$let:\n  ...(import \"t.daun\" \"$$let\")\n$$ui:\n  w: Size\n",
        ),
    ]);
    let head = "$$let:\n  ...(import \"t.daun\" \"$$let\")\n";
    ok_in(&ctx, &format!("{head}a: [1, \"fill\"]\n$$:\n  a: Pair"));
    has(
        &err_in(&ctx, &format!("{head}a: [true]\n$$:\n  a: Pair")),
        "a.0:",
    );
    // 임포트한 블록 안의 이름은 그 블록을 쓴 파일 기준으로 찾는다
    let ui = "$$:\n  ...(import \"u.daun\" \"$$ui\")\n";
    ok_in(&ctx, &format!("{ui}w: \"fill\""));
    has(&err_in(&ctx, &format!("{ui}w: 1.5")), "w:");
}

#[test]
fn 잘못_쓴_타입_이름은_오류다() {
    has(&err("a: 1\n$$:\n  a: Nope"), "타입 'Nope' 이 없습니다");
    has(&err("$$let:\n  size: int"), "$$let 에는");
    has(&err("$$let:\n  A?: int"), "? 를 붙이지 않습니다");
    has(&err("$$let:\n  $a: int"), "$$let 에는");
    has(
        &err("$$let:\n  A: B\n  B: A\na: 1\n$$:\n  a: A"),
        "자기 자신을 가리킵니다",
    );
    has(
        &err("$$let:\n  F: fn(int) -> int\na: 1\n$$:\n  a: F"),
        "함수 타입",
    );
    has(
        &err("$$:\n  ...(import \"t.daun\" \"$$let\")"),
        "$$let 블록 안에서만",
    );
    has(
        &err("$$let:\n  ...(import \"t.daun\" \"$$t\")"),
        "다른 $$let 만",
    );
    has(
        &err("$$let:\n  A: int\n--- b\n$$let:\n  B: int"),
        "이미 있습니다",
    );
}

// ── 파일 머리 ────────────────────────────────────────────────

#[test]
fn 원본과_패치는_머리_줄로_구분한다() {
    let e = Context::new().eval_one("a: 1").unwrap_err();
    has(&e, "첫 줄에 파일 머리");
    let e = Context::new().eval_one(&patch_src("a: 1")).unwrap_err();
    has(&e, "패치 파일입니다");
    let e = Context::new()
        .eval_patched(("b", &src("a: 1")), &[("p", &src("a: 2"))])
        .unwrap_err();
    has(&e, "patch 를 붙입니다");
    assert_eq!(e.file.as_deref(), Some("p"));
    let ctx = files(&[]);
    let mut ctx = ctx;
    ctx.set_loader(|_| Ok("a: 1".into()));
    let e = ctx
        .eval_named("main.daun", &src("x: (import \"t.daun\")"))
        .unwrap_err();
    has(&e, "첫 줄에 파일 머리");
    assert_eq!(e.file.as_deref(), Some("t.daun"));
}
