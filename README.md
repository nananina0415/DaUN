# DaUN

**DaUN** (Declarative and Universal Notation)은 데이터를 선언적으로 적는 범용 표기법, 그리고 그 Rust 파서·평가기다.

- 들여쓰기 블록과 괄호로 맵·리스트를 적고, 반복되는 나열은 참조와 식으로 줄여 적는다. 식은 절차가 아니라 값을 정하는 표기이고, 같은 입력이면 결과는 항상 같다.
- 결과가 무엇을 뜻하는지는 그것을 읽는 애플리케이션이 정한다. 설정, 스키마와 타입, 쿼리, 표 형태의 데이터, 게임 모딩 데이터처럼 여러 종류의 데이터를 같은 표기로 적을 수 있다.

```daun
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
- **참조**: 문서 안의 다른 값을 `@a.b` (절대), `@.x` (같은 맵), `@..x` (한 단계 위) 로 가리킨다.
- **식**: `(함수 인자…)` 형태. 조건 `if` `when`, 반복 `for`, 지역 변수 `let`, 중위 수식 `(calc a + b * 2)`.
- **계산은 실수**로 하고, 정수는 `(int …)` `(div a b)` `(round x)` 처럼 명시해서 만든다.
- **구조 생성**: `...` 펼치기(템플릿 상속), 조건이 거짓이면 키·항목이 빠지는 `when`, 계산된 키.
- **순수·지연 평가**: 입출력과 상태가 없고, 키 순서와 무관하며, 순환 참조는 경로와 함께 오류로 알려 준다.
- **결과는 평범한 데이터** (null / bool / int / float / str / list / map) 이고, serde 로 구조체에 바로 넣을 수 있다.
- **확장**: 플레이스홀더(`$이름`) 값과 호스트 함수를 애플리케이션이 넣어 준다.

YAML 과 비슷해 보이지만 **YAML 과 호환되지 않는다.** 기존 YAML 파일은 대부분 그대로 읽히지 않는다.

## 문법 한눈에

| 표기 | 뜻 |
|---|---|
| `key: 값`, `- 항목`, `{ a: 1 }`, `[1, 2]` | 맵, 리스트 (블록은 들여쓰기, 괄호 안은 자유. 쉼표는 선택) |
| `"문자열"`, `"""여러 줄"""` | 문자열 (항상 따옴표) |
| `32`, `0.5`, `1e3`, `true`, `null` | 숫자, bool, null |
| `# …` | 주석 |
| `---` | 문서 구분 |
| `@a.b.0`, `@.x`, `@..x` | 참조: 절대, 같은 맵, 위 맵 (숫자는 리스트 인덱스, 0부터) |
| `$name`, `$name.a.b` | 플레이스홀더 (애플리케이션이 넣어 줌)와 그 안의 경로 |
| `_key: 값` | 비공개 키: 참조할 수 있지만 결과에서는 빠짐 |
| `(f a b)` | 함수 호출 |
| `(calc a + b)`, `(int …)`, `(bool …)` | 중위 수식 (`(int …)` 등은 결과를 그 타입으로) |
| `(let [x 1] …)`, `(if c a b)`, `(when c v)`, `(for x in xs …)`, `(default $p v)` | 특수 형식 |
| `...식`, `(식): 값` | 펼치기, 계산된 키 |

내장 함수: `+ - * /`, `== != < <= > >=`, `and or not`, `div mod floor ceil round min max abs`,
`len range keys get concat merge fmt`.

자세한 규칙은 [SPEC.md](SPEC.md).

## Rust 라이브러리

```toml
[dependencies]
daun = { git = "https://github.com/nananina0415/DaUN" }
```

값으로 평가:

```rust
use daun::Value;

let v = daun::eval_one(r#"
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

let v = ctx.eval_one("hp: (double (calc 10 * $difficulty))").unwrap();
assert_eq!(v.get("hp"), Some(&Value::Float(30.0)));
```

구조체로 (기본 기능 `serde`):

```rust
#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Position { Top, Bottom }

#[derive(serde::Deserialize)]
struct Bar { height: u32, opacity: f32, position: Position }

let bar: Bar = daun::from_str(r#"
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
| `from_str::<T>(src)` | 평가해서 serde 구조체로 |
| `parse(src)` | 평가하지 않고 구문 트리만 (`ast::Node`, 원본 위치 포함) |
| `Context::set_param(name, value)` | `$name` 값 |
| `Context::register(name, f)` | 호스트 함수 `Fn(&[Value]) -> Result<Value, String>` (내장 이름은 등록 불가) |
| `Context::eval_file(path)` | 파일 평가. 오류에 파일 이름이 붙는다 |
| `parse(src)` + `Context::eval_parsed(src, &docs)` | 한 번 파싱해 두고 매개변수만 바꿔 여러 번 평가 |
| `Value::pointer("a.b.0")` | 결과 탐색 |

오류는 위치와 참조 경로를 함께 보여 준다:

```text
theme.daun:3:5: 순환 참조입니다
  참조 경로: a → b → a
```

기능 플래그: `serde` (기본). 끄면 의존성이 없다.

## 상태

v0. 문법과 API 가 바뀔 수 있다. 오류 메시지는 한국어다.
사용자 정의 함수, `import`, 문서 사이 참조는 아직 없다.

예시: [`examples/units.daun`](examples/units.daun) (게임 데이터), [`examples/theme.daun`](examples/theme.daun) (UI 테마)

## 라이선스

[Apache License 2.0](LICENSE)
