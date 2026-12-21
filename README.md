# syml

YAML 모양의 데이터 + S-expression 식으로 된 작은 선언형 설정 언어, 그리고 Rust 파서/평가기 라이브러리.
원래 게임 모딩 스크립트용으로 구상했고, tabshell 테마 파일에도 쓴다.

- 따옴표 없는 문자열 없음 (YAML 의 조용한 타입 변환 제거)
- `@` 문서 참조 (절대 `@a.b`, 상대 `@.x` `@..x`), `$` 파일 플레이스홀더, `_` 비공개 키
- 식: `(let)` `(if)` `(when)` `(for)` `(default)`, 중위 수식 `(calc a + b)`
- 계산은 기본 실수. 정수는 `(int …)` `(div a b)` `(round x)` 등으로 명시
- 조건·반복으로 구조 생성: `none` 생략, `...` 펼치기, 템플릿 상속

상태: 명세 초안 v0 + 라이브러리 구현 (2026-12-21). 테스트 34개 통과.

## 문서

- `SPEC.md` — 명세
- `examples/units.syml` — 게임 모드 예시
- `examples/theme.syml` — tabshell 테마 예시

## 라이브러리 사용

```rust
use syml::{Context, Value};

// 값으로
let v = syml::eval_one("hp: (int 100 * 0.8)")?;
assert_eq!(v.pointer("hp"), Some(&Value::Int(80)));

// 플레이스홀더, 호스트 함수
let mut ctx = Context::new();
ctx.set_param("difficulty", 1.5)
   .register("oklch", |args| { /* … */ Ok(Value::Null) });
let docs = ctx.eval_file("units.syml")?;   // 오류 메시지에 파일:줄:칸

// 구조체로 (serde, 기본 기능)
#[derive(serde::Deserialize)]
struct Bar { height: u32, position: Position }
let bar: Bar = ctx.from_str(src)?;
```

| API | |
|---|---|
| `parse(src)` | 구문 트리만 (`ast::Node`, 위치 포함) |
| `eval(src)` / `eval_one(src)` | 기본 환경으로 평가 |
| `from_str::<T>(src)` | 평가 → serde 구조체 |
| `Context::set_param` / `register` | `$이름` 값, 호스트 함수 (내장 이름은 등록 불가) |
| `Context::eval_file` | 파일 평가, 오류에 파일 이름 |
| `Value::pointer("a.b.0")` | 결과 탐색 |

## 구성

| 파일 | |
|---|---|
| `src/parser.rs` | 들여쓰기 블록 + `{}` `[]` `()` 흐름 구문, Pratt 중위식 |
| `src/eval.rs` | 지연 맵 평가, 참조·순환 검출, 특수 형식, 내장 함수 |
| `src/de.rs` | serde Deserializer / Serialize |
| `tests/spec.rs` | 명세 테스트 |
| `tests/examples.rs` | examples 평가 테스트 |

## 개발

```sh
nix-shell -p cargo rustc clippy rustfmt --run 'cargo test && cargo clippy --all-targets'
```
