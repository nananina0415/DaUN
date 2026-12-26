//! 구문 트리 → 값.
//!
//! - 맵은 지연 평가한다: 키 값은 처음 필요할 때 한 번 계산하고 저장한다 (키 순서 무관).
//! - 계산 중인 값을 다시 요청하면 순환 참조 오류.
//! - 직접 쓴 키가 항상 펼친(`...`) 키보다 우선한다. 펼친 것끼리는 뒤가 우선.
//! - 함수는 정의한 자리의 이름·맵·문서를 기억한다. 같은 함수가 호출 중에 다시 불리면(재귀) 오류.
//! - `$$` 블록의 스키마 단언은 `schema` 모듈이 검사한다.
//! - 여러 파일(원본, 패치, 임포트)을 함께 평가한다. 위치(Span)의 파일 번호로 오류 위치를 찾는다.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use crate::ast::*;
use crate::error::Error;
use crate::value::Value;
use crate::Context;

mod check;
mod schema;

pub(crate) use check::check_files;
pub use check::Checked;

type R<T> = Result<T, Error>;

#[derive(Clone)]
enum Val<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Rc<str>),
    List(Rc<Vec<Val<'a>>>),
    Map(MapRef<'a>),
    /// `(when 거짓 …)` 의 결과. 맵 값이면 키가, 리스트 항목이면 항목이 빠진다.
    None,
    /// `(fn [인자…] 본문)`. 결과 값으로는 내보낼 수 없다.
    Fn(Rc<Closure<'a>>),
}

#[derive(Clone, Copy)]
enum Body<'a> {
    Node(&'a Node),
    /// 이름으로 넘긴 내장 함수. 인자 수는 부를 때 확인한다.
    Builtin(&'static str),
}

/// 함수 값. 사용자 함수는 정의한 자리의 환경을 기억한다.
#[derive(Clone)]
struct Closure<'a> {
    /// 오류 표시용 이름 (정의한 키 경로)
    name: String,
    params: Vec<&'a str>,
    body: Body<'a>,
    /// `(fn …)` 을 쓴 자리
    span: Span,
    env: Env<'a>,
    cur: Option<Rc<Obj<'a>>>,
    doc: usize,
    /// 이 함수에 걸린 단언들. 부를 때마다 모두 검사한다.
    contracts: Vec<schema::Contract>,
}

/// 지금 호출 중인 함수들 (재귀 확인용). 안쪽 호출이 앞.
type Calls = Option<Rc<Frame>>;
struct Frame {
    body: *const Node,
    name: String,
    next: Calls,
}

#[derive(Clone)]
enum MapRef<'a> {
    Lazy(Rc<Obj<'a>>),
    Strict(Rc<Vec<(String, Val<'a>)>>),
}

enum State<T> {
    Todo,
    Busy,
    Done(T),
    /// 계산하다 난 오류. 검사할 때 같은 값을 다시 계산하지 않는다.
    Failed(Box<Error>),
}

#[derive(Clone)]
enum Dyn<'a> {
    /// 펼친 맵 (`nothing` 을 펼치면 None)
    Spread(Option<MapRef<'a>>),
    /// 계산된 키
    Key(Rc<str>),
}

struct Obj<'a> {
    entries: &'a [Entry],
    /// 이 맵이 속한 문서 (절대 참조 `@a` 의 기준)
    doc: usize,
    env: Env<'a>,
    parent: Option<Rc<Obj<'a>>>,
    path: String,
    /// 이 맵을 만들 때 호출 중이던 함수들. 값을 나중에 계산해도 같은 호출 안으로 본다.
    calls: Calls,
    literal: HashMap<&'a str, usize>,
    /// 패치로 지운, 펼친 맵·계산된 키에서 온 키 → 지운 자리
    hidden: HashMap<&'a str, Span>,
    vals: RefCell<Vec<State<Val<'a>>>>,
    dyns: RefCell<Vec<State<Dyn<'a>>>>,
    /// 이 맵 안의 함수에 걸 단언: (이 맵부터의 경로, 타입)
    limits: RefCell<Vec<(Vec<Seg>, Rc<schema::Ty>)>>,
    /// 단언을 건 함수가 들어 있는 값
    limited: RefCell<HashMap<String, Val<'a>>>,
}

type Env<'a> = Option<Rc<Bind<'a>>>;
struct Bind<'a> {
    name: &'a str,
    val: Val<'a>,
    next: Env<'a>,
}

fn bind<'a>(env: &Env<'a>, name: &'a str, val: Val<'a>) -> Env<'a> {
    Some(Rc::new(Bind {
        name,
        val,
        next: env.clone(),
    }))
}

fn lookup<'a>(env: &Env<'a>, name: &str) -> Option<Val<'a>> {
    let mut e = env;
    while let Some(b) = e {
        if b.name == name {
            return Some(b.val.clone());
        }
        e = &b.next;
    }
    None
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn tname(v: &Val) -> &'static str {
    match v {
        Val::Null => "null",
        Val::Bool(_) => "bool",
        Val::Int(_) => "int",
        Val::Float(_) => "float",
        Val::Str(_) => "str",
        Val::List(_) => "list",
        Val::Map(_) => "map",
        Val::None => "nothing",
        Val::Fn(_) => "fn",
    }
}

/// 패치 오류에 쓰는 모양 이름
fn shape_name(v: &Val) -> &'static str {
    match v {
        Val::Map(_) => "맵",
        Val::List(_) => "리스트",
        Val::Fn(_) => "함수",
        Val::None => "nothing",
        _ => "값",
    }
}

/// 호스트 값에서 따라갈 수 있는 데까지 경로를 따라간다: (그 값, 따라간 칸 수).
/// 값 전체를 바꾸지 않고 필요한 부분만 바꾸기 위해서다. 남은 칸은 `walk` 가 같은 규칙과 오류로 처리한다.
fn host_path<'v>(mut v: &'v Value, path: &[Seg]) -> (&'v Value, usize) {
    for (n, seg) in path.iter().enumerate() {
        let next = match (v, seg) {
            (Value::Map(_), Seg::Key(k)) => v.get(k),
            (Value::List(l), Seg::Index(i)) => l.get(*i),
            _ => None,
        };
        match next {
            Some(x) => v = x,
            None => return (v, n),
        }
    }
    (v, path.len())
}

fn from_value<'a>(v: &Value) -> Val<'a> {
    match v {
        Value::Null => Val::Null,
        Value::Bool(b) => Val::Bool(*b),
        Value::Int(i) => Val::Int(*i),
        Value::Float(f) => Val::Float(*f),
        Value::Str(s) => Val::Str(s.as_str().into()),
        Value::List(l) => Val::List(Rc::new(l.iter().map(from_value).collect())),
        Value::Map(m) => Val::Map(MapRef::Strict(Rc::new(
            m.iter().map(|(k, v)| (k.clone(), from_value(v))).collect(),
        ))),
    }
}

/// 내장 이름 (호스트 함수가 쓸 수 없다)
pub(crate) const RESERVED: &[&str] = &[
    "let", "if", "when", "for", "default", "and", "or", "calc", "int", "float", "bool", "str", "+",
    "-", "*", "/", "==", "!=", "<", "<=", ">", ">=", "not", "div", "mod", "floor", "ceil", "round",
    "min", "max", "abs", "len", "range", "keys", "get", "concat", "merge", "fmt", "fn", "import",
    "self", "match", "map", "filter", "fold", "flatmap",
];

/// 이름으로 넘길 수 있는 내장 함수. 인자를 모두 계산하고 부르는 것들이다.
const FUNCTIONS: &[&str] = &[
    "+", "-", "*", "/", "==", "!=", "<", "<=", ">", ">=", "and", "or", "not", "int", "float",
    "bool", "str", "div", "mod", "floor", "ceil", "round", "min", "max", "abs", "len", "range",
    "keys", "get", "concat", "merge", "fmt", "map", "filter", "fold", "flatmap",
];

const RANGE_LIMIT: i64 = 1_000_000;

/// 평가 단위의 파일 하나. 패치 파일은 원본에 합쳐졌으므로 문서가 없다.
pub(crate) struct File<'a> {
    pub name: Option<&'a str>,
    pub src: &'a str,
    pub docs: &'a [Document],
}

/// 파일들을 함께 평가하고 첫 파일(원본)의 문서들을 돌려준다.
/// `edges`: (임포트하는 파일 번호, 쓴 경로) → 임포트한 파일 번호.
pub(crate) fn eval_files<'a>(
    ctx: &Context,
    files: &[File<'a>],
    edges: &'a HashMap<(usize, String), usize>,
) -> R<Vec<(Option<String>, Value)>> {
    let ev = Ev::new(ctx, files, edges, None);
    ev.check_params(0)?;
    let mut out = Vec::new();
    for i in ev.file_docs[0].clone() {
        let d = &files[0].docs[i];
        // `_` 레이블 문서는 결과에 나가지 않고, 다른 문서가 참조할 때만 평가된다
        if d.label.as_deref().is_some_and(|l| l.starts_with('_')) {
            continue;
        }
        let v = ev.doc_root(i, d.body.span)?;
        ev.check_doc(i)?;
        out.push((d.label.clone(), ev.to_value(&v)?));
    }
    ev.check_used_docs()?;
    Ok(out)
}

impl<'a, 'c> Ev<'a, 'c> {
    fn new(
        ctx: &'c Context,
        files: &[File<'a>],
        edges: &'a HashMap<(usize, String), usize>,
        checking: Option<check::Checking<'a>>,
    ) -> Self {
        let mut docs = Vec::new();
        let mut file_docs = Vec::new();
        let mut labels = HashMap::new();
        for (f, file) in files.iter().enumerate() {
            let first = docs.len();
            for d in file.docs {
                if let Some(l) = d.label.as_deref() {
                    labels.insert((f, l), docs.len());
                }
                docs.push(DocSlot {
                    node: &d.body,
                    label: d.label.as_deref(),
                    file: f,
                    root: RefCell::new(State::Todo),
                    schemas: &d.schemas,
                    asserts: RefCell::new(schema::Asserts::default()),
                    checked: Cell::new(false),
                });
            }
            file_docs.push(first..docs.len());
        }
        Ev {
            files: files.iter().map(|f| (f.name, f.src)).collect(),
            ctx,
            docs,
            file_docs,
            labels,
            edges,
            cur_doc: Cell::new(0),
            calls: RefCell::new(None),
            stack: RefCell::new(Vec::new()),
            objs: RefCell::new(Vec::new()),
            scopes: files.iter().map(|_| RefCell::new(None)).collect(),
            checking,
            deciding: Cell::new(false),
            named: RefCell::new(HashMap::new()),
            named_depth: Cell::new(0),
        }
    }
}

/// 문서 하나의 평가 상태
struct DocSlot<'a> {
    node: &'a Node,
    label: Option<&'a str>,
    file: usize,
    /// 최상위 값 (맵이면 지연 맵)
    root: RefCell<State<Val<'a>>>,
    schemas: &'a [SchemaBlock],
    asserts: RefCell<schema::Asserts>,
    /// 단언을 검사했는지
    checked: Cell<bool>,
}

struct Ev<'a, 'c> {
    /// 파일 번호 → (이름, 원문)
    files: Vec<(Option<&'a str>, &'a str)>,
    ctx: &'c Context,
    /// 모든 파일의 문서
    docs: Vec<DocSlot<'a>>,
    /// 파일 번호 → 그 파일의 문서 번호들
    file_docs: Vec<Range<usize>>,
    /// (파일 번호, 레이블) → 문서 번호
    labels: HashMap<(usize, &'a str), usize>,
    edges: &'a HashMap<(usize, String), usize>,
    /// 지금 평가 중인 값이 속한 문서
    cur_doc: Cell<usize>,
    /// 지금 호출 중인 함수들
    calls: RefCell<Calls>,
    /// 지금 계산 중인 키 경로들 (순환 참조 표시용)
    stack: RefCell<Vec<String>>,
    /// 만든 맵 전부. 끝나면 캐시를 비워 Rc 순환을 끊는다.
    objs: RefCell<Vec<Rc<Obj<'a>>>>,
    /// 파일 번호 → 파일 전체에 유효한 단언 (플레이스홀더, 호스트 함수)
    scopes: Vec<RefCell<Option<Rc<schema::FileScope>>>>,
    /// 오류를 모두 모으는 검사 중이면 그 상태
    checking: Option<check::Checking<'a>>,
    /// `match` 의 갈래를 고르는 중. 모르는 값이 있으면 맞는 것으로 치지 않는다.
    deciding: Cell<bool>,
    /// (정한 파일, 이름) → `$$let` 의 타입
    named: RefCell<HashMap<(usize, String), Rc<schema::Ty>>>,
    /// 이름 붙인 타입을 따라 들어간 깊이
    named_depth: Cell<usize>,
}

impl Drop for Ev<'_, '_> {
    fn drop(&mut self) {
        for d in &self.docs {
            *d.root.borrow_mut() = State::Todo;
        }
        for o in self.objs.borrow().iter() {
            o.vals.borrow_mut().clear();
            o.dyns.borrow_mut().clear();
            o.limited.borrow_mut().clear();
        }
    }
}

impl<'a> Ev<'a, '_> {
    fn err(&self, span: Span, msg: impl Into<String>) -> Error {
        let (name, src) = self.files[span.file];
        let e = Error::at(src, span.start, msg);
        match name {
            Some(n) => e.with_file(n),
            None => e,
        }
    }

    fn file_name(&self, file: usize) -> &str {
        self.files[file].0.unwrap_or("(원본)")
    }

    fn cycle(&self, path: String, span: Span) -> Error {
        let mut chain = self.stack.borrow().clone();
        chain.push(path);
        self.err(span, "순환 참조입니다").with_chain(chain)
    }

    fn cur_path(&self) -> String {
        self.stack.borrow().last().cloned().unwrap_or_default()
    }

    // ── 지연 맵 ────────────────────────────────────────────────

    fn new_obj(
        &self,
        entries: &'a [Entry],
        env: Env<'a>,
        parent: Option<Rc<Obj<'a>>>,
        path: String,
    ) -> Rc<Obj<'a>> {
        let mut literal = HashMap::new();
        let mut hidden = HashMap::new();
        for (i, e) in entries.iter().enumerate() {
            match e {
                Entry::Pair {
                    key: Key::Name(k, _),
                    ..
                } => {
                    literal.insert(k.as_str(), i);
                }
                Entry::Hidden { key, span } => {
                    hidden.insert(key.as_str(), *span);
                }
                _ => {}
            }
        }
        let n = entries.len();
        let o = Rc::new(Obj {
            entries,
            doc: self.cur_doc.get(),
            env,
            parent,
            path,
            calls: self.calls.borrow().clone(),
            literal,
            hidden,
            vals: RefCell::new((0..n).map(|_| State::Todo).collect()),
            dyns: RefCell::new((0..n).map(|_| State::Todo).collect()),
            limits: RefCell::new(Vec::new()),
            limited: RefCell::new(HashMap::new()),
        });
        self.objs.borrow_mut().push(o.clone());
        o
    }

    fn obj_val(&self, o: &Rc<Obj<'a>>, idx: usize, key: &str, span: Span) -> R<Val<'a>> {
        match &o.vals.borrow()[idx] {
            State::Done(v) => return Ok(v.clone()),
            State::Failed(e) => return Err((**e).clone()),
            State::Busy => return Err(self.cycle(join(&o.path, key), span)),
            State::Todo => {}
        }
        o.vals.borrow_mut()[idx] = State::Busy;
        let Entry::Pair { value, .. } = &o.entries[idx] else {
            unreachable!()
        };
        let prev = self.cur_doc.replace(o.doc);
        let prev_calls = self.calls.replace(o.calls.clone());
        self.stack.borrow_mut().push(join(&o.path, key));
        let v = self.eval(value, &o.env, &Some(o.clone()));
        self.cur_doc.set(prev);
        *self.calls.borrow_mut() = prev_calls;
        self.stack.borrow_mut().pop();
        o.vals.borrow_mut()[idx] = match &v {
            Ok(v) => State::Done(v.clone()),
            Err(e) => State::Failed(Box::new(e.clone())),
        };
        v
    }

    fn obj_dyn(&self, o: &Rc<Obj<'a>>, idx: usize) -> R<Dyn<'a>> {
        let node = match &o.entries[idx] {
            Entry::Spread(n) => n,
            Entry::Pair {
                key: Key::Computed(n),
                ..
            } => n,
            _ => unreachable!("펼치기와 계산된 키만 따로 계산한다"),
        };
        match &o.dyns.borrow()[idx] {
            State::Done(d) => return Ok(d.clone()),
            State::Failed(e) => return Err((**e).clone()),
            State::Busy => return Err(self.cycle(join(&o.path, "(…)"), node.span)),
            State::Todo => {}
        }
        o.dyns.borrow_mut()[idx] = State::Busy;
        let prev = self.cur_doc.replace(o.doc);
        let prev_calls = self.calls.replace(o.calls.clone());
        let cur = Some(o.clone());
        let v = self.eval(node, &o.env, &cur);
        self.cur_doc.set(prev);
        *self.calls.borrow_mut() = prev_calls;
        let v = v.inspect_err(|e| o.dyns.borrow_mut()[idx] = State::Failed(Box::new(e.clone())))?;
        let d = match (&o.entries[idx], v) {
            (Entry::Spread(_), Val::Map(m)) => Dyn::Spread(Some(m)),
            (Entry::Spread(_), Val::None) => Dyn::Spread(None),
            (Entry::Spread(_), other) => {
                return Err(self.err(
                    node.span,
                    format!(
                        "맵 안에서는 맵만 펼칠 수 있습니다 (받은 값: {})",
                        tname(&other)
                    ),
                ))
            }
            (_, Val::Str(s)) => Dyn::Key(s),
            (_, other) => {
                return Err(self.err(
                    node.span,
                    format!(
                        "계산된 키는 문자열이어야 합니다 (받은 값: {})",
                        tname(&other)
                    ),
                ))
            }
        };
        o.dyns.borrow_mut()[idx] = State::Done(d.clone());
        Ok(d)
    }

    fn obj_get(&self, o: &Rc<Obj<'a>>, key: &str, span: Span) -> R<Option<Val<'a>>> {
        let v = self.obj_get_raw(o, key, span)?;
        match v {
            Some(v) if !o.limits.borrow().is_empty() => self.limit(o, key, v).map(Some),
            v => Ok(v),
        }
    }

    fn obj_get_raw(&self, o: &Rc<Obj<'a>>, key: &str, span: Span) -> R<Option<Val<'a>>> {
        if let Some(&i) = o.literal.get(key) {
            return self.obj_val(o, i, key, span).map(Some);
        }
        if let Some(&at) = o.hidden.get(key) {
            self.check_hidden(o, key, at)?;
            return Ok(None);
        }
        self.obj_get_dyn(o, key, span)
    }

    /// 지운 키가 펼친 맵·계산된 키에 정말 있었는지
    fn check_hidden(&self, o: &Rc<Obj<'a>>, key: &str, at: Span) -> R<()> {
        if self.obj_get_dyn(o, key, at)?.is_none() {
            let path = join(&o.path, key);
            return Err(self.missing(o, &path, at)?);
        }
        Ok(())
    }

    /// 직접 쓴 키를 빼고 펼친 맵·계산된 키에서만 찾는다.
    fn obj_get_dyn(&self, o: &Rc<Obj<'a>>, key: &str, span: Span) -> R<Option<Val<'a>>> {
        for i in (0..o.entries.len()).rev() {
            match &o.entries[i] {
                Entry::Spread(_) => {
                    if let Dyn::Spread(Some(m)) = self.obj_dyn(o, i)? {
                        if let Some(v) = self.map_get(&m, key, span)? {
                            return Ok(Some(v));
                        }
                    }
                }
                Entry::Pair {
                    key: Key::Computed(_),
                    ..
                } => {
                    if let Dyn::Key(k) = self.obj_dyn(o, i)? {
                        if &*k == key {
                            return self.obj_val(o, i, key, span).map(Some);
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(None)
    }

    fn obj_keys(&self, o: &Rc<Obj<'a>>) -> R<Vec<String>> {
        let mut out = self.obj_keys_raw(o)?;
        for (&k, &at) in &o.hidden {
            self.check_hidden(o, k, at)?;
            out.retain(|x| x != k);
        }
        Ok(out)
    }

    /// 패치로 지운 키를 빼기 전의 키 목록
    fn obj_keys_raw(&self, o: &Rc<Obj<'a>>) -> R<Vec<String>> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut push = |k: String, out: &mut Vec<String>| {
            if seen.insert(k.clone()) {
                out.push(k);
            }
        };
        for (i, e) in o.entries.iter().enumerate() {
            match e {
                Entry::Pair {
                    key: Key::Name(k, _),
                    ..
                } => push(k.clone(), &mut out),
                Entry::Pair {
                    key: Key::Computed(_),
                    ..
                } => {
                    if let Dyn::Key(k) = self.obj_dyn(o, i)? {
                        push(k.to_string(), &mut out);
                    }
                }
                Entry::Spread(_) => {
                    if let Dyn::Spread(Some(m)) = self.obj_dyn(o, i)? {
                        for k in self.map_keys(&m)? {
                            push(k, &mut out);
                        }
                    }
                }
                Entry::Mark { .. } | Entry::Let { .. } | Entry::Hidden { .. } => {}
            }
        }
        Ok(out)
    }

    fn map_get(&self, m: &MapRef<'a>, key: &str, span: Span) -> R<Option<Val<'a>>> {
        match m {
            MapRef::Lazy(o) => self.obj_get(o, key, span),
            MapRef::Strict(v) => Ok(v
                .iter()
                .rev()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())),
        }
    }

    fn map_keys(&self, m: &MapRef<'a>) -> R<Vec<String>> {
        match m {
            MapRef::Lazy(o) => self.obj_keys(o),
            MapRef::Strict(v) => Ok(v.iter().map(|(k, _)| k.clone()).collect()),
        }
    }

    /// 비공개(`_`) 키를 뺀 키 목록
    fn public_keys(&self, m: &MapRef<'a>) -> R<Vec<String>> {
        Ok(self
            .map_keys(m)?
            .into_iter()
            .filter(|k| !k.starts_with('_'))
            .collect())
    }

    // ── 결과로 변환 ────────────────────────────────────────────

    fn to_value(&self, v: &Val<'a>) -> R<Value> {
        Ok(match v {
            Val::Null | Val::None => Value::Null,
            Val::Bool(b) => Value::Bool(*b),
            Val::Int(i) => Value::Int(*i),
            Val::Float(f) => Value::Float(*f),
            Val::Str(s) => Value::Str(s.to_string()),
            Val::Fn(f) => return Err(self.fn_out(f, "")),
            Val::List(_) | Val::Map(_) => self.to_value_at(v, &mut Vec::new(), &mut Vec::new())?,
        })
    }

    fn fn_out(&self, f: &Closure<'a>, path: &str) -> Error {
        let at = if path.is_empty() {
            String::new()
        } else {
            format!("{path}: ")
        };
        if let Body::Builtin(name) = f.body {
            return self.err(
                f.span,
                format!("{at}'{name}' 은 내장 함수라 결과 값으로 쓸 수 없습니다. 문자열이면 따옴표로 감싸세요: \"{name}\""),
            );
        }
        self.err(
            f.span,
            format!("{at}함수는 결과 값으로 쓸 수 없습니다. 비공개(_) 키에 두고 (@이름 인자…) 로 호출하세요"),
        )
    }

    /// 값이 자기 자신을 담고 있으면(`a: @b`, `b: { c: @a }`) 끝없이 펼쳐지므로 오류로 막는다.
    fn to_value_at(
        &self,
        v: &Val<'a>,
        path: &mut Vec<String>,
        active: &mut Vec<*const Obj<'a>>,
    ) -> R<Value> {
        Ok(match v {
            Val::List(l) => {
                let mut out = Vec::with_capacity(l.len());
                for (i, x) in l.iter().enumerate() {
                    path.push(i.to_string());
                    out.push(self.to_value_at(x, path, active)?);
                    path.pop();
                }
                Value::List(out)
            }
            Val::Map(m) => {
                let ptr = match m {
                    MapRef::Lazy(o) => Some(Rc::as_ptr(o)),
                    MapRef::Strict(_) => None,
                };
                if let Some(p) = ptr {
                    if active.contains(&p) {
                        let chain = vec![path.join(".")];
                        return Err(Error::new("값이 자기 자신을 담고 있습니다 (순환 참조)")
                            .with_chain(chain));
                    }
                    active.push(p);
                }
                let mut out = Vec::new();
                for k in self.public_keys(m)? {
                    match self.map_get(m, &k, Span::default())? {
                        None | Some(Val::None) => {}
                        Some(x) => {
                            path.push(k.clone());
                            out.push((k, self.to_value_at(&x, path, active)?));
                            path.pop();
                        }
                    }
                }
                if ptr.is_some() {
                    active.pop();
                }
                Value::Map(out)
            }
            Val::Fn(f) => return Err(self.fn_out(f, &path.join("."))),
            other => self.to_value(other)?,
        })
    }

    // ── 평가 ──────────────────────────────────────────────────

    fn eval(&self, node: &'a Node, env: &Env<'a>, cur: &Option<Rc<Obj<'a>>>) -> R<Val<'a>> {
        self.cost(1, node.span)?;
        Ok(match &node.kind {
            NodeKind::Null => Val::Null,
            NodeKind::Bool(b) => Val::Bool(*b),
            NodeKind::Int(i) => Val::Int(*i),
            NodeKind::Float(f) => Val::Float(*f),
            NodeKind::Str(s) => Val::Str(s.as_str().into()),
            NodeKind::List(items) => {
                let mut out = Vec::new();
                let nodes = items.iter().map(|it| {
                    let (Item::Value(n) | Item::Spread(n)) = it;
                    n
                });
                let vals = self.eval_all(nodes, env, cur)?;
                for (it, v) in items.iter().zip(vals) {
                    match it {
                        Item::Value(_) => match v {
                            Val::None => {}
                            v => out.push(v),
                        },
                        Item::Spread(n) => match v {
                            Val::List(l) => out.extend(l.iter().cloned()),
                            Val::None => {}
                            other => {
                                return Err(self.err(
                                    n.span,
                                    format!("리스트 안에서는 리스트만 펼칠 수 있습니다 (받은 값: {})", tname(&other)),
                                ))
                            }
                        },
                    }
                }
                self.cost(out.len(), node.span)?;
                Val::List(Rc::new(out))
            }
            NodeKind::Map(entries) => {
                Val::Map(MapRef::Lazy(self.new_obj(entries, env.clone(), cur.clone(), self.cur_path())))
            }
            NodeKind::Ref(r) => self.resolve_ref(r, cur, node.span)?,
            NodeKind::Param { name, path } => match self.ctx.params.get(name) {
                Some(v) => {
                    let (v, n) = host_path(v, path);
                    self.walk(from_value(v), &path[n..], node.span)?
                }
                None if self.checking.is_some() => return Err(self.unknown(node.span)),
                None => {
                    return Err(self.err(
                        node.span,
                        format!("플레이스홀더 ${name} 가 주어지지 않았습니다 (기본값: (default ${name} 값))"),
                    ))
                }
            },
            NodeKind::Var { name, path } => {
                let builtin = || {
                    let f = FUNCTIONS.iter().find(|f| *f == name && path.is_empty());
                    f.map(|f| self.builtin_value(f, node.span))
                };
                let v = lookup(env, name).or_else(builtin).ok_or_else(|| {
                    if name == "self" {
                        return self.err(
                            node.span,
                            "self(덮기 전 값)는 원본에 있던 키의 패치 값에서만 쓸 수 있습니다",
                        );
                    }
                    self.err(
                        node.span,
                        format!("알 수 없는 이름 '{name}' 입니다. 문자열이면 따옴표로 감싸세요: \"{name}\""),
                    )
                })?;
                self.walk(v, path, node.span)?
            }
            NodeKind::Call { head, args } => self.call(head, args, env, cur, node.span)?,
            NodeKind::Apply { func, args } => {
                let f = match self.eval(func, env, cur)? {
                    Val::Fn(f) => f,
                    other => {
                        return Err(self.err(
                            func.span,
                            format!("함수가 아닌 값은 호출할 수 없습니다 (받은 값: {})", tname(&other)),
                        ))
                    }
                };
                let vals = self.eval_all(args, env, cur)?;
                self.apply(&f, vals, node.span)?
            }
            NodeKind::Match { value, arms } => {
                let v = self.eval(value, env, cur);
                let picked = v.and_then(|v| self.pick(&v, arms, value.span)).map_err(|e| {
                    self.check_branches(e, arms.iter().flat_map(|a| &a.body), env, cur)
                })?;
                match picked {
                    Some(n) => self.eval(n, env, cur)?,
                    None => Val::None,
                }
            }
            NodeKind::Patched(p) => self.patched(p, env, cur)?,
            NodeKind::Invalid => return Err(self.err(node.span, "읽지 못한 값입니다")),
        })
    }

    /// 문서의 최상위 값. 처음 필요할 때 한 번 만든다.
    fn doc_root(&self, i: usize, span: Span) -> R<Val<'a>> {
        let slot = &self.docs[i];
        match &*slot.root.borrow() {
            State::Done(v) => return Ok(v.clone()),
            State::Failed(e) => return Err((**e).clone()),
            State::Busy => {
                let name = slot
                    .label
                    .map_or_else(|| "(레이블 없는 문서)".to_string(), |l| format!("@@{l}"));
                return Err(self.cycle(name, span));
            }
            State::Todo => {}
        }
        *slot.root.borrow_mut() = State::Busy;
        let prev = self.cur_doc.replace(i);
        // 문서는 누가 먼저 참조하든 한 번만 계산하므로 호출 중인 함수와 무관하다
        let prev_calls = self.calls.replace(None);
        let path = slot.label.unwrap_or("").to_string();
        let v = match &slot.node.kind {
            NodeKind::Map(entries) => Ok(Val::Map(MapRef::Lazy(
                self.new_obj(entries, None, None, path),
            ))),
            _ => {
                self.stack.borrow_mut().push(path);
                let v = self.eval(slot.node, &None, &None);
                self.stack.borrow_mut().pop();
                v
            }
        };
        self.cur_doc.set(prev);
        *self.calls.borrow_mut() = prev_calls;
        let v = v.inspect_err(|e| *slot.root.borrow_mut() = State::Failed(Box::new(e.clone())))?;
        *slot.root.borrow_mut() = State::Done(v.clone());
        if !slot.schemas.is_empty() {
            self.doc_asserts(i)?;
            self.set_limits(i);
        }
        Ok(v)
    }

    fn resolve_ref(&self, r: &Ref, cur: &Option<Rc<Obj<'a>>>, span: Span) -> R<Val<'a>> {
        if let Some(label) = &r.doc {
            // 레이블은 지금 맵이 속한 파일 안에서 찾는다
            let d = cur.as_ref().map_or(self.cur_doc.get(), |o| o.doc);
            let file = self.docs[d].file;
            let i = *self.labels.get(&(file, label.as_str())).ok_or_else(|| {
                let mut known: Vec<&str> = self
                    .labels
                    .keys()
                    .filter(|(f, _)| *f == file)
                    .map(|(_, l)| *l)
                    .collect();
                known.sort_unstable();
                let known = if known.is_empty() {
                    "없음".to_string()
                } else {
                    known.join(", ")
                };
                self.err(
                    span,
                    format!("레이블이 '{label}' 인 문서가 없습니다 (있는 레이블: {known})"),
                )
            })?;
            let root = self.doc_root(i, span)?;
            return self.walk(root, &r.path, span);
        }
        let base = match r.up {
            None => {
                let d = cur.as_ref().map_or(self.cur_doc.get(), |o| o.doc);
                if !matches!(self.docs[d].node.kind, NodeKind::Map(_)) {
                    return Err(self.err(
                        span,
                        "문서 최상위가 맵이 아니어서 절대 참조(@이름)를 쓸 수 없습니다",
                    ));
                }
                self.doc_root(d, span)?
            }
            Some(up) => {
                let mut m = cur
                    .clone()
                    .ok_or_else(|| self.err(span, "상대 참조(@.)는 맵 안에서만 쓸 수 있습니다"))?;
                for _ in 0..up {
                    m = m
                        .parent
                        .clone()
                        .ok_or_else(|| self.err(span, "상대 참조가 최상위 맵을 넘어갑니다"))?;
                }
                Val::Map(MapRef::Lazy(m))
            }
        };
        self.walk(base, &r.path, span)
    }

    fn walk(&self, v: Val<'a>, path: &[Seg], span: Span) -> R<Val<'a>> {
        let mut v = v;
        for seg in path {
            v = match (&v, seg) {
                (Val::Map(m), Seg::Key(k)) => self
                    .map_get(m, k, span)?
                    .ok_or_else(|| self.err(span, format!("키 '{k}' 가 없습니다")))?,
                (Val::List(l), Seg::Index(i)) => l.get(*i).cloned().ok_or_else(|| {
                    self.err(
                        span,
                        format!("인덱스 {i} 가 범위를 벗어났습니다 (길이 {})", l.len()),
                    )
                })?,
                (Val::Map(_), Seg::Index(i)) => {
                    return Err(self.err(span, format!("맵에는 숫자 인덱스({i})를 쓸 수 없습니다")))
                }
                (Val::List(_), Seg::Key(k)) => {
                    return Err(self.err(
                        span,
                        format!("리스트에는 키 '{k}' 가 없습니다 (인덱스는 숫자)"),
                    ))
                }
                (other, _) => {
                    return Err(self.err(
                        span,
                        format!("{} 값 안으로는 경로를 따라갈 수 없습니다", tname(other)),
                    ))
                }
            };
        }
        Ok(v)
    }

    fn cond(&self, node: &'a Node, env: &Env<'a>, cur: &Option<Rc<Obj<'a>>>) -> R<bool> {
        match self.eval(node, env, cur)? {
            Val::Bool(b) => Ok(b),
            other => Err(self.err(
                node.span,
                format!("조건은 true/false 여야 합니다 (받은 값: {})", tname(&other)),
            )),
        }
    }

    fn var_name(node: &'a Node) -> Option<&'a str> {
        match &node.kind {
            NodeKind::Var { name, path } if path.is_empty() => Some(name),
            _ => None,
        }
    }

    /// `self` 는 덮기 전 값 전용이라 지역 이름으로 쓸 수 없다
    fn not_self(&self, name: &str, span: Span) -> R<()> {
        if name == "self" {
            return Err(self.err(span, "self 는 예약어라 이름으로 쓸 수 없습니다"));
        }
        Ok(())
    }

    fn call(
        &self,
        head: &'a str,
        args: &'a [Node],
        env: &Env<'a>,
        cur: &Option<Rc<Obj<'a>>>,
        span: Span,
    ) -> R<Val<'a>> {
        let arity = |n: usize, usage: &str| -> R<()> {
            if args.len() == n {
                Ok(())
            } else {
                Err(self.err(span, format!("사용법: {usage}")))
            }
        };
        // 지역 이름에 묶인 함수가 내장 이름보다 우선한다
        if let Some(Val::Fn(f)) = lookup(env, head) {
            let vals = self.eval_all(args, env, cur)?;
            return self.apply(&f, vals, span);
        }
        match head {
            "fn" => {
                let usage = "(fn [인자 …] 본문)";
                arity(2, usage)?;
                let NodeKind::List(items) = &args[0].kind else {
                    return Err(self.err(span, format!("사용법: {usage}")));
                };
                let mut params = Vec::new();
                for it in items {
                    let n = match it {
                        Item::Value(n) => n,
                        Item::Spread(n) => {
                            return Err(self.err(n.span, "fn 인자에는 펼치기(...)를 쓸 수 없습니다"))
                        }
                    };
                    let name = Self::var_name(n).ok_or_else(|| {
                        self.err(n.span, "fn 의 인자 자리에는 이름이 와야 합니다")
                    })?;
                    self.not_self(name, n.span)?;
                    if params.contains(&name) {
                        return Err(self.err(n.span, format!("인자 이름 '{name}' 이 겹칩니다")));
                    }
                    params.push(name);
                }
                let name = self.cur_path();
                return Ok(Val::Fn(Rc::new(Closure {
                    name: if name.is_empty() { "(fn)".into() } else { name },
                    params,
                    body: Body::Node(&args[1]),
                    span,
                    env: env.clone(),
                    cur: cur.clone(),
                    doc: cur.as_ref().map_or(self.cur_doc.get(), |o| o.doc),
                    contracts: Vec::new(),
                })));
            }
            "import" => return self.import(args, span),
            "let" => {
                let usage = "(let [이름 값 …] 본문)";
                arity(2, usage)?;
                let NodeKind::List(binds) = &args[0].kind else {
                    return Err(self.err(span, format!("사용법: {usage}")));
                };
                if binds.len() % 2 != 0 {
                    return Err(
                        self.err(args[0].span, "let 바인딩은 이름과 값이 짝을 이뤄야 합니다")
                    );
                }
                let mut e = env.clone();
                for pair in binds.chunks(2) {
                    let (Item::Value(n), Item::Value(v)) = (&pair[0], &pair[1]) else {
                        return Err(
                            self.err(args[0].span, "let 바인딩에는 펼치기(...)를 쓸 수 없습니다")
                        );
                    };
                    let name = Self::var_name(n).ok_or_else(|| {
                        self.err(n.span, "let 의 이름 자리에는 이름이 와야 합니다")
                    })?;
                    self.not_self(name, n.span)?;
                    let val = self.eval(v, &e, cur)?;
                    e = bind(&e, name, val);
                }
                return self.eval(&args[1], &e, cur);
            }
            "if" => {
                arity(3, "(if 조건 참일때 거짓일때)")?;
                let c = self
                    .cond(&args[0], env, cur)
                    .map_err(|e| self.check_branches(e, &args[1..], env, cur))?;
                return self.eval(if c { &args[1] } else { &args[2] }, env, cur);
            }
            "when" => {
                arity(2, "(when 조건 값)")?;
                let c = self
                    .cond(&args[0], env, cur)
                    .map_err(|e| self.check_branches(e, &args[1..], env, cur))?;
                return if c {
                    self.eval(&args[1], env, cur)
                } else {
                    Ok(Val::None)
                };
            }
            "for" => {
                let usage = "(for 이름 in 리스트 본문) 또는 (for 이름 in 리스트 where 조건 본문)";
                let bad = || self.err(span, format!("사용법: {usage}"));
                let (var, list_n, where_n, body) = match args.len() {
                    4 => (&args[0], &args[2], None, &args[3]),
                    6 if Self::var_name(&args[3]) == Some("where") => {
                        (&args[0], &args[2], Some(&args[4]), &args[5])
                    }
                    _ => return Err(bad()),
                };
                if Self::var_name(&args[1]) != Some("in") {
                    return Err(bad());
                }
                let name = Self::var_name(var).ok_or_else(bad)?;
                self.not_self(name, var.span)?;
                let list = match self.eval(list_n, env, cur)? {
                    Val::List(l) => l,
                    Val::None => Rc::new(Vec::new()),
                    other => {
                        return Err(self.err(
                            list_n.span,
                            format!(
                                "for 는 리스트만 돌 수 있습니다 (받은 값: {})",
                                tname(&other)
                            ),
                        ))
                    }
                };
                let mut out = Vec::new();
                for item in list.iter() {
                    let e = bind(env, name, item.clone());
                    if let Some(w) = where_n {
                        if !self.cond(w, &e, cur)? {
                            continue;
                        }
                    }
                    match self.eval(body, &e, cur)? {
                        Val::None => {}
                        v => out.push(v),
                    }
                }
                return Ok(Val::List(Rc::new(out)));
            }
            "default" => {
                arity(2, "(default $이름 기본값)")?;
                let NodeKind::Param { name: p, path } = &args[0].kind else {
                    return Err(self.err(
                        args[0].span,
                        "default 의 첫 인자는 $플레이스홀더여야 합니다",
                    ));
                };
                return match self.ctx.params.get(p) {
                    Some(v) => {
                        let (v, n) = host_path(v, path);
                        self.walk(from_value(v), &path[n..], args[0].span)
                    }
                    None => {
                        let v = self.eval(&args[1], env, cur)?;
                        self.check_default(p, path, &v, args[1].span, self.file_of(cur))?;
                        Ok(v)
                    }
                };
            }
            "and" | "or" => {
                if args.len() < 2 {
                    return Err(self.err(span, format!("사용법: ({head} 조건 조건 …)")));
                }
                let is_and = head == "and";
                for a in args {
                    let b = self.cond(a, env, cur)?;
                    if b != is_and {
                        return Ok(Val::Bool(b));
                    }
                }
                return Ok(Val::Bool(is_and));
            }
            _ => {}
        }

        let vals = self.eval_all(args, env, cur)?;
        if let Some(v) = self.builtin(head, &vals, args, span)? {
            return Ok(v);
        }
        if let Some(f) = self.ctx.functions.get(head) {
            let contract = self.host_contract(self.file_of(cur), head)?;
            let mut plain = Vec::with_capacity(vals.len());
            for (v, n) in vals.iter().zip(args) {
                if matches!(v, Val::None) {
                    return Err(self.err(n.span, "값 없음(nothing)은 함수 인자로 쓸 수 없습니다"));
                }
                if matches!(v, Val::Fn(_)) {
                    return Err(self.err(n.span, "DaUN 함수는 호스트 함수 인자로 쓸 수 없습니다"));
                }
                plain.push(self.to_value(v)?);
            }
            let fits = match &contract {
                Some(c) => self.check_args(c, head, &vals, span)?,
                None => Vec::new(),
            };
            let v = f(&plain)
                .map(|v| from_value(&v))
                .map_err(|m| self.err(span, format!("{head}: {m}")))?;
            if contract.is_some() {
                self.check_result(&fits, head, &v, span)?;
            }
            return Ok(v);
        }
        if self.checking.is_some() {
            // 앱이 등록할 함수일 수 있다. 단언이 있으면 인자는 검사한다.
            if let Some(c) = self.host_contract(self.file_of(cur), head)? {
                self.check_args(&c, head, &vals, span)?;
            }
            return Err(self.unknown(span));
        }
        Err(self.err(span, format!("알 수 없는 함수 '{head}' 입니다")))
    }

    // ── 함수 ──────────────────────────────────────────────────

    fn apply(&self, f: &Rc<Closure<'a>>, vals: Vec<Val<'a>>, span: Span) -> R<Val<'a>> {
        let mut vals = vals;
        if matches!(f.body, Body::Node(_)) && vals.len() != f.params.len() {
            return Err(self.err(
                span,
                format!(
                    "{} 는 인자 {}개를 받습니다 (받은 인자: {}개)",
                    f.name,
                    f.params.len(),
                    vals.len()
                ),
            ));
        }
        let calls = self.calls.borrow().clone();
        // 재귀 확인: 같은 함수가 이미 호출 중이면 오류 (끝나지 않는 계산을 막는다)
        let mut chain = Vec::new();
        let mut c = &calls;
        while let (Some(fr), Body::Node(body)) = (c, f.body) {
            chain.push(fr.name.clone());
            if std::ptr::eq(fr.body, body) {
                chain.reverse();
                chain.push(f.name.clone());
                return Err(self
                    .err(span, format!("재귀 호출은 쓸 수 없습니다: {}", f.name))
                    .with_chain(chain));
            }
            c = &fr.next;
        }
        // 단언마다 인자에 맞는 함수 타입들
        let mut fits = Vec::with_capacity(f.contracts.len());
        for c in &f.contracts {
            let fit = self.check_args(c, &f.name, &vals, span)?;
            vals = self.limit_args(&fit[0], vals)?;
            fits.push(fit);
        }
        let mut v = match f.body {
            Body::Builtin(name) => self
                .builtin(name, &vals, &[], span)?
                .expect("FUNCTIONS 의 이름은 모두 내장 함수다"),
            Body::Node(body) => {
                let mut env = f.env.clone();
                for (p, v) in f.params.iter().zip(vals) {
                    env = bind(&env, p, v);
                }
                let frame = Some(Rc::new(Frame {
                    body,
                    name: f.name.clone(),
                    next: calls,
                }));
                let prev_calls = self.calls.replace(frame);
                let prev_doc = self.cur_doc.replace(f.doc);
                let v = self.eval(body, &env, &f.cur);
                self.cur_doc.set(prev_doc);
                *self.calls.borrow_mut() = prev_calls;
                v?
            }
        };
        for fit in &fits {
            let ty = self.check_result(fit, &f.name, &v, span)?;
            if let Some(t) = &ty.result {
                v = self.constrain(v, t)?;
            }
        }
        Ok(v)
    }

    /// 이름으로 넘긴 내장 함수
    fn builtin_value(&self, name: &'static str, span: Span) -> Val<'a> {
        Val::Fn(Rc::new(Closure {
            name: name.to_string(),
            params: Vec::new(),
            body: Body::Builtin(name),
            span,
            env: None,
            cur: None,
            doc: self.cur_doc.get(),
            contracts: Vec::new(),
        }))
    }

    /// `map`, `filter`, `fold`, `flatmap`: 함수가 먼저, 리스트가 마지막
    fn list_function(
        &self,
        head: &str,
        v: &[Val<'a>],
        at: &dyn Fn(usize) -> Span,
        span: Span,
    ) -> R<Val<'a>> {
        let usage = match head {
            "fold" => "(fold 함수 처음값 리스트)",
            "map" => "(map 함수 리스트)",
            "filter" => "(filter 함수 리스트)",
            _ => "(flatmap 함수 리스트)",
        };
        let last = if head == "fold" { 2 } else { 1 };
        if v.len() != last + 1 {
            return Err(self.err(span, format!("사용법: {usage}")));
        }
        let Val::Fn(f) = &v[0] else {
            return Err(self.err(
                at(0),
                format!(
                    "{head} 의 첫 인자는 함수여야 합니다 (받은 값: {}). 사용법: {usage}",
                    tname(&v[0])
                ),
            ));
        };
        let list = match &v[last] {
            Val::List(l) => l.clone(),
            Val::None => Rc::new(Vec::new()),
            other => {
                return Err(self.err(
                    at(last),
                    format!(
                        "{head} 의 마지막 인자는 리스트여야 합니다 (받은 값: {}). 사용법: {usage}",
                        tname(other)
                    ),
                ))
            }
        };
        if head == "fold" {
            let mut acc = v[1].clone();
            for x in list.iter() {
                acc = self.apply(f, vec![acc, x.clone()], span)?;
            }
            return Ok(acc);
        }
        let mut out = Vec::new();
        for x in list.iter() {
            match (head, self.apply(f, vec![x.clone()], span)?) {
                ("filter", Val::Bool(true)) => out.push(x.clone()),
                ("filter", Val::Bool(false)) | ("map" | "flatmap", Val::None) => {}
                ("map", y) => out.push(y),
                ("flatmap", Val::List(l)) => out.extend(l.iter().cloned()),
                (_, y) => {
                    let want = if head == "filter" {
                        "true/false"
                    } else {
                        "리스트"
                    };
                    return Err(self.err(
                        at(0),
                        format!(
                            "{head} 에 넘긴 함수는 {want} 를 돌려줘야 합니다 (받은 값: {})",
                            tname(&y)
                        ),
                    ));
                }
            }
        }
        self.cost(out.len(), span)?;
        Ok(Val::List(Rc::new(out)))
    }

    // ── 임포트 ────────────────────────────────────────────────

    fn import(&self, args: &'a [Node], span: Span) -> R<Val<'a>> {
        let usage = "사용법: (import \"경로\") 또는 (import \"경로\" \"레이블\")";
        let path = match args {
            [p] | [p, _] => match &p.kind {
                NodeKind::Str(s) => s,
                _ => return Err(self.err(p.span, "import 의 경로는 문자열 리터럴이어야 합니다")),
            },
            _ => return Err(self.err(span, usage)),
        };
        let f = *self
            .edges
            .get(&(span.file, path.clone()))
            .ok_or_else(|| self.err(span, format!("임포트한 파일을 찾지 못했습니다: {path}")))?;
        let range = self.file_docs[f].clone();
        let name = self.file_name(f);
        let labels = || {
            range
                .clone()
                .map(|i| self.docs[i].label.unwrap_or("(레이블 없음)"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let i = match args.get(1) {
            Some(l) => {
                let NodeKind::Str(l) = &l.kind else {
                    return Err(self.err(l.span, "import 의 레이블은 문자열 리터럴이어야 합니다"));
                };
                if l.starts_with("$$") {
                    return Err(self.err(
                        span,
                        "$$ 블록은 값이 아닙니다. $$ 블록 안에서 ...(import \"경로\" \"$$이름\") 로 가져오세요",
                    ));
                }
                range
                    .clone()
                    .find(|&i| self.docs[i].label == Some(l.as_str()))
                    .ok_or_else(|| {
                        self.err(
                            span,
                            format!(
                                "{name} 에 레이블이 '{l}' 인 문서가 없습니다 (있는 레이블: {})",
                                labels()
                            ),
                        )
                    })?
            }
            None => {
                let public: Vec<usize> = range
                    .clone()
                    .filter(|&i| !self.docs[i].label.is_some_and(|l| l.starts_with('_')))
                    .collect();
                match public[..] {
                    [i] => i,
                    _ => {
                        return Err(self.err(
                            span,
                            format!(
                                "{name} 의 문서가 하나가 아닙니다. (import \"{path}\" \"레이블\") 로 고르세요 (문서: {})",
                                labels()
                            ),
                        ))
                    }
                }
            }
        };
        self.doc_root(i, span)
    }

    // ── 패치 ──────────────────────────────────────────────────

    /// 패치가 덮은 값. `self` 에 덮기 전 값을 묶어 패치 값을 계산한다.
    fn patched(&self, p: &'a Patch, env: &Env<'a>, cur: &Option<Rc<Obj<'a>>>) -> R<Val<'a>> {
        let path = self.cur_path();
        let shown = if path.is_empty() {
            "(문서)"
        } else {
            path.as_str()
        };
        // 펼친 맵·계산된 키 옆에 새로 만드는 키: 그런 키가 이미 있으면 오류
        if let (PatchOp::Add(n), Prev::Spread(key)) = (&p.op, &p.prev) {
            let o = cur.as_ref().expect("펼친 키 패치는 맵 안에 있다");
            if self.obj_get_dyn(o, key, p.span)?.is_some() {
                return Err(self.err(
                    p.span,
                    format!("{shown}: 원본에 이미 있는 키입니다 (+ 는 새 키에만 씁니다)"),
                ));
            }
            return self.eval(n, env, cur);
        }
        // 덮기 전 값. 펼친 키는 원본 맵에 있는지부터 확인한다.
        let prev = match &p.prev {
            Prev::Spread(key) => {
                let o = cur.as_ref().expect("펼친 키 패치는 맵 안에 있다");
                match self.obj_get_dyn(o, key, p.span)? {
                    Some(v) => Some(v),
                    None => return Err(self.missing(o, shown, p.span)?),
                }
            }
            // 모양을 확인할 때도 계산한다
            Prev::Node(n) if p.uses_prev || matches!(p.op, PatchOp::Value(_)) => {
                Some(self.eval(n, env, cur)?)
            }
            Prev::Node(_) => None,
        };
        let env_p = match (&prev, p.uses_prev) {
            (Some(v), true) => bind(env, "self", v.clone()),
            _ => env.clone(),
        };
        Ok(match &p.op {
            PatchOp::Set(n) | PatchOp::Add(n) => self.eval(n, &env_p, cur)?,
            PatchOp::Value(n) => {
                let v = self.eval(n, &env_p, cur)?;
                if let Some(old) = &prev {
                    let (a, b) = (shape_name(old), shape_name(&v));
                    let none = matches!(old, Val::None) || matches!(v, Val::None);
                    if a != b && !none {
                        return Err(self.err(
                            p.span,
                            format!("{shown}: 원본은 {a}인데 패치는 {b}입니다 (통째로 바꾸려면 키 앞에 = 를 붙입니다)"),
                        ));
                    }
                }
                v
            }
            PatchOp::Merge(n) => {
                match &prev {
                    Some(Val::Map(_)) => {}
                    Some(other) => {
                        return Err(self.err(
                            p.span,
                            format!(
                                "{shown}: 원본은 {}인데 패치는 맵입니다 (통째로 바꾸려면 키 앞에 = 를 붙입니다)",
                                shape_name(other)
                            ),
                        ))
                    }
                    None => unreachable!("맵 합치기는 덮기 전 값을 쓴다"),
                }
                self.eval(n, &env_p, cur)?
            }
        })
    }

    /// 펼친 맵·계산된 키에도 없는 키를 패치할 때의 오류
    fn missing(&self, o: &Rc<Obj<'a>>, shown: &str, span: Span) -> R<Error> {
        // 패치가 덧붙인 키는 원본 키가 아니다
        let from_patch = |k: &str| {
            o.literal.get(k).is_some_and(|&i| match &o.entries[i] {
                Entry::Pair { value, .. } => matches!(
                    &value.kind,
                    NodeKind::Patched(q) if matches!(q.prev, Prev::Spread(_))
                ),
                _ => false,
            })
        };
        let mut known: Vec<String> = self
            .obj_keys_raw(o)?
            .into_iter()
            .filter(|k| !from_patch(k) && !o.hidden.contains_key(k.as_str()))
            .collect();
        known.sort_unstable();
        let known = if known.is_empty() {
            "없음".into()
        } else {
            known.join(", ")
        };
        Ok(self.err(
            span,
            format!("{shown}: 원본에 없는 키입니다 (새로 만들려면 키 앞에 + 를 붙입니다)\n  원본에 있는 키: {known}"),
        ))
    }

    // ── 내장 함수 ──────────────────────────────────────────────

    fn num(&self, v: &Val, span: Span) -> R<f64> {
        match v {
            Val::Int(i) => Ok(*i as f64),
            Val::Float(f) => Ok(*f),
            other => Err(self.err(
                span,
                format!("숫자가 와야 합니다 (받은 값: {})", tname(other)),
            )),
        }
    }

    fn float(&self, x: f64, span: Span) -> R<Val<'a>> {
        if x.is_finite() {
            Ok(Val::Float(x))
        } else {
            Err(self.err(span, "계산 결과가 유한한 수가 아닙니다"))
        }
    }

    fn int(&self, x: f64, span: Span) -> R<Val<'a>> {
        // i64 범위: [-2^63, 2^63)
        if (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&x) {
            Ok(Val::Int(x as i64))
        } else {
            Err(self.err(span, "정수 범위(i64)를 벗어났습니다"))
        }
    }

    fn to_str(&self, v: &Val, span: Span) -> R<String> {
        Ok(match v {
            Val::Null => "null".into(),
            Val::Bool(b) => b.to_string(),
            Val::Int(i) => i.to_string(),
            Val::Float(f) => {
                if f.fract() == 0.0 && f.abs() < 1e15 {
                    format!("{f:.1}")
                } else {
                    format!("{f}")
                }
            }
            Val::Str(s) => s.to_string(),
            other => {
                return Err(self.err(
                    span,
                    format!("{} 은 문자열로 바꿀 수 없습니다", tname(other)),
                ))
            }
        })
    }

    fn equal(&self, a: &Val<'a>, b: &Val<'a>) -> R<bool> {
        self.equal_d(a, b, 0)
    }

    fn equal_d(&self, a: &Val<'a>, b: &Val<'a>, depth: usize) -> R<bool> {
        if depth > 256 {
            return Err(Error::new(
                "비교하는 값이 너무 깊거나 자기 자신을 담고 있습니다",
            ));
        }
        Ok(match (a, b) {
            (Val::Int(x), Val::Int(y)) => x == y,
            (Val::Int(_) | Val::Float(_), Val::Int(_) | Val::Float(_)) => {
                self.num(a, Span::default())? == self.num(b, Span::default())?
            }
            (Val::Str(x), Val::Str(y)) => x == y,
            (Val::Bool(x), Val::Bool(y)) => x == y,
            (Val::Null, Val::Null) | (Val::None, Val::None) => true,
            (Val::Fn(_), _) | (_, Val::Fn(_)) => {
                return Err(Error::new("함수는 비교할 수 없습니다"))
            }
            (Val::List(x), Val::List(y)) => {
                if x.len() != y.len() {
                    return Ok(false);
                }
                for (p, q) in x.iter().zip(y.iter()) {
                    if !self.equal_d(p, q, depth + 1)? {
                        return Ok(false);
                    }
                }
                true
            }
            (Val::Map(x), Val::Map(y)) => {
                let kx = self.public_keys(x)?;
                let ky = self.public_keys(y)?;
                if kx.len() != ky.len() {
                    return Ok(false);
                }
                for k in &kx {
                    let (Some(p), Some(q)) = (
                        self.map_get(x, k, Span::default())?,
                        self.map_get(y, k, Span::default())?,
                    ) else {
                        return Ok(false);
                    };
                    if !self.equal_d(&p, &q, depth + 1)? {
                        return Ok(false);
                    }
                }
                true
            }
            _ => false,
        })
    }

    fn builtin(&self, head: &str, v: &[Val<'a>], args: &[Node], span: Span) -> R<Option<Val<'a>>> {
        let at = |i: usize| args.get(i).map_or(span, |n| n.span);
        let need = |n: usize, usage: &str| -> R<()> {
            if v.len() == n {
                Ok(())
            } else {
                Err(self.err(span, format!("사용법: {usage}")))
            }
        };
        let at_least = |n: usize, usage: &str| -> R<()> {
            if v.len() >= n {
                Ok(())
            } else {
                Err(self.err(span, format!("사용법: {usage}")))
            }
        };
        let r = match head {
            "map" | "filter" | "fold" | "flatmap" => self.list_function(head, v, &at, span)?,
            // 바로 부를 때는 `call` 이 앞에서부터 필요한 만큼만 계산한다
            "and" | "or" => {
                at_least(2, &format!("({head} 조건 조건 …)"))?;
                let mut all = Vec::new();
                for (i, x) in v.iter().enumerate() {
                    match x {
                        Val::Bool(b) => all.push(*b),
                        other => {
                            return Err(self.err(
                                at(i),
                                format!(
                                    "조건은 true/false 여야 합니다 (받은 값: {})",
                                    tname(other)
                                ),
                            ))
                        }
                    }
                }
                Val::Bool(if head == "and" {
                    all.iter().all(|b| *b)
                } else {
                    all.iter().any(|b| *b)
                })
            }
            "+" | "*" => {
                at_least(1, &format!("({head} 수 수 …)"))?;
                let mut acc = self.num(&v[0], at(0))?;
                for (i, x) in v.iter().enumerate().skip(1) {
                    let x = self.num(x, at(i))?;
                    acc = if head == "+" { acc + x } else { acc * x };
                }
                self.float(acc, span)?
            }
            "-" => {
                at_least(1, "(- 수) 또는 (- 수 수 …)")?;
                let first = self.num(&v[0], at(0))?;
                if v.len() == 1 {
                    self.float(-first, span)?
                } else {
                    let mut acc = first;
                    for (i, x) in v.iter().enumerate().skip(1) {
                        acc -= self.num(x, at(i))?;
                    }
                    self.float(acc, span)?
                }
            }
            "/" => {
                at_least(2, "(/ 수 수 …)")?;
                let mut acc = self.num(&v[0], at(0))?;
                for (i, x) in v.iter().enumerate().skip(1) {
                    let d = self.num(x, at(i))?;
                    if d == 0.0 {
                        return Err(self.err(at(i), "0 으로 나눌 수 없습니다"));
                    }
                    acc /= d;
                }
                self.float(acc, span)?
            }
            "==" | "!=" => {
                need(2, &format!("({head} 값 값)"))?;
                let eq = self.equal(&v[0], &v[1])?;
                Val::Bool(if head == "==" { eq } else { !eq })
            }
            "<" | "<=" | ">" | ">=" => {
                need(2, &format!("({head} 값 값)"))?;
                let ord = match (&v[0], &v[1]) {
                    (Val::Str(a), Val::Str(b)) => a.cmp(b),
                    (a, b) => {
                        let (x, y) = (self.num(a, at(0))?, self.num(b, at(1))?);
                        x.partial_cmp(&y)
                            .ok_or_else(|| self.err(span, "비교할 수 없는 수입니다"))?
                    }
                };
                use std::cmp::Ordering::*;
                Val::Bool(match head {
                    "<" => ord == Less,
                    "<=" => ord != Greater,
                    ">" => ord == Greater,
                    _ => ord != Less,
                })
            }
            "not" => {
                need(1, "(not 조건)")?;
                match &v[0] {
                    Val::Bool(b) => Val::Bool(!b),
                    other => {
                        return Err(self.err(
                            at(0),
                            format!(
                                "not 에는 true/false 가 와야 합니다 (받은 값: {})",
                                tname(other)
                            ),
                        ))
                    }
                }
            }
            "int" => {
                need(1, "(int 식)")?;
                self.int(self.num(&v[0], at(0))?.trunc(), span)?
            }
            "float" => {
                need(1, "(float 식)")?;
                self.float(self.num(&v[0], at(0))?, span)?
            }
            "bool" => {
                need(1, "(bool 식)")?;
                match &v[0] {
                    Val::Bool(b) => Val::Bool(*b),
                    other => {
                        return Err(self.err(
                            span,
                            format!("결과가 true/false 가 아닙니다 (받은 값: {})", tname(other)),
                        ))
                    }
                }
            }
            "str" => {
                need(1, "(str 식)")?;
                Val::Str(self.to_str(&v[0], at(0))?.into())
            }
            "floor" | "ceil" | "round" => {
                need(1, &format!("({head} 수)"))?;
                let x = self.num(&v[0], at(0))?;
                let y = match head {
                    "floor" => x.floor(),
                    "ceil" => x.ceil(),
                    _ => x.round(),
                };
                self.int(y, span)?
            }
            "div" => {
                need(2, "(div 수 수)")?;
                let (a, b) = (self.num(&v[0], at(0))?, self.num(&v[1], at(1))?);
                if b == 0.0 {
                    return Err(self.err(at(1), "0 으로 나눌 수 없습니다"));
                }
                match (&v[0], &v[1]) {
                    (Val::Int(x), Val::Int(y)) => {
                        let q = x
                            .checked_div(*y)
                            .ok_or_else(|| self.err(span, "정수 범위(i64)를 벗어났습니다"))?;
                        Val::Int(if x % y != 0 && ((*x < 0) != (*y < 0)) {
                            q - 1
                        } else {
                            q
                        })
                    }
                    _ => self.int((a / b).floor(), span)?,
                }
            }
            "mod" => {
                need(2, "(mod 수 수)")?;
                match (&v[0], &v[1]) {
                    (Val::Int(a), Val::Int(b)) => {
                        if *b == 0 {
                            return Err(self.err(at(1), "0 으로 나눌 수 없습니다"));
                        }
                        let mut r = a % b;
                        if r != 0 && (r < 0) != (*b < 0) {
                            r += b;
                        }
                        Val::Int(r)
                    }
                    _ => {
                        let (a, b) = (self.num(&v[0], at(0))?, self.num(&v[1], at(1))?);
                        if b == 0.0 {
                            return Err(self.err(at(1), "0 으로 나눌 수 없습니다"));
                        }
                        self.float(a - b * (a / b).floor(), span)?
                    }
                }
            }
            "min" | "max" => {
                at_least(1, &format!("({head} 수 …)"))?;
                let mut best = 0;
                let mut best_x = self.num(&v[0], at(0))?;
                for (i, x) in v.iter().enumerate().skip(1) {
                    let x = self.num(x, at(i))?;
                    if (head == "min" && x < best_x) || (head == "max" && x > best_x) {
                        best = i;
                        best_x = x;
                    }
                }
                v[best].clone()
            }
            "abs" => {
                need(1, "(abs 수)")?;
                self.float(self.num(&v[0], at(0))?.abs(), span)?
            }
            "len" => {
                need(1, "(len 리스트|맵|문자열)")?;
                Val::Int(match &v[0] {
                    Val::List(l) => l.len() as i64,
                    Val::Map(m) => self.public_keys(m)?.len() as i64,
                    Val::Str(s) => s.chars().count() as i64,
                    other => {
                        return Err(self.err(
                            at(0),
                            format!(
                                "len 은 리스트·맵·문자열에만 쓸 수 있습니다 (받은 값: {})",
                                tname(other)
                            ),
                        ))
                    }
                })
            }
            "range" => {
                need(2, "(range 시작 끝)  — 시작 이상 끝 미만")?;
                let (Val::Int(a), Val::Int(b)) = (&v[0], &v[1]) else {
                    return Err(self.err(span, "range 에는 정수가 와야 합니다"));
                };
                if b.saturating_sub(*a) > RANGE_LIMIT {
                    return Err(
                        self.err(span, format!("range 가 너무 큽니다 (최대 {RANGE_LIMIT}개)"))
                    );
                }
                Val::List(Rc::new((*a..*b).map(Val::Int).collect()))
            }
            "keys" => {
                need(1, "(keys 맵)")?;
                let Val::Map(m) = &v[0] else {
                    return Err(self.err(
                        at(0),
                        format!("keys 에는 맵이 와야 합니다 (받은 값: {})", tname(&v[0])),
                    ));
                };
                Val::List(Rc::new(
                    self.public_keys(m)?
                        .into_iter()
                        .map(|k| Val::Str(k.into()))
                        .collect(),
                ))
            }
            "get" => {
                at_least(2, "(get 값 키 …)")?;
                let mut cur = v[0].clone();
                for (i, k) in v.iter().enumerate().skip(1) {
                    let seg = match k {
                        Val::Str(s) => Seg::Key(s.to_string()),
                        Val::Int(n) if *n >= 0 => Seg::Index(*n as usize),
                        other => {
                            return Err(self.err(
                                at(i),
                                format!(
                                    "get 의 키는 문자열이나 0 이상 정수여야 합니다 (받은 값: {})",
                                    tname(other)
                                ),
                            ))
                        }
                    };
                    cur = self.walk(cur, std::slice::from_ref(&seg), at(i))?;
                }
                cur
            }
            "concat" => {
                let items: Vec<(usize, &Val)> = v
                    .iter()
                    .enumerate()
                    .filter(|(_, x)| !matches!(x, Val::None))
                    .collect();
                if items.iter().all(|(_, x)| matches!(x, Val::List(_))) {
                    let mut out = Vec::new();
                    for (_, x) in items {
                        if let Val::List(l) = x {
                            out.extend(l.iter().cloned());
                        }
                    }
                    self.cost(out.len(), span)?;
                    Val::List(Rc::new(out))
                } else if items.iter().all(|(_, x)| matches!(x, Val::Str(_))) {
                    let mut out = String::new();
                    for (_, x) in items {
                        if let Val::Str(s) = x {
                            out.push_str(s);
                        }
                    }
                    self.cost(out.len() / 16, span)?;
                    Val::Str(out.into())
                } else {
                    return Err(self.err(
                        span,
                        "concat 은 리스트끼리 또는 문자열끼리만 이을 수 있습니다",
                    ));
                }
            }
            "merge" => {
                let maps: Vec<(usize, MapRef<'a>)> = match v {
                    [Val::List(l)] => l
                        .iter()
                        .map(|x| match x {
                            Val::Map(m) => Ok((0, m.clone())),
                            other => Err(self.err(
                                at(0),
                                format!(
                                    "merge 할 리스트에는 맵만 와야 합니다 (받은 값: {})",
                                    tname(other)
                                ),
                            )),
                        })
                        .collect::<R<_>>()?,
                    _ => v
                        .iter()
                        .enumerate()
                        .filter(|(_, x)| !matches!(x, Val::None))
                        .map(|(i, x)| match x {
                            Val::Map(m) => Ok((i, m.clone())),
                            other => Err(self.err(
                                at(i),
                                format!("merge 에는 맵이 와야 합니다 (받은 값: {})", tname(other)),
                            )),
                        })
                        .collect::<R<_>>()?,
                };
                let mut out: Vec<(String, Val<'a>)> = Vec::new();
                for (i, m) in maps {
                    for k in self.map_keys(&m)? {
                        let val = self.map_get(&m, &k, at(i))?.unwrap_or(Val::None);
                        match out.iter_mut().find(|(ok, _)| *ok == k) {
                            Some(slot) => slot.1 = val,
                            None => out.push((k, val)),
                        }
                    }
                }
                Val::Map(MapRef::Strict(Rc::new(out)))
            }
            "fmt" => {
                at_least(1, "(fmt \"…{}…\" 값 …)")?;
                let Val::Str(f) = &v[0] else {
                    return Err(self.err(at(0), "fmt 의 첫 인자는 문자열이어야 합니다"));
                };
                let mut out = String::new();
                let mut next = 1;
                let mut chars = f.chars().peekable();
                while let Some(c) = chars.next() {
                    match c {
                        '{' if chars.peek() == Some(&'{') => {
                            chars.next();
                            out.push('{');
                        }
                        '}' if chars.peek() == Some(&'}') => {
                            chars.next();
                            out.push('}');
                        }
                        '{' if chars.peek() == Some(&'}') => {
                            chars.next();
                            let arg = v
                                .get(next)
                                .ok_or_else(|| self.err(span, "fmt 의 {} 보다 값이 적습니다"))?;
                            out.push_str(&self.to_str(arg, at(next))?);
                            next += 1;
                        }
                        c => out.push(c),
                    }
                }
                if next != v.len() {
                    return Err(self.err(span, "fmt 의 {} 보다 값이 많습니다"));
                }
                self.cost(out.len() / 16, span)?;
                Val::Str(out.into())
            }
            _ => return Ok(None),
        };
        Ok(Some(r))
    }
}
