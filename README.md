# DaUN

**DaUN** (Declarative and Universal Notation)은 데이터를 선언적으로 적는 범용 표기법, 그리고 그 Rust 파서·평가기다.

- 들여쓰기 블록과 괄호로 맵·리스트를 적고, 반복되는 나열은 참조와 식으로 줄여 적는다. 식은 절차가 아니라 값을 정하는 표기이고, 같은 입력이면 결과는 항상 같다.
- 결과가 무엇을 뜻하는지는 그것을 읽는 애플리케이션이 정한다. 설정, 스키마와 타입, 쿼리, 표 형태의 데이터, 게임 모딩 데이터처럼 여러 종류의 데이터를 같은 표기로 적을 수 있다.

```daun
#!DaUN s0.5.0
_base: { hp: 100, speed: 1.0 }

units:
  goblin:
    ...@_base                                  # 템플릿 펼치기
    hp: (int @_base.hp * 0.8 * $difficulty)    # 참조, 플레이스홀더, 계산
  orc:
    ...@_base
    hp: 150
    ...(when (bool $hardcore) { regen: 2 })    # 조건부 키

loot: (for id in (keys @units)
        { unit: id, gold: (div (get @units id "hp") 10) })
```

`$difficulty = 1.5`, `$hardcore = false` 로 평가한 결과:

```json
{
  "units": {
    "goblin": { "hp": 120, "speed": 1.0 },
    "orc": { "hp": 150, "speed": 1.0 }
  },
  "loot": [{ "unit": "goblin", "gold": 12 }, { "unit": "orc", "gold": 15 }]
}
```

## 특징

- **따옴표 없는 문자열이 없다.** `position: top` 은 오류다 (`"top"` 으로 써야 한다).
  YAML 처럼 `no` 가 false 로, `#7C5CFF` 가 주석으로, `0755` 가 8진수로 조용히 바뀌는 일이 없다.
- **참조**: 문서 안의 다른 값을 `@a.b` (절대), `@.x` (같은 맵), `@..x` (한 단계 위) 로, 레이블을 붙인 다른 문서의 값을 `@@레이블.a.b` 로 가리킨다.
- **식**: `(함수 인자…)` 형태. 조건 `if` `when` `match`, 반복 `for`, 함수 도구 `map` `filter` `fold`, 지역 변수 `let`, 중위 수식 `(calc a + b * 2)`.
- **계산은 실수**로 하고, 정수는 `(int …)` `(div a b)` `(round x)` 처럼 명시해서 만든다.
- **구조 생성**: `...` 펼치기(템플릿 상속), 조건이 거짓이면 키·항목이 빠지는 `when`, 계산된 키.
- **순수·지연 평가**: 입출력과 상태가 없고, 키 순서와 무관하며, 순환 참조는 경로와 함께 오류로 알려 준다.
- **결과는 평범한 데이터** (null / bool / int / float / str / list / map) 이고, serde 로 구조체에 바로 넣을 수 있다.
- **함수와 임포트**: `(fn [x] …)` 로 함수를 만들어 `(@_f 1)` 로 부르고, `(import "theme.daun")` 로 다른 파일의 문서를 가져온다. 재귀와 순환 임포트는 오류라 평가는 항상 끝난다.
- **패치**: 원본 파일 위에 패치 파일을 겹쳐 일부 값만 고친다. 원본에 없는 키나 모양이 다른 값은 오류로 알려 준다.
- **스키마 단언**: `$$` 블록에 이름이 가져야 할 모양을 적으면, 값이 모양과 다를 때 오류로 알려 준다.
- **파일 머리**: 첫 줄 `#!DaUN s0.5.0` 에 따르는 명세 버전을 적는다. 패치 파일은 `#!DaUN s0.5.0 patch` 다. 명세 버전(`s`)은 구현 버전(`v`)과 따로 매긴다.
- **확장**: 플레이스홀더(`$이름`) 값과 호스트 함수를 애플리케이션이 넣어 준다.

YAML 과 비슷해 보이지만 **YAML 과 호환되지 않는다.** 기존 YAML 파일은 대부분 그대로 읽히지 않는다.

## 문법 한눈에

| 표기 | 뜻 |
|---|---|
| `key: 값`, `- 항목`, `{ a: 1 }`, `[1, 2]` | 맵, 리스트 (블록은 들여쓰기, 괄호 안은 자유. 쉼표는 선택) |
| `"문자열"`, `"""여러 줄"""` | 문자열 (항상 따옴표) |
| `32`, `0.5`, `1e3`, `true`, `null` | 숫자, bool, null |
| `# …` | 주석 |
| `---`, `--- 레이블` | 문서 구분. 레이블을 붙이면 다른 문서에서 `@@레이블` 로 참조할 수 있다 |
| `@a.b.0`, `@.x`, `@..x` | 참조: 절대, 같은 맵, 위 맵 (숫자는 리스트 인덱스, 0부터) |
| `@@레이블.a.b` | 다른 문서 참조 |
| `$name`, `$name.a.b` | 플레이스홀더 (애플리케이션이 넣어 줌)와 그 안의 경로 |
| `_key: 값` | 비공개 키: 참조할 수 있지만 결과에서는 빠짐 |
| `(f a b)` | 함수 호출 |
| `(calc a + b)`, `(int …)`, `(bool …)` | 중위 수식 (`(int …)` 등은 결과를 그 타입으로) |
| `(let [x 1] …)`, `(if c a b)`, `(when c v)`, `(for x in xs …)`, `(default $p v)` | 특수 형식 |
| `(match @a "x" \| "y" -> 1 null -> ! else -> 2)` | 처음 맞는 갈래. 패턴은 `$$` 의 타입과 같고, `!` 는 키·항목을 뺀다 |
| `(map f xs)`, `(filter f xs)`, `(fold + 0 xs)` | 함수로 리스트 다루기. 내장 함수는 이름으로 넘긴다 |
| `(fn [x] …)`, `(@_f 1)` | 함수 정의와 호출 |
| `(import "a.daun")` | 다른 파일의 문서 |
| `...식`, `(식): 값` | 펼치기, 계산된 키 |
| `$$:`, `$$이름:` | 스키마 단언 블록 |

내장 함수: `+ - * /`, `== != < <= > >=`, `and or not`, `div mod floor ceil round min max abs`,
`len range keys get concat merge fmt`, `map filter fold flatmap`.

자세한 규칙은 [SPEC.md](SPEC.md).

## 문서 나누기

한 파일을 `---` 로 여러 문서로 나눌 수 있고, `--- 레이블` 로 이름을 붙이면 다른 문서에서 `@@레이블.경로` 로 참조한다. 레이블이 `_` 로 시작하는 문서는 공유 정의용으로, 결과에서 빠진다.

```daun
--- tokens
color: { bg: { surface: "#111111", hover: "#222222" } }
radius: 8

--- style
_bg: @@tokens.color.bg
default: { background: @_bg.surface, radius: @@tokens.radius }
hover:   { background: @_bg.hover,   radius: @@tokens.radius }
```

`@@` 경로가 길어지면 위의 `_bg` 처럼 **`_` 키로 별칭을 만들어 쓴다.** `_` 키는 참조만 되고 결과에는 나오지 않으며, 별칭은 값을 복사하지 않고 그 위치를 가리킨다.

## 함수, 임포트, 패치

```daun
#!DaUN s0.5.0
# theme.daun
_hue: 220
_shade: (fn [l] (fmt "hsl({} 60% {}%)" @_hue l))
accent: (@_shade 50)
hover: (@_shade 60)
```

```daun
#!DaUN s0.5.0
# bar.daun
_t: (import "theme.daun")
background: @_t.accent
```

패치 파일은 원본 위에 겹쳐 일부만 고친다. 머리 줄에 `patch` 를 붙인다. `_hue` 를 바꾸면 그 값으로 계산한 `accent`, `hover` 도 바뀐다. 키 앞 표시로 새 키(`+`), 교체(`=`), 지우기(`!`)를 하고, `self` 는 덮기 전 값이다. 문서 맨 처음의 `let:` 블록에는 패치에서만 쓰는 지역 변수를 둔다.

```daun
#!DaUN s0.5.0 patch
_hue: 10
hover: "red"
+border: 1
```

규칙은 [SPEC.md](SPEC.md) 8–9장.

## 스키마 단언

`$$` 블록에 이름이 가져야 할 모양을 적어 두면, 그 이름이 쓰였을 때 값이 모양과 맞는지 검사한다. 모양을 반드시 보장하고 싶은 곳에만 쓴다.

```daun
enemy: { point: 3, name: "orc" }
main: { point: 1, score: { max: 100 } }

$$:
  enemy.point: int
  main.point: int
  main.score.max: int
  $theme: { size: { tab: int, ... }, ... }
```

- 대상은 문서 최상위 키, 최상위부터의 경로, 플레이스홀더다. 대상이 없으면 검사하지 않는다.
- `enemy: { point: int }` 는 `enemy` 가 있으면 int 인 `point` 도 있어야 하고 다른 키는 없어야 한다. `enemy.point: int` 는 `point` 가 있을 때만 검사한다.
- 맵 스키마에 `...` 을 넣으면 적지 않은 키도 허용한다.
- `$$let:` 에 `Size: int | "fill"` 처럼 대문자 이름을 붙이면 다른 스키마에서 `Size` 로 쓴다. 자기 안에 다시 쓸 수도 있다.
- `$$types:` 처럼 이름을 붙이면 다른 파일의 `$$` 블록에서 `...(import "types.daun" "$$types")` 로 가져온다.

**대상은 위처럼 하나씩 나열하는 것을 권장한다.** 조건문과 반복문도 쓸 수 있지만, 무엇을 보장하는지 읽기 어려워지고 에디터가 단언을 미리 알지 못할 수 있다.

규칙은 [SPEC.md](SPEC.md) 10장.

## Rust 라이브러리

```toml
[dependencies]
daun = { git = "https://github.com/nananina0415/DaUN" }
```

값으로 평가:

```rust
use daun::Value;

let v = daun::eval_one(r#"#!DaUN s0.5.0
base: { hp: 100 }
goblin: { ...@base, hp: (int @base.hp * 0.8) }
"#).unwrap();

assert_eq!(v.pointer("goblin.hp"), Some(&Value::Int(80)));
```

플레이스홀더와 호스트 함수:

```rust
use daun::{Context, Value};

let mut ctx = Context::new();
ctx.set_param("difficulty", 1.5)
    .register("double", |args| match args {
        [x] => Ok(Value::Float(x.as_f64().ok_or("숫자가 와야 합니다")? * 2.0)),
        _ => Err("인자는 하나입니다".into()),
    });

let v = ctx.eval_one("#!DaUN s0.5.0\nhp: (double (calc 10 * $difficulty))").unwrap();
assert_eq!(v.get("hp"), Some(&Value::Float(30.0)));
```

구조체로 (기본 기능 `serde`):

```rust
#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Position { Top, Bottom }

#[derive(serde::Deserialize)]
struct Bar { height: u32, opacity: f32, position: Position }

let bar: Bar = daun::from_str(r#"#!DaUN s0.5.0
_base: 0.5
height: 32
opacity: (calc @_base + 0.1)
position: "top"
"#).unwrap();

assert_eq!(bar.height, 32);
```

열거형은 문자열(`"top"`)이면 내용 없는 항목, 키 하나짜리 맵(`grid: { cells: [2, 2] }`)이면 그 이름의 항목과 내용으로 읽힌다(serde의 기본 외부 태그 방식).

| API | |
|---|---|
| `eval(src)` / `eval_one(src)` | 모든 문서 / 문서 하나를 평가 |
| `Context::eval_labeled(src)` | 문서마다 `(레이블, 값)` |
| `from_str::<T>(src)` | 평가해서 serde 구조체로 |
| `parse(src)` | 평가하지 않고 구문 트리만 (`ast::Document`: 레이블과 내용, 원본 위치 포함) |
| `Context::set_param(name, value)` | `$name` 값 |
| `Context::register(name, f)` | 호스트 함수 `Fn(&[Value]) -> Result<Value, String>` (내장 이름은 등록 불가) |
| `Context::eval_file(path)` | 파일 평가. 오류에 파일 이름이 붙는다 |
| `parse(src)` + `Context::eval_parsed(src, &docs)` | 한 번 파싱해 두고 매개변수만 바꿔 여러 번 평가 |
| `Context::eval_named(name, src)` / `eval_parsed_named` | 소스에 이름(경로)을 붙여 평가. 임포트 상대 경로의 기준이고 오류에 이름이 붙는다 |
| `Prepared::new(name, src, docs)` + `Context::eval_prepared(&p)` | 같은 문서를 여러 번 평가할 때 임포트 찾기를 한 번만 한다 |
| `Context::eval_patched((name, src), &[(name, src)…])` | 원본 위에 패치들을 차례로 겹쳐 평가 |
| `Context::check(name, src)` | 오류를 모두 모으는 검사 (에디터용). 앱이 넣는 값이 없어도 계산할 수 있는 곳은 검사한다 |
| `parse_lenient(src)` | 오류가 있어도 끝까지 읽은 구문 트리와 오류들 |
| `Context::imports(name, src)` | 임포트하는 파일 목록 (다른 파일을 거친 것 포함). 파일 감시용 |
| `Context::add_module(&module)` | `@이름` 모듈 등록 (기능 `derive` 와 함께 쓴다) |
| `Context::set_loader(f)` | 임포트 파일 읽는 방법 (기본: 파일 시스템) |
| `Context::clear_cache()` / `invalidate(path)` | 읽어 둔 임포트 파일(원문과 파싱 결과)을 모두 / 하나만 비우기. 파일 시스템에서 읽은 파일은 바뀌면 알아서 다시 읽는다 |
| `Value::pointer("a.b.0")` | 결과 탐색 |

오류는 위치와 참조 경로를 함께 보여 준다:

```text
theme.daun:3:5: 순환 참조입니다
  참조 경로: a → b → a
```

### Rust 타입과 함수를 DaUN 파일에 공개하기

기능 `derive` 를 켜면 Rust 타입과 함수에서 스키마 단언을 만든다. 타입의 모양은 `Deserialize` 가 받는 모양과 같고, `///` 주석은 에디터에 보이는 설명이 된다.

```rust,ignore
/// 한 축으로 나열한다
#[derive(serde::Deserialize, daun::Schema)]
#[serde(deny_unknown_fields)]
struct Row {
    /// 자식 사이 간격 (px)
    #[serde(default)]
    gap: f32,
    width: Size,
}

/// 숫자(px)나 "fill"
#[derive(daun::Schema)]
#[daun(schema = "int | float | \"fill\"")]   // Deserialize 를 직접 짠 타입은 모양을 적는다
struct Size(f32);

/// 두 배로 만든다
#[daun::function]
fn twice(x: f64, times: Option<u32>) -> f64 { x * 2.0 * times.unwrap_or(1) as f64 }

// 공개할 진입점만 모은다. 필드로 쓰인 타입은 따라온다.
let module = daun::Module::new("app")
    .document::<Row>("row")              // $$row: 문서 최상위의 gap, width
    .placeholder::<Row>("layout")        // $$placeholders 안의 $layout
    .functions(daun::functions![twice]); // $$functions 안의 twice: fn(int | float; int?) -> int | float

let mut ctx = daun::Context::new();
ctx.add_module(&module);   // 함수를 등록하고 (import "@app" "$$이름") 을 쓸 수 있게 한다
module.write("daun")?;     // 에디터가 읽는 daun/app.daun
```

```daun
#!DaUN s0.5.0
$$:
  ...(import "@app" "$$functions")
  ...(import "@app" "$$row")
gap: (twice 4)
```

- serde 속성 `rename`, `rename_all`, `rename_all_fields`, `default`, `skip`, `deny_unknown_fields`, `tag`, `untagged`, `transparent` 를 따른다. `deserialize_with`, `flatten` 처럼 모양을 알 수 없는 속성을 쓰면 `#[daun(schema = "…")]` 를 함께 적어야 한다.
- 두 번 이상 쓰이거나 자기 안에 다시 나오는 타입은 `$$let` 에 Rust 타입 이름으로 한 번 적고, 한 번만 쓰이는 타입은 그 자리에 펼친다.
- 키를 미리 알 수 없는 맵(`BTreeMap<String, T>`)은 `map` 이다.
- 함수 뒤쪽의 `Option` 인자는 생략할 수 있다. 결과가 `Result` 면 `Err` 가 평가 오류가 된다.

기능 플래그: `serde` (기본), `derive` (`serde` 포함). 둘 다 끄면 의존성이 없다.

## 에디터 지원

언어 서버 `daun-lsp` 와 Zed 확장이 있다.

- 오류 표시: 문법, 없는 키와 레이블, 순환 참조, 임포트 실패, `$$` 단언 위반, `match` 에서 빠진 갈래. 앱이 넣는 `$이름` 과 함수는 값이 없어도 오류가 아니다.
- 자동완성: `$theme.` 의 필드, `@` 의 키와 레이블, 단언된 키와 허용된 값, 함수, 임포트할 파일. 앱이 넣는 값은 `$$` 블록에 적은 타입으로 완성한다.
- 정의로 이동: 경로의 칸마다 그 키로 간다. 앱이 넣는 값은 단언한 자리로 간다. 타입 정의로 이동하면 항상 단언한 자리로 간다.
- 참조 찾기(작업 폴더 전체), 타입과 계산된 값 보기, 문서 개요, 색 구분.

패치 파일은 원본을 알 수 없으므로 문법만 검사한다. `@이름` 모듈은 임포트하는 파일에서 위로 올라가며 처음 찾은 `daun/이름.daun` 을 읽는다 (`Module::write("daun")` 으로 만든 파일).

언어 서버 설치:

```sh
cargo install daun-lsp
```

저장소에서 빌드하기 (Nix 개발 셸 사용):

```sh
nix develop -c cargo build --release -p daun-lsp   # target/release/daun-lsp
nix develop -c editors/build-zed.sh --install      # Zed 확장 설치
```

확장은 PATH 에서 `daun-lsp` 를 찾는다. 다른 곳에 두었으면 Zed 설정에 경로를 적는다.

```json
{ "lsp": { "daun-lsp": { "binary": { "path": "/경로/daun-lsp" } } } }
```

## 상태

v0.5.2 (명세 s0.5.0). 1.0 전에는 문법과 API 가 바뀔 수 있다. 오류 메시지는 한국어다.

명세 버전은 1.0 전에는 `s0.x.y`, 1.0 부터는 `sx.y` 로 매긴다. x(1.0 전에는 둘째 자리)는 이전 파일이 깨질 수 있는 변경, 마지막 자리는 기능 추가다. 구현은 x 가 같고 마지막 자리가 자기 것 이하인 파일을 읽는다. 여러 구현 버전이 같은 명세를 따를 수 있다.

예시: [`examples/units.daun`](examples/units.daun) (게임 데이터), [`examples/theme.daun`](examples/theme.daun) (UI 테마)

## 라이선스

[Apache License 2.0](LICENSE)
