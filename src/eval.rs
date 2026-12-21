//! 구문 트리 → 값.
//!
//! - 맵은 지연 평가한다: 키 값은 처음 필요할 때 한 번 계산하고 저장한다 (키 순서 무관).
//! - 계산 중인 값을 다시 요청하면 순환 참조 오류.
//! - 직접 쓴 키가 항상 펼친(`...`) 키보다 우선한다. 펼친 것끼리는 뒤가 우선.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::ast::*;
use crate::error::Error;
use crate::value::Value;
use crate::Context;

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
}

#[derive(Clone)]
enum Dyn<'a> {
    /// 펼친 맵 (`none` 을 펼치면 None)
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
    literal: HashMap<&'a str, usize>,
    vals: RefCell<Vec<State<Val<'a>>>>,
    dyns: RefCell<Vec<State<Dyn<'a>>>>,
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
        Val::None => "none",
    }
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
    "min", "max", "abs", "len", "range", "keys", "get", "concat", "merge", "fmt",
];

const RANGE_LIMIT: i64 = 1_000_000;

/// 파일의 문서들을 함께 평가한다. 문서 사이 참조(`@@레이블`)를 위해 평가기 하나를 나눠 쓴다.
pub(crate) fn eval_docs(
    ctx: &Context,
    src: &str,
    docs: &[Document],
) -> R<Vec<(Option<String>, Value)>> {
    let ev = Ev {
        src,
        ctx,
        docs: docs
            .iter()
            .map(|d| DocSlot {
                node: &d.body,
                label: d.label.as_deref(),
                root: RefCell::new(State::Todo),
            })
            .collect(),
        labels: docs
            .iter()
            .enumerate()
            .filter_map(|(i, d)| d.label.as_deref().map(|l| (l, i)))
            .collect(),
        cur_doc: Cell::new(0),
        stack: RefCell::new(Vec::new()),
        objs: RefCell::new(Vec::new()),
    };
    let mut out = Vec::new();
    for (i, d) in docs.iter().enumerate() {
        // `_` 레이블 문서는 결과에 나가지 않고, 다른 문서가 참조할 때만 평가된다
        if d.label.as_deref().is_some_and(|l| l.starts_with('_')) {
            continue;
        }
        let v = ev.doc_root(i, d.body.span)?;
        out.push((d.label.clone(), ev.to_value(&v)?));
    }
    Ok(out)
}

/// 문서 하나의 평가 상태
struct DocSlot<'a> {
    node: &'a Node,
    label: Option<&'a str>,
    /// 최상위 값 (맵이면 지연 맵)
    root: RefCell<State<Val<'a>>>,
}

struct Ev<'a, 'c> {
    src: &'a str,
    ctx: &'c Context,
    docs: Vec<DocSlot<'a>>,
    labels: HashMap<&'a str, usize>,
    /// 지금 평가 중인 값이 속한 문서
    cur_doc: Cell<usize>,
    /// 지금 계산 중인 키 경로들 (순환 참조 표시용)
    stack: RefCell<Vec<String>>,
    /// 만든 맵 전부. 끝나면 캐시를 비워 Rc 순환을 끊는다.
    objs: RefCell<Vec<Rc<Obj<'a>>>>,
}

impl Drop for Ev<'_, '_> {
    fn drop(&mut self) {
        for d in &self.docs {
            *d.root.borrow_mut() = State::Todo;
        }
        for o in self.objs.borrow().iter() {
            o.vals.borrow_mut().clear();
            o.dyns.borrow_mut().clear();
        }
    }
}

impl<'a> Ev<'a, '_> {
    fn err(&self, span: Span, msg: impl Into<String>) -> Error {
        Error::at(self.src, span.start, msg)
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
        for (i, e) in entries.iter().enumerate() {
            if let Entry::Pair {
                key: Key::Name(k, _),
                ..
            } = e
            {
                literal.insert(k.as_str(), i);
            }
        }
        let n = entries.len();
        let o = Rc::new(Obj {
            entries,
            doc: self.cur_doc.get(),
            env,
            parent,
            path,
            literal,
            vals: RefCell::new((0..n).map(|_| State::Todo).collect()),
            dyns: RefCell::new((0..n).map(|_| State::Todo).collect()),
        });
        self.objs.borrow_mut().push(o.clone());
        o
    }

    fn obj_val(&self, o: &Rc<Obj<'a>>, idx: usize, key: &str, span: Span) -> R<Val<'a>> {
        match &o.vals.borrow()[idx] {
            State::Done(v) => return Ok(v.clone()),
            State::Busy => return Err(self.cycle(join(&o.path, key), span)),
            State::Todo => {}
        }
        o.vals.borrow_mut()[idx] = State::Busy;
        let Entry::Pair { value, .. } = &o.entries[idx] else {
            unreachable!()
        };
        let prev = self.cur_doc.replace(o.doc);
        self.stack.borrow_mut().push(join(&o.path, key));
        let v = self.eval(value, &o.env, &Some(o.clone()))?;
        self.cur_doc.set(prev);
        self.stack.borrow_mut().pop();
        o.vals.borrow_mut()[idx] = State::Done(v.clone());
        Ok(v)
    }

    fn obj_dyn(&self, o: &Rc<Obj<'a>>, idx: usize) -> R<Dyn<'a>> {
        let node = match &o.entries[idx] {
            Entry::Spread(n) => n,
            Entry::Pair {
                key: Key::Computed(n),
                ..
            } => n,
            Entry::Pair { .. } => unreachable!(),
        };
        match &o.dyns.borrow()[idx] {
            State::Done(d) => return Ok(d.clone()),
            State::Busy => return Err(self.cycle(join(&o.path, "(…)"), node.span)),
            State::Todo => {}
        }
        o.dyns.borrow_mut()[idx] = State::Busy;
        let prev = self.cur_doc.replace(o.doc);
        let cur = Some(o.clone());
        let v = self.eval(node, &o.env, &cur)?;
        self.cur_doc.set(prev);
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
        if let Some(&i) = o.literal.get(key) {
            return self.obj_val(o, i, key, span).map(Some);
        }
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
                Entry::Pair { .. } => {}
            }
        }
        Ok(None)
    }

    fn obj_keys(&self, o: &Rc<Obj<'a>>) -> R<Vec<String>> {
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
            Val::List(_) | Val::Map(_) => self.to_value_at(v, &mut Vec::new(), &mut Vec::new())?,
        })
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
            other => self.to_value(other)?,
        })
    }

    // ── 평가 ──────────────────────────────────────────────────

    fn eval(&self, node: &'a Node, env: &Env<'a>, cur: &Option<Rc<Obj<'a>>>) -> R<Val<'a>> {
        Ok(match &node.kind {
            NodeKind::Null => Val::Null,
            NodeKind::Bool(b) => Val::Bool(*b),
            NodeKind::Int(i) => Val::Int(*i),
            NodeKind::Float(f) => Val::Float(*f),
            NodeKind::Str(s) => Val::Str(s.as_str().into()),
            NodeKind::List(items) => {
                let mut out = Vec::new();
                for it in items {
                    match it {
                        Item::Value(n) => match self.eval(n, env, cur)? {
                            Val::None => {}
                            v => out.push(v),
                        },
                        Item::Spread(n) => match self.eval(n, env, cur)? {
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
                Val::List(Rc::new(out))
            }
            NodeKind::Map(entries) => {
                Val::Map(MapRef::Lazy(self.new_obj(entries, env.clone(), cur.clone(), self.cur_path())))
            }
            NodeKind::Ref(r) => self.resolve_ref(r, cur, node.span)?,
            NodeKind::Param { name, path } => match self.ctx.params.get(name) {
                Some(v) => self.walk(from_value(v), path, node.span)?,
                None => {
                    return Err(self.err(
                        node.span,
                        format!("플레이스홀더 ${name} 가 주어지지 않았습니다 (기본값: (default ${name} 값))"),
                    ))
                }
            },
            NodeKind::Var { name, path } => {
                let v = lookup(env, name).ok_or_else(|| {
                    self.err(
                        node.span,
                        format!("알 수 없는 이름 '{name}' 입니다. 문자열이면 따옴표로 감싸세요: \"{name}\""),
                    )
                })?;
                self.walk(v, path, node.span)?
            }
            NodeKind::Call { head, args } => self.call(head, args, env, cur, node.span)?,
        })
    }

    /// 문서의 최상위 값. 처음 필요할 때 한 번 만든다.
    fn doc_root(&self, i: usize, span: Span) -> R<Val<'a>> {
        let slot = &self.docs[i];
        match &*slot.root.borrow() {
            State::Done(v) => return Ok(v.clone()),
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
        let path = slot.label.unwrap_or("").to_string();
        let v = match &slot.node.kind {
            NodeKind::Map(entries) => {
                Val::Map(MapRef::Lazy(self.new_obj(entries, None, None, path)))
            }
            _ => {
                self.stack.borrow_mut().push(path);
                let v = self.eval(slot.node, &None, &None)?;
                self.stack.borrow_mut().pop();
                v
            }
        };
        self.cur_doc.set(prev);
        *slot.root.borrow_mut() = State::Done(v.clone());
        Ok(v)
    }

    fn resolve_ref(&self, r: &Ref, cur: &Option<Rc<Obj<'a>>>, span: Span) -> R<Val<'a>> {
        if let Some(label) = &r.doc {
            let i = *self.labels.get(label.as_str()).ok_or_else(|| {
                let mut known: Vec<&str> = self.labels.keys().copied().collect();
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
        match head {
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
                    let val = self.eval(v, &e, cur)?;
                    e = bind(&e, name, val);
                }
                return self.eval(&args[1], &e, cur);
            }
            "if" => {
                arity(3, "(if 조건 참일때 거짓일때)")?;
                let c = self.cond(&args[0], env, cur)?;
                return self.eval(if c { &args[1] } else { &args[2] }, env, cur);
            }
            "when" => {
                arity(2, "(when 조건 값)")?;
                return if self.cond(&args[0], env, cur)? {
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
                    Some(v) => self.walk(from_value(v), path, args[0].span),
                    None => self.eval(&args[1], env, cur),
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

        let vals: Vec<Val<'a>> = args
            .iter()
            .map(|a| self.eval(a, env, cur))
            .collect::<R<_>>()?;
        if let Some(v) = self.builtin(head, &vals, args, span)? {
            return Ok(v);
        }
        if let Some(f) = self.ctx.functions.get(head) {
            let mut plain = Vec::with_capacity(vals.len());
            for (v, n) in vals.iter().zip(args) {
                if matches!(v, Val::None) {
                    return Err(self.err(n.span, "값 없음(none)은 함수 인자로 쓸 수 없습니다"));
                }
                plain.push(self.to_value(v)?);
            }
            return f(&plain)
                .map(|v| from_value(&v))
                .map_err(|m| self.err(span, format!("{head}: {m}")));
        }
        Err(self.err(span, format!("알 수 없는 함수 '{head}' 입니다")))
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
                    Val::List(Rc::new(out))
                } else if items.iter().all(|(_, x)| matches!(x, Val::Str(_))) {
                    let mut out = String::new();
                    for (_, x) in items {
                        if let Val::Str(s) = x {
                            out.push_str(s);
                        }
                    }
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
                Val::Str(out.into())
            }
            _ => return Ok(None),
        };
        Ok(Some(r))
    }
}
