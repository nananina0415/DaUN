//! `match` 와 함수 도구 (`map`, `filter`, `fold`, `flatmap`), 이름으로 넘기는 내장 함수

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

/// `x` 의 계산 결과
fn x(text: &str) -> Value {
    let src = &src(text);
    let v = eval_one(src).unwrap_or_else(|e| panic!("{e}\n{src}"));
    v.pointer("x").cloned().unwrap_or(Value::Null)
}
fn same(a: &str, b: &str) {
    assert_eq!(x(&format!("x: {a}")), x(&format!("x: {b}")), "{a}");
}
fn error(text: &str, part: &str) {
    let src = &src(text);
    let e = body(eval_one(src).expect_err(src)).to_string();
    assert!(e.contains(part), "{e}\n{src}");
}

#[test]
fn 처음_맞는_갈래를_쓴다() {
    let m = |v: &str| {
        format!("(match {v} null -> 0 true -> 1 3 -> 2 \"a\" | \"b\" -> 3 int | float -> 4 [int] -> 5 {{ k: str, ... }} -> 6 else -> 7)")
    };
    for (v, r) in [
        ("null", 0),
        ("true", 1),
        ("false", 7),
        ("3", 2),
        ("(+ 1 2)", 2),
        ("-3", 4),
        ("\"b\"", 3),
        ("\"c\"", 7),
        ("[1, 2]", 5),
        ("[\"x\"]", 7),
        ("{ k: \"v\", z: 1 }", 6),
        ("{ k: 1 }", 7),
        ("(when false 1)", 7),
    ] {
        same(&m(v), &r.to_string());
    }
}

#[test]
fn 고른_갈래만_계산한다() {
    same("(match 1 1 -> \"a\" else -> (div 1 0))", "\"a\"");
    // 맵 패턴은 적은 키만 계산한다
    same(
        "(match { k: 1, z: (div 1 0) } { k: int, ... } -> 1 else -> 2)",
        "1",
    );
}

#[test]
fn 느낌표는_키나_항목을_없앤다() {
    let v = eval_one(&src(
        "a: (match 1 1 -> ! else -> 2)\nb: [(match 1 1 -> ! else -> 2), 5]",
    ))
    .unwrap();
    assert_eq!(v.pointer("a"), None);
    assert_eq!(v.pointer("b"), Some(&Value::List(vec![Value::Int(5)])));
}

#[test]
fn 블록_리스트와_여러_줄에서_쓴다() {
    let src = "_open: \"b\"\nx:\n  - (match @_open\n      \"a\" -> { use: \"A\" }\n      \"b\" | \"c\" -> {\n        use: \"B\"\n        props: { n: 1 }\n      }\n      else -> !)\n";
    assert_eq!(x(src), x("x: [{ use: \"B\", props: { n: 1 } }]"));
    // 다른 식 안, 갈래 안의 갈래
    same("(calc (match 1 1 -> 2 else -> 3) * 2)", "4.0");
    same("(match 1 1 -> (match 2 2 -> 5 else -> 6) else -> 7)", "5");
    same("(let [y 1] (match y 1 -> y else -> 0))", "1");
}

#[test]
fn 잘못_쓴_match_를_알려준다() {
    error(
        "x: (match \"z\" \"a\" -> 1 \"b\" -> 2)",
        "맞는 갈래가 없습니다: str \"z\" (갈래: \"a\", \"b\")",
    );
    error("x: (match 1 else -> 1 2 -> 3)", "else 는 마지막");
    error("x: (match 1 1 -> 1 1 -> 3)", "1 갈래가 이미");
    error("x: (match 1 a -> 1)", "따옴표로 감싸세요");
    error("x: (match 1 1 2)", "-> 가 와야");
    error("x: (match 1)", "하나 이상");
    error("x: (match)", "사용법");
    error("x: (match 1 fn(int) -> int -> 1)", "함수 타입은");
    error("x: (match 1 (if true int str) -> 1)", "식을 쓸 수 없습니다");
}

#[test]
fn 스키마에도_숫자와_참거짓을_쓴다() {
    let s = |v: &str| format!("a: {v}\n$$:\n  a: 1 | 2.5 | true | -3");
    for ok in ["1", "2.5", "true", "-3", "1.0"] {
        eval_one(&src(&s(ok))).unwrap();
    }
    error(&s("false"), "1 | 2.5 | true | -3");
    error(&s("2"), "int 2");
}

#[test]
fn 함수_도구로_리스트를_다룬다() {
    let units = "_units: [{ n: \"a\", hp: 3 }, { n: \"b\", hp: 0 }, { n: \"c\", hp: 5 }]\n_alive: (fn [u] (> u.hp 0))\n_name: (fn [u] u.n)\n";
    let f =
        |e: &str, r: &str| assert_eq!(x(&format!("{units}x: {e}")), x(&format!("x: {r}")), "{e}");
    f("(map @_name (filter @_alive @_units))", "[\"a\", \"c\"]");
    f("(for u in @_units where (> u.hp 0) u.n)", "[\"a\", \"c\"]");
    f("(fold (fn [sum u] (+ sum u.hp)) 0 @_units)", "8.0");
    f("(map (fn [u] (when (> u.hp 3) u.n)) @_units)", "[\"c\"]");
    f(
        "(flatmap (fn [u] [u.n, u.hp]) @_units)",
        "[\"a\", 3, \"b\", 0, \"c\", 5]",
    );
    f(
        "(fold (fn [acc x] (fmt \"{}{}\" acc x)) \"\" [1, 2, 3])",
        "\"123\"",
    );
    f("(map @_name [])", "[]");
    f("(fold max 7 [])", "7");
}

#[test]
fn 내장_함수를_이름으로_넘긴다() {
    same("(fold + 0 [1, 2, 3])", "6.0");
    same("(fold * 1 (map int [1.5, 2.5]))", "2.0");
    same("(fold - 10 [1, 2])", "7.0");
    same("(fold max 0 [1, 9, 3])", "9");
    same("(fold and true [true, false])", "false");
    same("(map abs [-1, 2])", "[1.0, 2.0]");
    same("(map str [1, true])", "[\"1\", \"true\"]");
    same("(filter not [true, false])", "[false]");
    same("(flatmap keys [{ a: 1 }, { b: 1 }])", "[\"a\", \"b\"]");
    same("(let [f abs] (f -2))", "2.0");
    // 중위식 안에서도 호출로 읽는다
    same("(calc 1 + (fold + 0 [1, 2]))", "4.0");
    same("(int (fold + 0 [1, 2]))", "3");
    // 지역 이름이 우선하고, 묶음 괄호는 그대로다
    same("(let [abs (fn [x] 7)] (map abs [1]))", "[7]");
    same("(let [fold 5] (calc (fold - 2) * 2))", "6.0");
    same("(let [a 5 b 2] (calc (a - b) * (a + 1)))", "18.0");
    let v = eval_one(&src("_f: floor\nx: (@_f 3)\n$$: { _f: fn(int) -> int }")).unwrap();
    assert_eq!(v.pointer("x"), Some(&Value::Int(3)));
    error(
        "_f: floor\nx: (@_f 1.5)\n$$: { _f: fn(int) -> int }",
        "1번째 인자",
    );
}

#[test]
fn 괄호가_깊어도_금방_읽는다() {
    let deep = format!("(calc {}1{})", "(1 + ".repeat(60), ")".repeat(60));
    same(&deep, "61.0");
}

#[test]
fn 함수_도구를_잘못_쓰면_알려준다() {
    error("x: (map 1 [1])", "첫 인자는 함수");
    error("x: (map abs 1)", "마지막 인자는 리스트");
    error("x: (map abs)", "(map 함수 리스트)");
    error("x: (fold + [1])", "(fold 함수 처음값 리스트)");
    error("x: (filter abs [1])", "true/false 를 돌려줘야");
    error("x: (flatmap abs [1])", "리스트 를 돌려줘야");
    error("x: (map if [1])", "알 수 없는 이름 'if'");
    error("x: max", "따옴표로 감싸세요: \"max\"");
    error("_f: (fn [y] (map @_f [y]))\nx: (@_f 1)", "재귀");
}

#[test]
fn 패치에서도_match_를_쓴다() {
    let v = Context::new()
        .eval_patched(
            (
                "a",
                &src("x: 1\ny: (match @x 1 -> \"one\" else -> \"many\")"),
            ),
            &[(
                "p",
                &format!(
                    "#!DaUN {} patch\nx: (match self 1 -> 2 else -> self)",
                    daun::SPEC_VERSION
                ),
            )],
        )
        .unwrap();
    assert_eq!(v[0].1.pointer("y"), Some(&Value::from("many")));
}

#[test]
fn 검사할_때_모르는_값의_갈래를_모두_본다() {
    let errors = |s: &str| -> Vec<(usize, usize)> {
        let e = Context::new().check("a", &src(s)).errors;
        e.iter().map(|e| (e.line - 1, e.column)).collect()
    };
    assert_eq!(errors("x: (match $m 1 -> 1 else -> 2)"), []);
    assert_eq!(
        errors("x: (match { a: $m } { a: int } -> 1 { a: str } -> 2)"),
        []
    );
    assert_eq!(errors("x: (match $m 1 -> @no else -> 2)"), [(1, 19)]);
    assert_eq!(errors("x: (map (fn [u] u) $m)\ny: (fold + 0 [$a, 1])"), []);
    // 항목이 갈수록 두 배가 되어도 끝난다
    let double = "x: (fold (fn [a b] [...a, ...a]) [1] (range 0 200))\ny: (fold (fn [a b] [a, a]) 1 (range 0 200))\nz: (fold (fn [a b] (fmt \"{}{}\" a a)) \"ab\" (range 0 200))";
    assert_eq!(errors(double), []);
}
