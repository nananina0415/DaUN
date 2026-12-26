//! 에디터 기능. 원문의 `|` 가 커서 자리다.

use daun_lsp::Ide;
use lsp_types::{Location, Position};

/// 첫 파일의 `|` 에 커서를 두고 파일들을 연다
/// 머리 줄이 없는 원문에는 원본 파일 머리 줄을 붙인다. 위치는 모두 그 줄을 빼고 센다.
fn with_header(src: &str) -> String {
    if src.starts_with("#!DaUN") {
        src.to_string()
    } else {
        format!("{}{src}", head())
    }
}
fn head() -> String {
    format!("#!DaUN {}\n", daun::SPEC_VERSION)
}

fn open(files: &[(&str, &str)]) -> (Ide, String, usize) {
    let ide = Ide::default();
    let first = with_header(files[0].1);
    let at = first.find('|').unwrap_or(0);
    for (i, (path, src)) in files.iter().enumerate() {
        let src = if i == 0 {
            first.replacen('|', "", 1)
        } else {
            with_header(src)
        };
        ide.store.borrow_mut().open(path, src);
    }
    (ide, files[0].0.to_string(), at)
}

fn complete_in(files: &[(&str, &str)]) -> Vec<String> {
    let (ide, path, at) = open(files);
    ide.complete(&path, at)
        .into_iter()
        .map(|i| i.label)
        .collect()
}
fn complete(src: &str) -> Vec<String> {
    complete_in(&[("/a.daun", src)])
}

/// 커서 자리의 첫 완성을 적용한 원문
fn applied(src: &str, label: &str) -> String {
    let (ide, path, at) = open(&[("/a.daun", src)]);
    let item = ide
        .complete(&path, at)
        .into_iter()
        .find(|i| i.label == label);
    let Some(lsp_types::CompletionTextEdit::Edit(e)) = item.and_then(|i| i.text_edit) else {
        panic!("{label} 이 없음")
    };
    let src = with_header(src).replacen('|', "", 1);
    let pos = |p: Position| -> usize {
        let lines: usize = src
            .split_inclusive('\n')
            .take(p.line as usize)
            .map(str::len)
            .sum();
        lines + p.character as usize
    };
    let out = format!(
        "{}{}{}",
        &src[..pos(e.range.start)],
        e.new_text,
        &src[pos(e.range.end)..]
    );
    out.strip_prefix(&head()).unwrap_or(&out).to_string()
}

fn show(all: Vec<Location>) -> Vec<String> {
    let mut out: Vec<String> = all
        .iter()
        .map(|l| {
            let p = l.range.start;
            // 파일 처음(0:0)은 그대로 둔다
            let line = p.line.saturating_sub(1);
            format!("{}:{}:{}", l.uri.path().as_str(), line, p.character)
        })
        .collect();
    out.sort();
    out
}
fn def(files: &[(&str, &str)]) -> Vec<String> {
    let (ide, path, at) = open(files);
    show(ide.definition(&path, at))
}
fn type_def(files: &[(&str, &str)]) -> Vec<String> {
    let (ide, path, at) = open(files);
    show(ide.type_definition(&path, at))
}
fn refs(files: &[(&str, &str)]) -> Vec<String> {
    let (ide, path, at) = open(files);
    show(ide.references(&path, at, true))
}
fn hover(src: &str) -> String {
    let (ide, path, at) = open(&[("/a.daun", src)]);
    ide.hover(&path, at).map_or(String::new(), |h| h.0)
}
fn errors(files: &[(&str, &str)]) -> Vec<(u32, u32, u32, String)> {
    let (ide, path, _) = open(files);
    ide.diagnostics(&path)
        .into_iter()
        .map(|d| {
            (
                d.range.start.line.saturating_sub(1),
                d.range.start.character,
                d.range.end.character,
                d.message,
            )
        })
        .collect()
}

const THEME: &str =
    "$$t:\n  $theme: { size: { tab: int, gap?: int }, color: map }\n  $theme.font.mono: str\n";

#[test]
fn 플레이스홀더의_필드를_완성한다() {
    let own =
        "a: $theme.|\n$$:\n  $theme: { size: { tab: int }, color: map }\n  $theme.font.mono: str\n";
    assert_eq!(complete(own), ["size", "color", "font"]);
    let user = |s: &str| complete_in(&[("/x/a.daun", s), ("/x/t.daun", THEME)]);
    let imp = "\n$$: { ...(import \"t.daun\" \"$$t\") }";
    let labels = user(&format!("a: $theme.size.|{imp}"));
    assert_eq!(labels, ["tab", "gap"]);
    assert_eq!(user(&format!("a: [1, $theme.font.m|]{imp}")), ["mono"]);
    assert_eq!(
        user(&format!("a: $|\nb: $props.x{imp}")),
        ["theme", "props"]
    );
    assert_eq!(
        user(&format!("_t: $theme.size\na: @_t.|{imp}")),
        ["tab", "gap"]
    );
}

#[test]
fn 참조의_키와_레이블을_완성한다() {
    let src = |a: &str| {
        format!("--- one\nbase: {{ hp: 1, \"new-tab\": 2 }}\nmore: {{ ...@base, mp: 3 }}\nx: {a}\n--- two\ny: 1\n")
    };
    assert_eq!(complete(&src("@|")), ["base", "more"]);
    assert_eq!(complete(&src("@more.|")), ["mp", "hp", "\"new-tab\""]);
    assert_eq!(complete(&src("{ b: 1, c: @.| }")), ["b"]);
    assert_eq!(complete(&src("(calc @base.h| + 1)")), ["hp", "\"new-tab\""]);
    assert_eq!(complete(&src("@@|")), ["one", "two"]);
    assert_eq!(complete(&src("@@two.|")), ["y"]);
    assert_eq!(complete(&src("(let [u @base] u.|)")), ["hp", "\"new-tab\""]);
    assert_eq!(
        complete(&src("(for u in [@base] u.|)")),
        ["hp", "\"new-tab\""]
    );
    assert_eq!(complete(&src("(get @base \"|\")")), ["hp", "new-tab"]);
    assert_eq!(applied("a: 1\nbcd: @|", "a"), "a: 1\nbcd: @a");
}

#[test]
fn 단언된_키와_값을_완성한다() {
    let schema = "\n$$:\n  bar: { axis: \"row\" | \"column\", gap?: int, on: bool }\n  bars: [{ axis: \"x\" }]\n";
    let c = |s: &str| complete(&format!("{s}{schema}"));
    assert_eq!(c("bar: { gap: 1, | }"), ["axis", "on"]);
    assert_eq!(c("bar:\n  gap: 1\n  |"), ["axis", "on"]);
    assert_eq!(c("bar:\n  |"), ["axis", "on", "gap"]);
    assert_eq!(c("bar:\n  a|\n  gap: 1"), ["axis", "on"]);
    assert_eq!(c("|"), ["bar", "bars"]);
    assert_eq!(c("bar: { axis: \"|\" }"), ["\"row\"", "\"column\""]);
    assert_eq!(c("bar: { axis: \"r|"), ["\"row\"", "\"column\""]);
    assert_eq!(
        c("bar: { axis: (if true \"|\" \"row\") }"),
        ["\"row\"", "\"column\""]
    );
    assert_eq!(c("bar:\n  axis: |")[..2], ["\"row\"", "\"column\""]);
    assert_eq!(c("bars:\n  - |"), ["axis"]);
    assert_eq!(c("bars:\n  - axis: \"|\""), ["\"x\""]);
    let edit = |s: &str, l: &str| applied(&format!("{s}{schema}"), l).replace(schema, "");
    assert_eq!(edit("bar: { ax| }", "axis"), "bar: { axis:  }");
    assert_eq!(edit("bar: { a|: 1 }", "axis"), "bar: { axis: 1 }");
    assert_eq!(
        edit("bar: { axis: \"r|\" }", "\"row\""),
        "bar: { axis: \"row\" }"
    );
    assert_eq!(
        edit("bar: { axis: r| }", "\"row\""),
        "bar: { axis: \"row\" }"
    );
    // 비교하는 상대의 타입
    let m = "a: (if (calc $m == \"|\") 1 2)\n$$: { $m: \"on\" | \"off\" }";
    assert_eq!(complete(m), ["\"on\"", "\"off\""]);
}

#[test]
fn 함수와_변수를_완성한다() {
    let src = "a: (|)\nb: (oklch 1)\n$$: { mix: fn(str) -> str, _f: fn(int) -> int }";
    let all = complete(src);
    assert_eq!(all[..2], ["mix", "oklch"]);
    assert!(all.contains(&"if".into()) && all.contains(&"merge".into()));
    let all = complete("a: (let [x 1 y 2] (calc x + |))");
    assert_eq!(all[..2], ["y", "x"]);
    assert_eq!(complete("a: (let [|"), [""; 0]);
}

#[test]
fn 스키마와_임포트를_완성한다() {
    assert_eq!(complete("a: 1\nb: (mix 1)\n$$:\n  |"), ["a", "b", "mix"]);
    assert_eq!(complete("a: { b: 1 }\n$$:\n  a.|: int"), ["b"]);
    assert!(complete("a: 1\n$$:\n  a: |").contains(&"int".into()));
    assert!(complete("a: 1\n$$:\n  a: { b: i| }").contains(&"int".into()));
    let files = |s| {
        [
            ("/x/a.daun", s),
            ("/x/t.daun", THEME),
            ("/y/z.daun", "--- l\na: 1"),
        ]
    };
    assert_eq!(
        complete_in(&files("t: (import \"|\")")),
        ["t.daun", "../y/z.daun"]
    );
    assert_eq!(
        complete_in(&files("t: (import \"../y/z.daun\" \"|\")")),
        ["l"]
    );
    assert_eq!(
        complete_in(&files("$$:\n  ...(import \"t.daun\" \"|\")")),
        ["$$t"]
    );
    assert_eq!(
        complete_in(&files("$$:\n  ...(import \"t.daun\" \"$$|\")")),
        ["$$t"]
    );
}

#[test]
fn 주석과_글_안에서는_완성하지_않는다() {
    assert_eq!(complete("a: 1 # @|"), [""; 0]);
    assert_eq!(complete("a: \"\"\"\n@|\n\"\"\""), [""; 0]);
}

#[test]
fn 경로의_칸마다_정의로_간다() {
    let src = |s: &str| format!("{s}\nenemy:\n  point: {{ x: 1 }}\n");
    let one = |s: &str| def(&[("/a.daun", &src(s))]);
    assert_eq!(one("a: @ene|my.point.x"), ["/a.daun:1:0"]);
    assert_eq!(one("a: @enemy.po|int.x"), ["/a.daun:2:2"]);
    assert_eq!(one("a: @enemy.point.x|"), ["/a.daun:2:11"]);
    assert_eq!(one("a: (calc @enemy.point.|x)"), ["/a.daun:2:11"]);
    assert_eq!(one("a: { ...@enemy, b: @.poi|nt }"), ["/a.daun:2:2"]);
    assert_eq!(
        def(&[("/a.daun", "--- s\na: @@t|2.b\n--- t2\nb: 1")]),
        ["/a.daun:2:4"]
    );
    assert_eq!(
        def(&[("/a.daun", "a: (let [k 1] (calc k| + 1))")]),
        ["/a.daun:0:9"]
    );
    assert_eq!(
        def(&[("/a.daun", "_f: (fn [x] x)\na: (@_f| 1)")]),
        ["/a.daun:0:0"]
    );
    let t = ("/t.daun", "accent: 1\nc: { d: 2 }");
    assert_eq!(
        def(&[("/a.daun", "_t: (import \"t|.daun\")"), t]),
        ["/t.daun:0:0"]
    );
    assert_eq!(
        def(&[("/a.daun", "_t: (import \"t.daun\")\na: @_t.c.|d"), t]),
        ["/t.daun:1:5"]
    );
}

#[test]
fn 앱이_넣는_값은_단언으로_간다() {
    let imp = "\n$$: { ...(import \"t.daun\" \"$$t\"), mix: fn(int) -> int }";
    let go = |s: &str| def(&[("/a.daun", &format!("{s}{imp}")), ("/t.daun", THEME)]);
    assert_eq!(go("a: $theme.size.t|ab"), ["/t.daun:1:20"]);
    assert_eq!(go("a: $theme.si|ze.tab"), ["/t.daun:1:12"]);
    assert_eq!(go("a: $theme.fo|nt.mono"), ["/t.daun:2:9"]);
    assert_eq!(go("a: $the|me.size"), ["/t.daun:1:3", "/t.daun:2:3"]);
    assert_eq!(go("a: (mi|x 1)"), ["/a.daun:1:34"]);
    assert_eq!(go("a: $th|em"), [""; 0]);
    let src = "m: { p: 1 }\na: @m.p|\n$$: { m: { p: int } }";
    assert_eq!(def(&[("/a.daun", src)]), ["/a.daun:0:5"]);
    assert_eq!(type_def(&[("/a.daun", src)]), ["/a.daun:2:11"]);
    assert_eq!(
        type_def(&[("/a.daun", "m: { p|: 1 }\n$$: { m: { p: int } }")]),
        ["/a.daun:1:11"]
    );
}

#[test]
fn 다른_파일까지_참조를_찾는다() {
    let files = [
        ("/t.daun", "acc|ent: 1\nx: @accent\ny: { accent: 2 }"),
        (
            "/a.daun",
            "_t: (import \"t.daun\")\na: @_t.accent\nb: @_t.y.accent",
        ),
    ];
    assert_eq!(refs(&files), ["/a.daun:1:7", "/t.daun:0:0", "/t.daun:1:4"]);
    let theme = THEME.replacen("tab", "t|ab", 1);
    let user = "a: $theme.size.tab\nb: $theme.size\n$$: { ...(import \"t.daun\" \"$$t\") }";
    let files = [
        ("/t.daun", &theme[..]),
        ("/a.daun", user),
        ("/b.daun", user),
    ];
    assert_eq!(
        refs(&files),
        ["/a.daun:0:15", "/b.daun:0:15", "/t.daun:1:20"]
    );
    // 단언이 없으면 같은 파일의 같은 이름
    let files = [
        ("/a.daun", "a: $p.x|\nb: $p.x.y\nc: $p.y"),
        ("/b.daun", "a: $p.x"),
    ];
    assert_eq!(refs(&files), ["/a.daun:0:6", "/a.daun:1:6"]);
    let bound = "a: (for u| in [1] (calc u + 1))\nb: (for u in [1] u)";
    assert_eq!(refs(&[("/a.daun", bound)]), ["/a.daun:0:23", "/a.daun:0:8"]);
}

#[test]
fn 타입과_값과_설명을_보여준다() {
    let src = "# 기본 체력\nhp: 10 # 정수\na: (int @h|p * 2)\n$$: { hp: int }";
    let h = hover(src);
    assert!(
        h.contains("hp: int = 10") && h.contains("기본 체력") && h.contains("정수"),
        "{h}"
    );
    let h = hover("hp: 10\na|: (int @hp * 2)");
    assert!(h.contains("a: int = 20"), "{h}");
    let h = hover("a: $m.x|\n$$: { $m: { x: \"on\" | \"off\" } }");
    assert!(h.contains("x: \"on\" | \"off\""), "{h}");
    assert!(hover("a: (mer|ge {} {})").contains("(merge 맵 …)"));
    assert!(hover("a: (mi|x 1)\n$$: { mix: fn(int) -> str }").contains("mix: fn(int) -> str"));
    assert!(hover("a: $t|h").contains("앱이 넣는 값"));
    assert_eq!(hover("a: |1"), "");
}

#[test]
fn 블록으로_쓴_타입을_들여쓰기를_맞춰_보여준다() {
    let h = hover("a: $|t\n$$:\n  $t:\n    # 색\n    x:\n      y: int\n    z: str\n");
    assert!(
        h.contains("$t:\n  # 색\n  x:\n    y: int\n  z: str\n```"),
        "{h}"
    );
}

#[test]
fn 직접_쓴_키에_단언의_설명을_보여준다() {
    let h = hover(
        "m: { ax|is: \"row\" }\n$$:\n  m:\n    # 놓는 방향\n    axis?: \"row\" | \"column\"\n",
    );
    assert!(h.contains("놓는 방향"), "{h}");
}

#[test]
fn 오류를_그_자리에_보인다() {
    let e = errors(&[("/a.daun", "가: 1")]);
    assert_eq!(e.len(), 1, "{e:?}");
    let e = errors(&[(
        "/a.daun",
        "a: 1\nb: (calc @x.y + 1)\nc: $theme.z\nd: @no\n$$: { a: str }",
    )]);
    let at: Vec<_> = e.iter().map(|x| (x.0, x.1, x.2)).collect();
    assert!(
        at.contains(&(1, 9, 13)) && at.contains(&(3, 3, 6)) && at.contains(&(0, 3, 4)),
        "{e:?}"
    );
    assert_eq!(at.len(), 3, "{e:?}");
}

#[test]
fn 임포트한_파일의_오류는_임포트한_자리에_보인다() {
    let e = errors(&[
        ("/x/a.daun", "a: 1\n_t: (import \"t.daun\")"),
        ("/x/t.daun", "a: @"),
    ]);
    assert_eq!((e[0].0, e[0].1), (1, 4));
    // 다른 파일의 자리는 머리 줄까지 센 줄로 보인다
    assert!(e[0].3.starts_with("t.daun:2:"), "{e:?}");
    let e = errors(&[("/x/a.daun", "a: (import \"no.daun\")")]);
    assert_eq!((e[0].0, e[0].1, e[0].2), (0, 3, 21), "{e:?}");
}

#[test]
fn 패치_파일은_문법만_검사한다() {
    let patch = &format!(
        "#!DaUN {} patch\nfont:\n  size: (calc self + 2)\n  !ligatures\n+new: 1\n",
        daun::SPEC_VERSION
    );
    assert_eq!(errors(&[("/p.daun", patch)]), []);
    let (ide, path, _) = open(&[("/p.daun", patch)]);
    let broken = patch.replace("+ 2)", "+ ");
    ide.store.borrow_mut().open(&path, broken);
    assert_eq!(ide.diagnostics(&path).len(), 1);
}

#[test]
fn 문서_개요를_만든다() {
    let (ide, path, _) = open(&[(
        "/a.daun",
        "--- s\na: { b: 1 }\n$$t:\n  a: map\n--- u\nc: [1]\n",
    )]);
    let s = ide.symbols(&path);
    let names: Vec<_> = s.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, ["s", "u"]);
    let inner = s[0].children.as_ref().unwrap();
    assert_eq!(inner[0].children.as_ref().unwrap()[0].name, "b");
    assert_eq!(inner[1].name, "$$t");
}

#[test]
fn 쓰다_만_어떤_자리에서도_패닉하지_않는다() {
    let src = include_str!("../../../examples/units.daun").to_string()
        + "m: (match @q \"a\" | 3 -> { k: 1 } null -> ! [int] -> (fold + 0 [1]) else -> (map abs @q))\n$$t:\n  units.orc: { hp: int, ... }\n  $m: \"가\" | [int]\n  _f: fn(int; str, ...[int]) -> int | !\n--- b\n_x: @_x\nq: (merge @q [@r])\nr: { ...@q, ...@r }\n";
    let ends: Vec<usize> = src.char_indices().map(|(i, _)| i).collect();
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(4));
    std::thread::scope(|s| {
        for t in 0..threads {
            let (src, ends) = (&src, &ends);
            s.spawn(move || {
                let ide = Ide::default();
                for (n, &i) in ends.iter().enumerate().skip(t).step_by(threads) {
                    // 자르거나, 가운데에 글자를 끼운다
                    let text = match n / threads % 3 {
                        0 => src[..i].to_string(),
                        1 => format!("{}@{}", &src[..i], &src[i..]),
                        _ => src.clone(),
                    };
                    ide.store.borrow_mut().open("/a.daun", text);
                    ide.complete("/a.daun", i);
                    ide.hover("/a.daun", i);
                    ide.definition("/a.daun", i);
                    ide.symbols("/a.daun");
                    if n % 5 == 0 {
                        ide.diagnostics("/a.daun");
                        ide.references("/a.daun", i, true);
                    }
                }
            });
        }
    });
}

#[test]
fn match_의_갈래를_완성하고_빠진_갈래를_알린다() {
    let schema = "\n$$: { $m: \"on\" | \"off\" | null, _n: bool }\n_n: true";
    let c = |s: &str| complete(&format!("{s}{schema}"));
    assert_eq!(
        c("a: (match $m |)")[..4],
        ["\"on\"", "\"off\"", "null", "else"]
    );
    assert_eq!(
        c("a: (match $m \"on\" -> 1 |)")[..3],
        ["\"off\"", "null", "else"]
    );
    assert_eq!(
        c("a: (match $m\n  \"on\" -> 1\n  |\n  else -> 2)")[..2],
        ["\"off\"", "null"]
    );
    assert_eq!(c("a: (match $m \"|\" -> 1)"), ["\"on\"", "\"off\""]);
    assert_eq!(c("a: (match @_n |)")[..2], ["true", "false"]);
    assert_eq!(
        applied(&format!("a: (match $m o|){schema}"), "\"on\""),
        format!("a: (match $m \"on\" -> ){schema}")
    );
    // 갈래의 값 자리에는 그 자리의 타입이 온다
    assert_eq!(
        complete("a: (match 1 else -> \"|\")\n$$: { a: \"x\" | \"y\" }"),
        ["\"x\"", "\"y\""]
    );

    let e = |s: &str| errors(&[("/a.daun", &format!("|{s}{schema}"))]);
    let one = e("a: (match $m \"on\" -> 1)");
    assert_eq!(
        one,
        [(0, 4, 9, "빠진 갈래가 있습니다: \"off\", null".to_string())]
    );
    assert_eq!(e("a: (match $m str -> 1 null -> 2)"), []);
    assert_eq!(e("a: (match $m \"on\" -> 1 else -> 2)"), []);
    assert_eq!(e("a: (match $other 1 -> 1)"), []);
    assert!(hover("a: (ma|tch 1 else -> 1)").contains("else -> 식"));
}

#[test]
fn 함수_도구에_넘긴_함수의_인자를_안다() {
    let c = |s: &str| complete(&format!("u: [{{ hp: 1, name: \"a\" }}]\nx: {s}"));
    assert_eq!(c("(map (fn [x] x.|) @u)"), ["hp", "name"]);
    assert_eq!(c("(fold (fn [n x] (+ n x.|)) 0 @u)"), ["hp", "name"]);
    assert_eq!(
        c("(map (fn [x] x.|) (filter (fn [x] true) @u))"),
        ["hp", "name"]
    );
    assert_eq!(c("(for y in (map (fn [x] { z: x }) @u) y.|)"), ["z"]);
    assert_eq!(c("(match 1 1 -> @u.0.| else -> 2)"), ["hp", "name"]);
    assert!(c("(map |  @u)").contains(&"abs".into()));
    assert!(hover("a: (map a|bs [1])").contains("(abs x)"));
}

#[test]
fn 모듈은_위쪽_폴더의_daun_폴더에서_찾는다() {
    let root = std::env::temp_dir().join(format!("daun-lsp-module-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("daun")).unwrap();
    std::fs::create_dir_all(root.join("src/ui")).unwrap();
    std::fs::write(
        root.join("daun/app.daun"),
        with_header("$$functions:\n  # 두 배\n  twice: fn(int) -> int\n"),
    )
    .unwrap();
    let file = root.join("src/ui/a.daun").to_string_lossy().into_owned();
    let module = root.join("daun/app.daun").to_string_lossy().into_owned();
    let import = "$$: { ...(import \"@app\" \"$$functions\") }\n";
    let at = |src: &str| {
        let (ide, path, at) = open(&[(&file, src)]);
        (ide, path, at)
    };
    let (ide, path, i) = at(&format!("{import}a: (twi|ce 1)"));
    let h = ide.hover(&path, i).unwrap().0;
    assert!(
        h.contains("twice: fn(int) -> int") && h.contains("두 배"),
        "{h}"
    );
    assert_eq!(show(ide.definition(&path, i)), [format!("{module}:2:2")]);
    let (ide, path, _) = at(&format!("{import}a: (twice \"1\")"));
    let e: Vec<String> = ide
        .diagnostics(&path)
        .into_iter()
        .map(|d| d.message)
        .collect();
    assert!(e.len() == 1 && e[0].contains("fn(int) -> int"), "{e:?}");
    let (ide, path, i) = at("a: (import \"|\")");
    let labels: Vec<String> = ide
        .complete(&path, i)
        .into_iter()
        .map(|c| c.label)
        .collect();
    assert_eq!(
        labels.first().map(String::as_str),
        Some("@app"),
        "{labels:?}"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn 이름_붙인_타입을_따라_완성하고_정의로_간다() {
    // 커서 표시 `|` 가 타입의 `|` 보다 앞에 오도록 $$let 을 뒤에 둔다
    let types = "$$let:\n  # 놓는 방향\n  Axis: \"row\" | \"column\"\n  Box: { axis?: Axis, kids?: [Box] }\n";
    let doc = |s: &str| format!("{s}\n$$:\n  b: Box\n{types}");
    assert_eq!(complete(&doc("b: { | }")), ["axis", "kids"]);
    assert_eq!(complete(&doc("b: { kids: [{ | }] }")), ["axis", "kids"]);
    assert_eq!(
        complete(&doc("b: { axis: \"|\" }")),
        ["\"row\"", "\"column\""]
    );
    let h = hover(&format!("$$:\n  b: {{ axis: Ax|is }}\n{types}"));
    assert!(
        h.contains("Axis: \"row\" | \"column\"") && h.contains("놓는 방향"),
        "{h}"
    );
    // 키의 타입이 이름이면 그 정의와 설명도 보인다
    let h = hover(&doc("b: { ax|is: \"row\" }"));
    assert!(
        h.contains("axis: Axis")
            && h.contains("Axis: \"row\" | \"column\"")
            && h.contains("놓는 방향"),
        "{h}"
    );
    let at = def(&[("/a.daun", &format!("$$:\n  b: B|ox\n{types}"))]);
    assert_eq!(at, ["/a.daun:5:2"]);
    // 다른 파일의 $$let 을 임포트한 이름
    let at = def(&[
        (
            "/x/a.daun",
            "$$let:\n  ...(import \"t.daun\" \"$$let\")\n$$:\n  b: Si|ze",
        ),
        ("/x/t.daun", "$$let:\n  Size: int"),
    ]);
    assert_eq!(at, ["/x/t.daun:1:2"]);
}

#[test]
fn 머리_줄이_없거나_틀리면_알린다() {
    let e = errors(&[("/a.daun", "#!DaUN s9.0\na: 1")]);
    assert!(
        e.len() == 1 && e[0].3.contains("호환되지 않습니다"),
        "{e:?}"
    );
    let (ide, path, _) = open(&[("/a.daun", "a: 1")]);
    ide.store.borrow_mut().open(&path, "a: 1".into());
    let e: Vec<String> = ide
        .diagnostics(&path)
        .into_iter()
        .map(|d| d.message)
        .collect();
    assert!(e.len() == 1 && e[0].contains("첫 줄에 파일 머리"), "{e:?}");
    // 머리 줄에 patch 가 없으면 키 앞 표시는 오류다
    let e = errors(&[("/p.daun", "+new: 1")]);
    assert!(!e.is_empty(), "{e:?}");
}
