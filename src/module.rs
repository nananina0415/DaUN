//! Rust 라이브러리가 DaUN 파일에 주는 함수와 타입의 묶음. DaUN 파일은 `(import "@이름" "$$블록")` 으로 쓴다.

use std::fmt::Write;
use std::path::{Path, PathBuf};

use crate::schema::{comment, Field, Names, Schema, Shape};
use crate::Value;

/// DaUN 에서 부를 수 있는 Rust 함수. `#[daun::function]` 으로 만든다 (기능 `derive`).
pub trait Function {
    const NAME: &'static str;
    const DOCS: &'static str;
    fn args() -> Vec<Arg>;
    fn result() -> Shape;
    fn call(args: &[Value]) -> Result<Value, String>;
}

/// 함수의 인자 하나
#[derive(Debug, Clone)]
pub struct Arg {
    name: &'static str,
    optional: bool,
    shape: Shape,
}

impl Arg {
    pub fn of<T: Schema>(name: &'static str) -> Arg {
        let optional = T::optional();
        let shape = T::shape();
        Arg {
            name,
            optional,
            // 생략할 수 있는 인자는 `;` 가 나타내므로 `null` 을 따로 받지 않는다
            shape: if optional {
                shape.without_null()
            } else {
                shape
            },
        }
    }
}

/// `args` 의 `i` 번째를 `T` 로 바꾼다. 생략한 인자는 `null` 로 읽는다. `#[daun::function]` 이 쓴다.
#[cfg(feature = "serde")]
#[doc(hidden)]
pub fn arg<T: serde::de::DeserializeOwned>(
    args: &[Value],
    i: usize,
    name: &str,
) -> Result<T, String> {
    let v = args.get(i).cloned().unwrap_or(Value::Null);
    T::deserialize(v).map_err(|e| format!("{}번째 인자({name}): {e}", i + 1))
}

/// 함수 하나의 정보. `daun::functions!` 로 만든다.
#[derive(Clone)]
pub struct FunctionInfo {
    name: &'static str,
    docs: &'static str,
    args: Vec<Arg>,
    result: Shape,
    /// 필요한 인자 수와 받을 수 있는 인자 수
    count: (usize, usize),
    /// `(이름 인자 …)`
    usage: String,
    call: fn(&[Value]) -> Result<Value, String>,
}

impl FunctionInfo {
    pub fn of<F: Function>() -> FunctionInfo {
        let args = F::args();
        // 뒤쪽에 이어진 `Option` 만 생략할 수 있다
        let need = args.iter().rposition(|a| !a.optional).map_or(0, |i| i + 1);
        let mut usage = format!("({}", F::NAME);
        for (i, a) in args.iter().enumerate() {
            let _ = write!(usage, " {}{}", a.name, if i < need { "" } else { "?" });
        }
        usage.push(')');
        FunctionInfo {
            name: F::NAME,
            docs: F::DOCS,
            count: (need, args.len()),
            args,
            result: F::result(),
            usage,
            call: F::call,
        }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    /// `fn(…) -> …`
    fn signature(&self, names: &Names) -> String {
        let (need, _) = self.count;
        let list = |all: &[Arg]| -> String {
            let all: Vec<String> = all.iter().map(|a| a.shape.line(names)).collect();
            all.join(", ")
        };
        let mut out = format!("fn({}", list(&self.args[..need]));
        if need < self.args.len() {
            let _ = write!(out, "; {}", list(&self.args[need..]));
        }
        let _ = write!(out, ") -> {}", self.result.line(names));
        out
    }

    pub fn call(&self, args: &[Value]) -> Result<Value, String> {
        if args.len() < self.count.0 || args.len() > self.count.1 {
            return Err(format!("사용법: {}", self.usage));
        }
        (self.call)(args)
    }
}

/// `#[daun::function]` 을 붙인 함수들의 목록: `daun::functions![oklch, color::mix]`
#[macro_export]
macro_rules! functions {
    ($($f:path),* $(,)?) => {
        ::std::vec![$($crate::FunctionInfo::of::<$f>()),*]
    };
}

/// Rust 라이브러리가 DaUN 파일에 공개하는 함수와 타입.
///
/// [`Context::add_module`](crate::Context::add_module) 로 등록하면 DaUN 파일에서 `(import "@이름" "$$블록")` 으로
/// 쓸 수 있다. 에디터는 [`Module::write`] 로 쓴 `target/daun/이름.daun` 을 읽는다.
#[derive(Clone)]
pub struct Module {
    name: String,
    blocks: Vec<Block>,
    placeholders: Vec<Field>,
    functions: Vec<FunctionInfo>,
}

#[derive(Clone)]
struct Block {
    name: String,
    docs: String,
    targets: Vec<Field>,
}

impl Module {
    /// 이름은 소문자·숫자·`_`·`-` 로 쓴다.
    pub fn new(name: &str) -> Module {
        assert!(
            is_module_name(name),
            "모듈 이름 '{name}' 은 소문자로 시작하고 소문자·숫자·_·- 로 씁니다"
        );
        Module {
            name: name.into(),
            blocks: Vec::new(),
            placeholders: Vec::new(),
            functions: Vec::new(),
        }
    }

    /// 문서 최상위의 키들을 `T` 의 필드로 단언하는 블록 `$$block`. `T` 는 구조체이거나 키 하나짜리 맵으로 읽는 열거형이다.
    pub fn document<T: Schema>(mut self, block: &str) -> Module {
        let targets = T::shape().targets().unwrap_or_else(|| {
            panic!("$${block}: 필드가 있는 구조체나 항목마다 내용이 있는 열거형이어야 합니다")
        });
        self.blocks.push(Block {
            name: block.into(),
            docs: T::docs(),
            targets,
        });
        self
    }

    /// `$name` 의 모양. 블록 `$$placeholders` 에 들어간다.
    pub fn placeholder<T: Schema>(mut self, name: &str) -> Module {
        let field = Field::new(name, T::docs(), false, T::shape());
        self.placeholders.push(field);
        self
    }

    /// 호스트 함수들. 블록 `$$functions` 에 들어간다.
    pub fn functions(mut self, all: Vec<FunctionInfo>) -> Module {
        self.functions.extend(all);
        self
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn host_functions(&self) -> &[FunctionInfo] {
        &self.functions
    }

    /// 스키마 단언을 담은 DaUN 원문. `#[daun(schema = "…")]` 에 잘못 적은 것이 있으면 패닉.
    pub fn source(&self) -> String {
        let roots = self
            .functions
            .iter()
            .flat_map(|f| f.args.iter().map(|a| &a.shape).chain([&f.result]))
            .chain(self.placeholders.iter().map(Field::shape))
            .chain(
                self.blocks
                    .iter()
                    .flat_map(|b| b.targets.iter().map(Field::shape)),
            );
        let names = Names::new(roots);
        let mut out = format!(
            "#!DaUN {}\n# Rust 코드에서 생성한 파일. 직접 고치지 않는다.\n# 임포트: ...(import \"@{}\" \"$$이름\")\n",
            crate::SPEC_VERSION,
            self.name
        );
        names.write_let(&mut out);
        if !self.functions.is_empty() {
            out.push_str("\n$$functions:\n");
            for f in &self.functions {
                comment(&mut out, f.docs, 2);
                let _ = writeln!(out, "  {}: {}", f.name, f.signature(&names));
            }
        }
        if !self.placeholders.is_empty() {
            out.push_str("\n$$placeholders:\n");
            for f in &self.placeholders {
                f.write_placeholder(&mut out, &names);
            }
        }
        for b in &self.blocks {
            out.push('\n');
            comment(&mut out, &b.docs, 0);
            let _ = writeln!(out, "$${}:", b.name);
            for f in &b.targets {
                f.write_target(&mut out, 2, &names);
            }
        }
        if let Err(e) = crate::parse(&out) {
            panic!(
                "모듈 '{}' 의 스키마를 읽을 수 없습니다: {e}\n{out}",
                self.name
            );
        }
        out
    }

    /// `dir/이름.daun` 에 쓴다. 내용이 같으면 건드리지 않는다.
    pub fn write(&self, dir: impl AsRef<Path>) -> std::io::Result<PathBuf> {
        let path = dir.as_ref().join(format!("{}.daun", self.name));
        let src = self.source();
        if std::fs::read_to_string(&path).ok().as_ref() != Some(&src) {
            std::fs::create_dir_all(dir)?;
            std::fs::write(&path, src)?;
        }
        Ok(path)
    }
}

fn is_module_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
}
