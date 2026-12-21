//! # syml
//!
//! YAML 모양의 데이터 + S-expression 식. 명세는 저장소의 `SPEC.md`.
//!
//! ```
//! let v = syml::eval_one(r#"
//! base: { hp: 100 }
//! goblin:
//!   ...@base
//!   hp: (int @base.hp * 0.8)
//! "#).unwrap();
//! assert_eq!(v.pointer("goblin.hp"), Some(&syml::Value::Int(80)));
//! ```
//!
//! 호스트 함수와 플레이스홀더:
//!
//! ```
//! use syml::{Context, Value};
//!
//! let mut ctx = Context::new();
//! ctx.set_param("difficulty", 2.0)
//!    .register("double", |args| match args {
//!        [x] => Ok(Value::Float(x.as_f64().ok_or("숫자가 와야 합니다")? * 2.0)),
//!        _ => Err("인자는 하나".into()),
//!    });
//! let v = ctx.eval_one("hp: (double (calc 10 * $difficulty))").unwrap();
//! assert_eq!(v.get("hp"), Some(&Value::Float(40.0)));
//! ```

pub mod ast;
#[cfg(feature = "serde")]
mod de;
mod error;
mod eval;
mod parser;
mod value;

use std::collections::HashMap;
use std::path::Path;

#[cfg(feature = "serde")]
pub use de::DeError;
pub use error::Error;
pub use value::Value;

/// 호스트 함수: 계산이 끝난 인자들을 받아 값을 돌려준다. 오류는 메시지 문자열.
pub type HostFn = dyn Fn(&[Value]) -> Result<Value, String>;

/// 평가 환경: 플레이스홀더(`$이름`) 값과 호스트 함수.
#[derive(Default)]
pub struct Context {
    pub(crate) params: HashMap<String, Value>,
    pub(crate) functions: HashMap<String, Box<HostFn>>,
}

impl Context {
    pub fn new() -> Self {
        Self::default()
    }

    /// `$name` 값을 정한다.
    pub fn set_param(&mut self, name: impl Into<String>, value: impl Into<Value>) -> &mut Self {
        self.params.insert(name.into(), value.into());
        self
    }

    /// 호스트 함수 등록. 내장 이름(`let`, `+`, `len` …)과 같으면 패닉.
    pub fn register(
        &mut self,
        name: impl Into<String>,
        f: impl Fn(&[Value]) -> Result<Value, String> + 'static,
    ) -> &mut Self {
        let name = name.into();
        assert!(
            !eval::RESERVED.contains(&name.as_str()),
            "'{name}' 은 syml 내장 이름이라 등록할 수 없습니다"
        );
        self.functions.insert(name, Box::new(f));
        self
    }

    /// 모든 문서(`---` 로 구분)를 평가한다.
    pub fn eval(&self, src: &str) -> Result<Vec<Value>, Error> {
        let docs = parse(src)?;
        docs.iter().map(|d| eval::eval_doc(self, src, d)).collect()
    }

    /// 문서가 정확히 하나인 소스를 평가한다.
    pub fn eval_one(&self, src: &str) -> Result<Value, Error> {
        let mut docs = self.eval(src)?;
        if docs.len() != 1 {
            return Err(Error::new(format!(
                "문서가 하나여야 하는데 {}개입니다",
                docs.len()
            )));
        }
        Ok(docs.pop().unwrap())
    }

    /// 파일을 읽어 모든 문서를 평가한다. 오류에 파일 이름이 붙는다.
    pub fn eval_file(&self, path: impl AsRef<Path>) -> Result<Vec<Value>, Error> {
        let path = path.as_ref();
        let name = path.display().to_string();
        let src = std::fs::read_to_string(path).map_err(|e| {
            Error::new(format!("파일을 읽을 수 없습니다: {e}")).with_file(name.clone())
        })?;
        self.eval(&src).map_err(|e| e.with_file(name))
    }

    /// 문서 하나를 평가해서 구조체로 바꾼다.
    #[cfg(feature = "serde")]
    pub fn from_str<T: serde::de::DeserializeOwned>(&self, src: &str) -> Result<T, Error> {
        let v = self.eval_one(src)?;
        T::deserialize(v).map_err(|e| Error::new(e.0))
    }
}

/// 구문 트리만 만든다 (평가하지 않음). 문서마다 노드 하나.
pub fn parse(src: &str) -> Result<Vec<ast::Node>, Error> {
    parser::Parser::new(src).parse_file()
}

/// 기본 환경(플레이스홀더·호스트 함수 없음)으로 모든 문서를 평가한다.
pub fn eval(src: &str) -> Result<Vec<Value>, Error> {
    Context::new().eval(src)
}

/// 기본 환경으로 문서 하나를 평가한다.
pub fn eval_one(src: &str) -> Result<Value, Error> {
    Context::new().eval_one(src)
}

/// 기본 환경으로 문서 하나를 평가해서 구조체로 바꾼다.
#[cfg(feature = "serde")]
pub fn from_str<T: serde::de::DeserializeOwned>(src: &str) -> Result<T, Error> {
    Context::new().from_str(src)
}
