#![doc = include_str!("../README.md")]

pub mod ast;
#[cfg(feature = "serde")]
mod de;
mod error;
mod eval;
mod header;
mod import;
mod module;
mod parser;
mod patch;
mod schema;
mod value;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::SystemTime;

/// 함수를 호스트 함수로 쓸 수 있게 하는 속성과, 타입의 모양을 만드는 `derive`
#[cfg(feature = "derive")]
pub use daun_macros::{function, Schema};
#[cfg(feature = "serde")]
pub use de::DeError;
pub use error::Error;
pub use eval::Checked;
pub use header::{read_header, Header, SPEC_VERSION};
#[cfg(feature = "serde")]
#[doc(hidden)]
pub use module::arg;
pub use module::{Arg, Function, FunctionInfo, Module};
pub use schema::{Field, Schema, Shape};
pub use value::Value;

/// 호스트 함수: 계산이 끝난 인자들을 받아 값을 돌려준다. 오류는 메시지 문자열.
pub type HostFn = dyn Fn(&[Value]) -> Result<Value, String>;

/// 임포트 파일 읽기: 풀린 경로를 받아 원문을 돌려준다. 오류는 메시지 문자열.
pub type Loader = dyn Fn(&str) -> Result<String, String>;

/// 평가 환경: 플레이스홀더(`$이름`) 값, 호스트 함수, 임포트 파일 읽기.
#[derive(Default)]
pub struct Context {
    pub(crate) params: HashMap<String, Value>,
    pub(crate) functions: HashMap<String, Box<HostFn>>,
    loader: Option<Box<Loader>>,
    /// `@이름` 으로 임포트하는 모듈의 원문
    modules: HashMap<String, Rc<str>>,
    /// 읽은 임포트 파일 (풀린 경로 → 원문과 파싱 결과)
    cache: RefCell<HashMap<String, Cached>>,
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
            "'{name}' 은 DaUN 내장 이름이라 등록할 수 없습니다"
        );
        self.functions.insert(name, Box::new(f));
        self
    }

    /// 모듈의 함수를 등록하고, 타입을 `(import "@이름" "$$블록")` 으로 쓸 수 있게 한다.
    pub fn add_module(&mut self, module: &Module) -> &mut Self {
        for f in module.host_functions() {
            let f = f.clone();
            self.register(f.name(), move |args| f.call(args));
        }
        let name = format!("@{}", module.name());
        self.cache.get_mut().remove(&name);
        self.modules.insert(name, module.source().into());
        self
    }

    /// 임포트 파일을 읽는 방법을 바꾼다 (기본: 파일 시스템). 내장 파일이나 가상 파일에 쓴다.
    /// 등록한 모듈이 아닌 `@` 경로도 그대로 넘긴다. 읽어 둔 파일은 비운다.
    pub fn set_loader(
        &mut self,
        f: impl Fn(&str) -> Result<String, String> + 'static,
    ) -> &mut Self {
        self.loader = Some(Box::new(f));
        self.cache.get_mut().clear();
        self
    }

    /// 읽어 둔 임포트 파일을 모두 비운다.
    ///
    /// 기본 방식(파일 시스템)으로 읽은 파일은 쓸 때마다 수정 시각과 크기를 확인해 바뀌었으면 다시 읽으므로
    /// 부르지 않아도 된다. `set_loader` 로 읽는 파일이 바뀌었을 때 부른다.
    pub fn clear_cache(&self) {
        self.cache.borrow_mut().clear();
    }

    /// 읽어 둔 임포트 파일 하나를 비운다. `path` 는 풀린 경로다 (`imports` 가 돌려주는 것).
    pub fn invalidate(&self, path: &str) {
        self.cache.borrow_mut().remove(path);
    }

    /// 임포트 파일 원문. 한 번 읽은 파일은 저장해 두고 다시 쓴다.
    /// 파일 시스템에서 읽은 파일은 수정 시각이나 크기가 바뀌었으면 다시 읽는다.
    pub(crate) fn load(&self, path: &str) -> Result<Rc<str>, String> {
        let from_disk = self.loader.is_none() && !self.modules.contains_key(path);
        let fresh = |c: &Cached| !from_disk || c.stamp == stamp(path);
        if let Some(c) = self.cache.borrow().get(path).filter(|c| fresh(c)) {
            return Ok(c.src.clone());
        }
        let src: Rc<str> = if let Some(src) = self.modules.get(path) {
            src.clone()
        } else {
            match &self.loader {
                Some(f) => f(path)?.into(),
                None if path.starts_with('@') => return Err("등록하지 않은 모듈입니다".into()),
                None => std::fs::read_to_string(path)
                    .map_err(|e| e.to_string())?
                    .into(),
            }
        };
        let cached = Cached {
            src: src.clone(),
            stamp: if from_disk { stamp(path) } else { None },
            parsed: HashMap::new(),
        };
        self.cache.borrow_mut().insert(path.to_string(), cached);
        Ok(src)
    }

    /// 읽어 둔 파일을 파일 번호 `file` 로 파싱한 결과. 없으면 `parse` 로 만들어 둔다.
    /// 위치에 파일 번호가 들어가므로 번호마다 따로 둔다. `load` 로 읽은 뒤에 부른다.
    pub(crate) fn parsed(
        &self,
        path: &str,
        file: usize,
        parse: impl FnOnce(&str) -> Result<Vec<ast::Document>, Error>,
    ) -> Result<Rc<Vec<ast::Document>>, Error> {
        let src = {
            let cache = self.cache.borrow();
            let c = cache.get(path).expect("load 로 읽은 파일");
            if let Some(d) = c.parsed.get(&file) {
                return Ok(d.clone());
            }
            c.src.clone()
        };
        let docs = Rc::new(parse(&src)?);
        if let Some(c) = self.cache.borrow_mut().get_mut(path) {
            c.parsed.insert(file, docs.clone());
        }
        Ok(docs)
    }

    /// 모든 문서(`---` 로 구분)를 평가한다. 레이블이 `_` 로 시작하는 문서는 결과에서 빠진다.
    pub fn eval(&self, src: &str) -> Result<Vec<Value>, Error> {
        Ok(self
            .eval_labeled(src)?
            .into_iter()
            .map(|(_, v)| v)
            .collect())
    }

    /// `eval` 과 같지만 문서마다 레이블(`--- 이름`, 없으면 `None`)을 함께 돌려준다.
    /// 임포트의 상대 경로는 실행 위치 기준이다 (이름 있는 소스는 `eval_named`).
    pub fn eval_labeled(&self, src: &str) -> Result<Vec<(Option<String>, Value)>, Error> {
        let docs = parse(src)?;
        self.run(&[None], &[src], &docs)
    }

    /// `eval_labeled` 와 같지만 소스에 이름(보통 파일 경로)을 붙인다.
    /// 임포트의 상대 경로는 이 이름의 폴더 기준이고, 오류에 이름이 붙는다.
    pub fn eval_named(&self, name: &str, src: &str) -> Result<Vec<(Option<String>, Value)>, Error> {
        let docs = parse(src).map_err(|e| e.with_file(name))?;
        self.run(&[Some(name.to_string())], &[src], &docs)
    }

    /// 이미 파싱한 문서들(`parse` 결과)을 평가한다. 같은 소스를 매개변수만 바꿔 여러 번 평가할 때 쓴다.
    /// `src` 는 그 문서들을 만든 원문이어야 한다 (오류 위치 계산용).
    /// 결과는 `eval_labeled` 와 같은 모양이고, 문서 사이 참조(`@@레이블`)는 넘긴 문서들 안에서만 찾는다.
    pub fn eval_parsed(
        &self,
        src: &str,
        docs: &[ast::Document],
    ) -> Result<Vec<(Option<String>, Value)>, Error> {
        self.run(&[None], &[src], docs)
    }

    /// `eval_parsed` 와 같지만 소스에 이름을 붙인다 (`eval_named` 처럼).
    pub fn eval_parsed_named(
        &self,
        name: &str,
        src: &str,
        docs: &[ast::Document],
    ) -> Result<Vec<(Option<String>, Value)>, Error> {
        self.run(&[Some(name.to_string())], &[src], docs)
    }

    /// 원본 위에 패치들을 차례로 겹쳐 평가한다 (뒤 패치가 우선). 각각 (이름, 원문).
    /// 패치는 평가 전 구문 트리에 겹치므로, 원본에서 패치한 값을 참조하는 값도 바뀐다.
    /// 오류에는 문제가 난 파일 이름이 붙는다.
    pub fn eval_patched(
        &self,
        base: (&str, &str),
        patches: &[(&str, &str)],
    ) -> Result<Vec<(Option<String>, Value)>, Error> {
        let mut names = vec![Some(base.0.to_string())];
        let mut srcs = vec![base.1];
        let mut docs = parse(base.1).map_err(|e| e.with_file(base.0))?;
        for (i, (name, src)) in patches.iter().enumerate() {
            names.push(Some(name.to_string()));
            srcs.push(src);
            let pdocs = parser::Parser::patch(src, i + 1)
                .parse_file()
                .map_err(|e| e.with_file(*name))?;
            let files = patch::Files {
                names: &names,
                srcs: &srcs,
            };
            patch::apply(&mut docs, pdocs, &files)?;
        }
        self.run(&names, &srcs, &docs)
    }

    /// 소스가 (다른 파일을 거쳐서라도) 임포트하는 파일들의 풀린 경로. 바뀌면 다시 평가할 파일 목록으로 쓴다.
    pub fn imports(&self, name: Option<&str>, src: &str) -> Result<Vec<String>, Error> {
        let docs = parse(src).map_err(|e| match name {
            Some(n) => e.with_file(n),
            None => e,
        })?;
        let set = import::load_all(self, &[name.map(str::to_string)], &[src], &docs)?;
        Ok(set.loaded.into_iter().map(|l| l.name).collect())
    }

    /// 준비해 둔 문서들을 평가한다. `eval_parsed_named` 와 같지만 임포트를 다시 찾지 않는다.
    pub fn eval_prepared(&self, p: &Prepared) -> Result<Vec<(Option<String>, Value)>, Error> {
        let first = p.imports.clone()?;
        let names = [Some(p.name.clone())];
        let set = import::load_from(self, &names, &[&p.src], first)?;
        self.run_loaded(&names, &[&p.src], &p.docs, set)
    }

    /// 처음 파일들(원본 + 패치)과 원본 문서들로 임포트를 불러와 평가한다.
    fn run(
        &self,
        names: &[Option<String>],
        srcs: &[&str],
        docs: &[ast::Document],
    ) -> Result<Vec<(Option<String>, Value)>, Error> {
        let set = import::load_all(self, names, srcs, docs)?;
        self.run_loaded(names, srcs, docs, set)
    }

    fn run_loaded(
        &self,
        names: &[Option<String>],
        srcs: &[&str],
        docs: &[ast::Document],
        set: import::ImportSet,
    ) -> Result<Vec<(Option<String>, Value)>, Error> {
        let mut files: Vec<eval::File> = names
            .iter()
            .zip(srcs)
            .enumerate()
            .map(|(i, (n, s))| eval::File {
                name: n.as_deref(),
                src: s,
                docs: if i == 0 { docs } else { &[] },
            })
            .collect();
        files.extend(set.loaded.iter().map(|l| eval::File {
            name: Some(&l.name),
            src: &l.src,
            docs: &l.docs,
        }));
        eval::eval_files(self, &files, &set.edges)
    }

    /// 오류를 모두 모은다 (에디터용). 첫 오류에서 멈추지 않는다.
    ///
    /// 환경에 없는 플레이스홀더와 호스트 함수는 앱이 넣을 것으로 보고, 그 값이 필요한 계산은 오류 없이 건너뛴다.
    /// 호스트 함수에 단언이 있으면 인자는 검사한다.
    pub fn check(&self, name: &str, src: &str) -> Checked {
        let failed = |errors| Checked {
            errors,
            values: Vec::new(),
        };
        let (docs, errors) = parse_lenient(src);
        if !errors.is_empty() {
            return failed(errors.into_iter().map(|e| e.with_file(name)).collect());
        }
        let names = [Some(name.to_string())];
        let set = match import::load_all(self, &names, &[src], &docs) {
            Ok(s) => s,
            Err(e) => return failed(vec![e]),
        };
        let mut files = vec![eval::File {
            name: Some(name),
            src,
            docs: &docs,
        }];
        files.extend(set.loaded.iter().map(|l| eval::File {
            name: Some(&l.name),
            src: &l.src,
            docs: &l.docs,
        }));
        eval::check_files(self, &files, &set.edges)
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
        Ok(self
            .eval_named(&name, &src)?
            .into_iter()
            .map(|(_, v)| v)
            .collect())
    }

    /// 문서 하나를 평가해서 구조체로 바꾼다.
    #[cfg(feature = "serde")]
    pub fn from_str<T: serde::de::DeserializeOwned>(&self, src: &str) -> Result<T, Error> {
        let v = self.eval_one(src)?;
        T::deserialize(v).map_err(|e| Error::new(e.0))
    }
}

/// 같은 문서를 여러 번 평가하려고 준비해 둔 것 (`Context::eval_prepared`).
/// 파싱하고 임포트를 찾는 일을 한 번만 한다.
#[derive(Debug, Clone)]
pub struct Prepared {
    name: String,
    src: String,
    docs: Vec<ast::Document>,
    /// 임포트를 찾다 난 오류(문자열이 아닌 경로 등)는 평가할 때 돌려준다
    imports: Result<import::FirstImports, Error>,
}

impl Prepared {
    /// `name` 은 파일 이름(임포트 상대 경로의 기준), `docs` 는 `src` 를 파싱한 문서들이다 (일부만 골라도 된다).
    pub fn new(
        name: impl Into<String>,
        src: impl Into<String>,
        docs: Vec<ast::Document>,
    ) -> Prepared {
        let (name, src) = (name.into(), src.into());
        let imports = import::scan(&[Some(name.clone())], &[&src], &docs);
        Prepared {
            name,
            src,
            docs,
            imports,
        }
    }

    pub fn docs(&self) -> &[ast::Document] {
        &self.docs
    }
}

/// 읽어 둔 임포트 파일
struct Cached {
    src: Rc<str>,
    /// 파일 시스템에서 읽었으면 그때의 (수정 시각, 크기)
    stamp: Option<Stamp>,
    /// 파일 번호 → 파싱한 문서들
    parsed: HashMap<usize, Rc<Vec<ast::Document>>>,
}

type Stamp = (Option<SystemTime>, u64);

fn stamp(path: &str) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok(), m.len()))
}

/// 구문 트리만 만든다 (평가하지 않음). 문서마다 레이블과 내용 하나.
pub fn parse(src: &str) -> Result<Vec<ast::Document>, Error> {
    parser::Parser::new(src).parse_file()
}

/// 오류가 있어도 끝까지 읽는다 (에디터용). 오류가 없으면 `parse` 와 같다.
/// 읽지 못한 값은 `NodeKind::Invalid` 이고, 오류는 나온 자리마다 하나씩 모은다.
pub fn parse_lenient(src: &str) -> (Vec<ast::Document>, Vec<Error>) {
    match parse(src) {
        Ok(docs) => (docs, Vec::new()),
        Err(_) => parser::Parser::new(src).parse_lenient(),
    }
}

/// 임포트에 쓴 경로 `path` 를 임포트하는 파일 `base` 기준으로 푼다.
pub fn resolve_import(base: Option<&str>, path: &str) -> String {
    import::resolve(base, path)
}

/// 패치 파일의 구문 트리. 키 앞 표시(`+ = !`)와 `self`, `let:` 블록을 쓸 수 있다.
pub fn parse_patch(src: &str) -> Result<Vec<ast::Document>, Error> {
    parser::Parser::patch(src, 0).parse_file()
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
