//! 오류를 모두 모으는 검사 (`Context::check`)

use daun::{Context, Value};

/// 원본 파일 머리 줄을 붙인다
fn src(s: &str) -> String {
    format!("#!DaUN {}\n{s}", daun::SPEC_VERSION)
}

fn errors(s: &str) -> Vec<(usize, usize)> {
    let mut all: Vec<_> = Context::new()
        .check("a.daun", &src(s))
        .errors
        .iter()
        .map(|e| (e.line - 1, e.column))
        .collect();
    all.sort();
    all
}

#[test]
fn 한_곳의_오류가_다른_곳을_가리지_않는다() {
    assert_eq!(
        errors("a: @x\nb: { c: @y, d: 1 }\ne: [{ f: (div 1 0) }]"),
        [(1, 4), (2, 9), (3, 17)]
    );
    // 참조로 여러 번 만나도 한 번만 알린다
    assert_eq!(errors("a: @x\nb: @a\nc: @b"), [(1, 4)]);
    assert_eq!(errors("a: 1\nb: @\nc: $"), [(2, 4), (3, 5)]);
}

#[test]
fn 앱이_넣는_값은_오류가_아니다() {
    let src = "a: $theme.color.x\nb: (oklch 1 $c)\nc: (calc @a + 1)\nd: { ...$x, y: @.z }\ne: (if $m @a @b)\nf: @d.q\ng: (when $m 1)";
    assert_eq!(errors(src), []);
}

#[test]
fn 모르는_값_옆의_오류도_찾는다() {
    assert_eq!(errors("a: [$x, @no]"), [(1, 9)]);
    assert_eq!(errors("a: [$x, { b: @no }]"), [(1, 14)]);
    assert_eq!(errors("a: (if $x { b: @no } 1)"), [(1, 16)]);
    assert_eq!(errors("a: (oklch $x @no)"), [(1, 14)]);
}

#[test]
fn 단언을_모두_검사한다() {
    let src = "a: 1.5\nb: \"x\"\nm: { t: $x, h: \"s\" }\nc: (mix 1)\n$$:\n  a: int\n  b: int\n  m: { t: int, h: int }\n  mix: fn(str) -> str\n  $x: int";
    assert_eq!(errors(src), [(1, 4), (2, 4), (3, 16), (4, 4)]);
    assert_eq!(
        errors("m: { t: $x, z: $x }\n$$:\n  m: { t: int }"),
        [(1, 16)]
    );
}

#[test]
fn 순환과_긴_계산에서도_끝난다() {
    assert_eq!(errors("a: @b\nb: @a\nc: @no").len(), 2);
    let deep = "(for a in (range 0 5000) (for b in (range 0 5000) (+ a b)))";
    assert_eq!(errors(&format!("x: {deep}")), []);
}

#[test]
fn 계산한_값을_알려준다() {
    let src = &src("a: 2\nb: (calc @a * 3)\nc: { d: [@a, 1] }\n_f: (fn [x] x)");
    let v = Context::new().check("a.daun", src).values;
    let at = |s: &str| {
        let i = src.find(s).unwrap();
        v.iter().find(|(p, _)| p.start == i).map(|(_, v)| v.clone())
    };
    assert_eq!(at("(calc"), Some(Value::Float(6.0)));
    assert_eq!(
        at("[@a"),
        Some(Value::List(vec![Value::Int(2), Value::Int(1)]))
    );
    assert_eq!(at("(fn"), None);
}
