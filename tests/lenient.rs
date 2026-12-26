//! 오류가 있어도 끝까지 읽기 (`parse_lenient`)

use daun::ast::{Entry, Key, NodeKind};

/// 원본 파일 머리 줄을 붙인다
fn src(s: &str) -> String {
    format!("#!DaUN {}\n{s}", daun::SPEC_VERSION)
}

/// 첫 문서의 최상위 키들
fn keys(text: &str) -> Vec<String> {
    let (docs, _) = daun::parse_lenient(&src(text));
    let NodeKind::Map(entries) = &docs[0].body.kind else {
        panic!("맵이 아님: {:?}", docs[0].body)
    };
    entries
        .iter()
        .filter_map(|e| match e {
            Entry::Pair {
                key: Key::Name(k, _),
                ..
            } => Some(k.clone()),
            _ => None,
        })
        .collect()
}
fn errors(text: &str) -> Vec<(usize, usize)> {
    daun::parse_lenient(&src(text))
        .1
        .iter()
        .map(|e| (e.line - 1, e.column))
        .collect()
}

#[test]
fn 읽지_못한_항목이_있어도_다른_키는_읽는다() {
    for bad in [
        "b:",
        "b: @",
        "b: $theme.",
        "b: top 1",
        "b: (calc 1 + )",
        "b: (calc (1 2) 3)",
        "b: (let [x 1] (calc x + ",
        "b: { x: 1, y",
        "b: [1, 2",
        "b: [1 )",
        "b: { x: (get }",
        "b: \"안 닫음",
        "b: \"\"\"안 닫음\nd: 2\"\"\" 3",
        "b:\n  x: 1\n    y: 2",
        "b:\n  - 1\n  y: 2",
        "b: 1\n  y: 2",
        "b: 1 2",
        "b: 가나다",
        "b: }",
        "b\nb: 1",
    ] {
        let src = format!("a: 1\n{bad}\nc: 3\n");
        assert_eq!(keys(&src), ["a", "b", "c"], "{src}");
        assert!(!errors(&src).is_empty(), "{src}");
    }
}

#[test]
fn 오류를_자리마다_하나씩_모은다() {
    assert_eq!(errors("a: 1\nb: @\nc: 3\nd: [1, $]\n"), [(2, 4), (4, 9)]);
    assert_eq!(errors("a: 1"), []);
}

#[test]
fn 스키마_블록의_오류는_그_항목에만_미친다() {
    let src = "$$:\n  a: in\n  b:\n  c: { x: }\n  d: int |\n  e: int\n  ?\n  f: str\nz: 1\n";
    let (docs, errs) = daun::parse_lenient(&self::src(src));
    let text = format!("{:?}", docs[0].schemas[0].entries);
    for k in ["\"a\"", "\"c\"", "\"d\"", "\"e\"", "\"f\""] {
        assert!(text.contains(k), "{k} 가 없음: {text}");
    }
    assert_eq!(errs.len(), 5, "{errs:?}");
    assert_eq!(keys(src), ["z"]);
}

#[test]
fn 어떤_입력에서도_멈추거나_패닉하지_않는다() {
    let base = std::fs::read_to_string(format!(
        "{}/examples/units.daun",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
        + "m: (match @q \"a\" | 3 -> { k: 1 } null -> ! [int] -> (fold + 0 [1]) else -> (map abs @q))\n$$t:\n  units.orc: { hp: int, ... }\n  _f: fn(int; str, ...[int]) -> int | !\n  ...(merge (for x in [1] where true { (fmt \"{}\" x): [int]? }))\n--- 둘\n--- b\nx: \"\"\"y\"\"\"\n";
    // 모든 자리에서 자르고, 한 글자를 빼고, 구조 글자를 끼워 넣는다
    let mut inputs = Vec::new();
    for (i, c) in base.char_indices() {
        let (head, tail) = base.split_at(i);
        inputs.push(head.to_string());
        inputs.push(format!("{head}{}", &tail[c.len_utf8()..]));
        for x in [
            "(", ")", "{", "}", "[", "]", "\"", ":", "\n", "\t", ".", "$$", "@", "가", "- ",
        ] {
            inputs.push(format!("{head}{x}{tail}"));
        }
    }
    // 멈추면 그 입력을 알 수 있게 다른 스레드에서 읽는다
    let (tx, rx) = std::sync::mpsc::channel();
    let all = inputs.clone();
    std::thread::spawn(move || {
        for src in all {
            daun::parse_lenient(&src);
            if tx.send(()).is_err() {
                return;
            }
        }
    });
    for src in &inputs {
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .unwrap_or_else(|e| panic!("{e}:\n{src}"));
    }
}
