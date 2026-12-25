//! 내장 이름의 쓰는 법과 설명 (`SPEC.md` 2, 4장)

pub struct Builtin {
    pub name: &'static str,
    pub usage: &'static str,
    pub about: &'static str,
    /// 특수 형식인지 (함수가 아님)
    pub form: bool,
}

const fn f(name: &'static str, usage: &'static str, about: &'static str) -> Builtin {
    Builtin {
        name,
        usage,
        about,
        form: false,
    }
}
const fn form(name: &'static str, usage: &'static str, about: &'static str) -> Builtin {
    Builtin {
        name,
        usage,
        about,
        form: true,
    }
}

pub const BUILTINS: &[Builtin] = &[
    form("match", "(match 값\n  \"a\" | \"b\" -> 식\n  null -> !\n  else -> 식)", "위에서부터 처음 맞는 갈래만 평가합니다. 패턴은 `$$` 의 타입과 같게 씁니다. `!` 는 그 키나 항목을 없앱니다."),
    f("map", "(map 함수 리스트)", "항목마다 함수를 부른 결과의 리스트입니다. `(map (fn [u] u.name) @units)`"),
    f("filter", "(filter 함수 리스트)", "함수가 참을 준 항목만 남깁니다."),
    f("fold", "(fold 함수 처음값 리스트)", "앞에서부터 하나로 모읍니다. 함수는 지금까지의 결과와 항목을 받습니다. `(fold + 0 @xs)`"),
    f("flatmap", "(flatmap 함수 리스트)", "함수가 준 리스트들을 이어 붙입니다."),
    form(
        "if",
        "(if 조건 참 거짓)",
        "고른 쪽만 평가합니다. 조건은 bool 이어야 합니다.",
    ),
    form(
        "when",
        "(when 조건 값)",
        "조건이 거짓이면 그 키나 항목이 사라집니다.",
    ),
    form(
        "let",
        "(let [a 1  b (calc a * 2)] 본문)",
        "지역 변수를 묶습니다. 뒤 바인딩이 앞을 볼 수 있습니다.",
    ),
    form(
        "for",
        "(for x in 리스트 본문)\n(for x in 리스트 where 조건 본문)",
        "리스트를 만듭니다.",
    ),
    form(
        "default",
        "(default $이름 값)",
        "플레이스홀더가 없을 때 쓸 기본값입니다.",
    ),
    form(
        "fn",
        "(fn [a b] 본문)",
        "함수 값을 만듭니다. 비공개 키나 `let` 에 묶어 씁니다.",
    ),
    form(
        "import",
        "(import \"경로\")\n(import \"경로\" \"레이블\")",
        "다른 파일의 문서를 가져옵니다.",
    ),
    form("calc", "(calc a + b * 2)", "중위식으로 계산합니다."),
    form(
        "int",
        "(int 식)",
        "중위식을 계산해 0 방향으로 버린 정수를 줍니다.",
    ),
    form("float", "(float 식)", "중위식을 계산해 실수로 바꿉니다."),
    form("bool", "(bool 식)", "중위식의 결과가 bool 이어야 합니다."),
    form("str", "(str 식)", "중위식을 계산해 문자열로 바꿉니다."),
    f(
        "get",
        "(get 값 키 …)",
        "경로로 값을 꺼냅니다. `(get @units id \"hp\")`",
    ),
    f(
        "merge",
        "(merge 맵 …)\n(merge [맵 …])",
        "맵을 합칩니다. 뒤의 맵이 우선합니다.",
    ),
    f(
        "fmt",
        "(fmt \"HP {}/{}\" a b)",
        "`{}` 자리에 값을 순서대로 넣습니다.",
    ),
    f(
        "concat",
        "(concat a b …)",
        "문자열이나 리스트를 이어 붙입니다.",
    ),
    f("len", "(len 값)", "길이를 정수로 줍니다."),
    f("keys", "(keys 맵)", "키의 리스트입니다."),
    f("range", "(range a b)", "a 이상 b 미만의 정수 리스트입니다."),
    f("div", "(div a b)", "내림 나눗셈입니다. 정수를 줍니다."),
    f(
        "mod",
        "(mod a b)",
        "내림 나머지입니다. 부호는 b 를 따릅니다.",
    ),
    f("floor", "(floor x)", "내린 정수입니다."),
    f("ceil", "(ceil x)", "올린 정수입니다."),
    f("round", "(round x)", "반올림한 정수입니다."),
    f("min", "(min a b …)", "가장 작은 값입니다."),
    f("max", "(max a b …)", "가장 큰 값입니다."),
    f("abs", "(abs x)", "절댓값입니다."),
    form("and", "(and a b …)", "모두 참이면 참입니다."),
    form("or", "(or a b …)", "하나라도 참이면 참입니다."),
    f("not", "(not a)", "참과 거짓을 뒤집습니다."),
];

pub fn builtin(name: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|b| b.name == name)
}
