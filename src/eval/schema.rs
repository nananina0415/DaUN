//! 스키마 단언(`$$` 블록) 검사.
//!
//! - 단언은 문서마다 모은다. 조건·반복에 달린 단언은 조건을 계산해야 알 수 있으므로,
//!   그렇지 않은 단언을 먼저 유효하게 하고 나서 조건을 계산한다.
//! - 문서의 키는 문서를 쓸 때, 플레이스홀더는 파일을 쓸 때 검사한다.
//! - 함수는 값을 보고 검사할 수 없으므로 함수에 단언을 걸어 두고 부를 때마다 검사한다.
//!   맵은 지연 평가하므로, 함수가 들어 있는 맵에는 경로와 타입을 적어 두고 꺼낼 때 건다.

use std::fmt;

use super::*;

/// 함수에 걸린 단언 하나. 여럿이면 (`fn(…) -> … | fn(…) -> …`) 그중 하나에 맞으면 된다.
pub(super) type Contract = Rc<Vec<Rc<FnTy>>>;

/// 조건을 모두 계산한 스키마
#[derive(Debug, PartialEq)]
pub(super) enum Ty {
    Basic(BasicType),
    Literal(Literal),
    Map {
        fields: Vec<FieldTy>,
        /// 적지 않은 키도 허용
        open: bool,
    },
    List(Box<Ty>),
    Union(Vec<Ty>),
    Nullable(Box<Ty>),
    Fn(Rc<FnTy>),
    /// `$$let` 의 이름. 정한 파일 기준으로 찾는다.
    Named {
        name: String,
        file: usize,
    },
}

/// 이름 붙인 타입을 따라 들어갈 수 있는 깊이
const NAMED_DEPTH: usize = 200;

#[derive(Debug, PartialEq)]
pub(super) struct FieldTy {
    name: String,
    optional: bool,
    ty: Rc<Ty>,
}

#[derive(Debug, PartialEq)]
pub(super) struct FnTy {
    required: Vec<Ty>,
    optional: Vec<Ty>,
    rest: Option<Ty>,
    /// `None`: 결과가 `!` 뿐
    pub result: Option<Ty>,
    /// 결과가 `nothing` 일 수 있다
    nothing: bool,
}

impl FnTy {
    fn arg(&self, i: usize) -> Option<&Ty> {
        self.required
            .iter()
            .chain(&self.optional)
            .nth(i)
            .or(self.rest.as_ref())
    }

    fn args(&self) -> impl Iterator<Item = &Ty> {
        self.required.iter().chain(&self.optional).chain(&self.rest)
    }

    fn accepts_len(&self, n: usize) -> bool {
        n >= self.required.len()
            && (self.rest.is_some() || n <= self.required.len() + self.optional.len())
    }

    fn len_text(&self) -> String {
        let (min, max) = (
            self.required.len(),
            self.required.len() + self.optional.len(),
        );
        match self.rest {
            Some(_) => format!("{min}개 이상"),
            None if min == max => format!("{min}개"),
            None => format!("{min}~{max}개"),
        }
    }
}

impl Ty {
    fn has_fn(&self) -> bool {
        match self {
            // `$$let` 에는 함수 타입을 쓸 수 없다
            Ty::Basic(_) | Ty::Literal(_) | Ty::Named { .. } => false,
            Ty::Map { fields, .. } => fields.iter().any(|f| f.ty.has_fn()),
            Ty::List(t) | Ty::Nullable(t) => t.has_fn(),
            Ty::Union(all) => all.iter().any(Ty::has_fn),
            Ty::Fn(_) => true,
        }
    }

    /// 함수 타입이거나 함수 타입만 `|` 로 묶은 것
    fn fn_types(&self) -> Option<Vec<Rc<FnTy>>> {
        match self {
            Ty::Fn(f) => Some(vec![f.clone()]),
            Ty::Union(all) => {
                let each: Option<Vec<_>> = all.iter().map(Ty::fn_types).collect();
                Some(each?.into_iter().flatten().collect())
            }
            _ => None,
        }
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ty::Basic(t) => f.write_str(t.name()),
            Ty::Named { name, .. } => f.write_str(name),
            Ty::Literal(l) => write!(f, "{l}"),
            Ty::Map { fields, open } => {
                let mut all: Vec<String> = fields
                    .iter()
                    .map(|x| {
                        let mark = if x.optional { "?" } else { "" };
                        format!("{}{mark}: {}", seg_text(&x.name), x.ty)
                    })
                    .collect();
                if *open {
                    all.push("...".into());
                }
                if all.is_empty() {
                    return f.write_str("{}");
                }
                write!(f, "{{ {} }}", all.join(", "))
            }
            Ty::List(t) => write!(f, "[{t}]"),
            Ty::Nullable(t) if matches!(**t, Ty::Union(_) | Ty::Fn(_)) => write!(f, "({t})?"),
            Ty::Nullable(t) => write!(f, "{t}?"),
            Ty::Union(all) => {
                for (i, t) in all.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" | ")?;
                    }
                    match t {
                        Ty::Fn(_) => write!(f, "({t})")?,
                        _ => write!(f, "{t}")?,
                    }
                }
                Ok(())
            }
            Ty::Fn(t) => {
                let list = |l: &[Ty]| l.iter().map(Ty::to_string).collect::<Vec<_>>().join(", ");
                write!(f, "fn({}", list(&t.required))?;
                if !t.optional.is_empty() {
                    write!(f, "; {}", list(&t.optional))?;
                }
                if let Some(r) = &t.rest {
                    let sep = if t.required.is_empty() && t.optional.is_empty() {
                        ""
                    } else {
                        ", "
                    };
                    write!(f, "{sep}...[{r}]")?;
                }
                f.write_str(") -> ")?;
                match (&t.result, t.nothing) {
                    (Some(r), true) => write!(f, "{r} | !"),
                    (Some(r), false) => write!(f, "{r}"),
                    (None, _) => f.write_str("!"),
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Target {
    /// 문서 최상위부터의 경로
    Path(Vec<Seg>),
    Param(String, Vec<Seg>),
    Host(String),
}

#[derive(Debug)]
pub(super) struct Assert {
    target: Target,
    ty: Rc<Ty>,
    /// 대상을 쓴 자리
    span: Span,
}

/// 문서 하나의 단언들
#[derive(Default)]
pub(super) struct Asserts {
    state: Progress,
    list: Rc<Vec<Assert>>,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Progress {
    #[default]
    Todo,
    /// 조건 없는 단언만 모았다 (조건을 계산하는 중)
    Partial,
    Done,
}

/// 파일 전체에 유효한 단언들
#[derive(Default)]
pub(super) struct FileScope {
    /// 이름, 경로, 타입, 단언 자리
    params: Vec<(String, Vec<Seg>, Rc<Ty>, Span)>,
    hosts: HashMap<String, Contract>,
}

/// 계산한 스키마 항목 하나
struct Field {
    target: Target,
    optional: bool,
    ty: Rc<Ty>,
    span: Span,
    /// 직접 쓴 키인지 (펼친 키와 계산된 키보다 우선한다)
    direct: bool,
}

/// 우선순위에 맞게 항목을 넣는다: 직접 쓴 키가 우선, 나머지는 뒤가 우선
fn put(out: &mut Vec<Field>, f: Field) {
    match out.iter_mut().find(|x| x.target == f.target) {
        Some(old) if old.direct && !f.direct => {}
        Some(old) => *old = f,
        None => out.push(f),
    }
}

/// 값이 스키마에 맞지 않는 자리와 이유
struct Mismatch {
    path: Vec<Seg>,
    message: String,
}

fn seg_text(k: &str) -> String {
    let ident = k
        .bytes()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
    if ident {
        k.to_string()
    } else {
        format!("{k:?}")
    }
}

/// `label.a.0.b`
fn path_text(base: &str, path: &[Seg]) -> String {
    path.iter().fold(base.to_string(), |p, s| match s {
        Seg::Key(k) => join(&p, &seg_text(k)),
        Seg::Index(i) => join(&p, &i.to_string()),
    })
}

/// 계산된 키의 문자열을 경로로 읽는다. 따옴표 안의 점은 경로를 나누지 않는다.
fn split_path(s: &str) -> Option<Vec<Seg>> {
    let mut out = Vec::new();
    let mut rest = s;
    loop {
        let (seg, tail) = if let Some(q) = rest.strip_prefix('"') {
            let end = q.find('"')?;
            (Seg::Key(q[..end].to_string()), &q[end + 1..])
        } else {
            let end = rest.find('.').unwrap_or(rest.len());
            let w = &rest[..end];
            if w.is_empty() {
                return None;
            }
            let seg = match w.parse() {
                Ok(i) if !out.is_empty() && w.bytes().all(|c| c.is_ascii_digit()) => Seg::Index(i),
                _ => Seg::Key(w.to_string()),
            };
            (seg, &rest[end..])
        };
        out.push(seg);
        if tail.is_empty() {
            return Some(out);
        }
        rest = tail.strip_prefix('.')?;
    }
}

/// 조건·반복·계산된 키가 있어 계산해야 알 수 있는 항목인지
fn entry_dynamic(e: &SchemaEntry) -> bool {
    match e {
        SchemaEntry::Field { key, schema, .. } => {
            matches!(key, SchemaKey::Computed(_)) || schema_dynamic(schema)
        }
        SchemaEntry::Spread(s) => spread_dynamic(s),
        SchemaEntry::Open(_) => false,
    }
}

fn spread_dynamic(s: &SchemaSpread) -> bool {
    match s {
        SchemaSpread::Entries(e) => e.iter().any(entry_dynamic),
        // 임포트한 블록 안의 항목은 그 블록을 모을 때 가린다
        SchemaSpread::Import(_) => false,
        SchemaSpread::Merge(all) => all.iter().any(spread_dynamic),
        SchemaSpread::When(..) | SchemaSpread::If(..) | SchemaSpread::For { .. } => true,
    }
}

fn schema_dynamic(s: &SchemaNode) -> bool {
    match &s.kind {
        SchemaKind::Type(_)
        | SchemaKind::Named(_)
        | SchemaKind::Literal(_)
        | SchemaKind::Nothing
        | SchemaKind::Invalid => false,
        SchemaKind::Map(e) => e.iter().any(entry_dynamic),
        SchemaKind::List(a) | SchemaKind::Nullable(a) => schema_dynamic(a),
        SchemaKind::Union(all) => all.iter().any(schema_dynamic),
        SchemaKind::Fn(f) => f
            .required
            .iter()
            .chain(&f.optional)
            .chain(&f.rest)
            .chain([&f.result])
            .any(schema_dynamic),
        SchemaKind::When(..) | SchemaKind::If(..) => true,
    }
}

/// 노드에서 `$name` 을 처음 쓴 자리
fn find_param(n: &Node, name: &str) -> Option<Span> {
    let entry = |e: &Entry| match e {
        Entry::Pair { key, value } => match key {
            Key::Computed(k) => find_param(k, name).or_else(|| find_param(value, name)),
            Key::Name(..) => find_param(value, name),
        },
        Entry::Spread(v) | Entry::Let { value: v, .. } => find_param(v, name),
        Entry::Mark { value, .. } => value.as_ref().and_then(|v| find_param(v, name)),
        Entry::Hidden { .. } => None,
    };
    match &n.kind {
        NodeKind::Param { name: p, .. } => (p == name).then_some(n.span),
        NodeKind::List(items) => items.iter().find_map(|it| {
            let (Item::Value(v) | Item::Spread(v)) = it;
            find_param(v, name)
        }),
        NodeKind::Map(entries) => entries.iter().find_map(entry),
        NodeKind::Call { args, .. } => args.iter().find_map(|a| find_param(a, name)),
        NodeKind::Apply { func, args } => {
            find_param(func, name).or_else(|| args.iter().find_map(|a| find_param(a, name)))
        }
        NodeKind::Match { value, arms } => find_param(value, name).or_else(|| {
            let mut all = arms.iter().flat_map(|a| &a.body);
            all.find_map(|b| find_param(b, name))
        }),
        NodeKind::Patched(p) => {
            let (PatchOp::Set(v) | PatchOp::Value(v) | PatchOp::Merge(v) | PatchOp::Add(v)) = &p.op;
            find_param(v, name).or_else(|| match &p.prev {
                Prev::Node(n) if p.uses_prev => find_param(n, name),
                _ => None,
            })
        }
        _ => None,
    }
}

/// 경로를 따라갈 수 있는 데까지 가서 그 값을 쓴 자리. 식으로 만든 값은 그 식의 자리.
fn locate(node: &Node, path: &[Seg]) -> Span {
    let Some((seg, rest)) = path.split_first() else {
        return node.span;
    };
    let next = match (&node.kind, seg) {
        (NodeKind::Map(entries), Seg::Key(k)) => entries.iter().find_map(|e| match e {
            Entry::Pair {
                key: Key::Name(n, _),
                value,
            } if n == k => Some(value),
            _ => None,
        }),
        (NodeKind::List(items), Seg::Index(i)) => {
            let plain = items
                .iter()
                .take(i + 1)
                .all(|x| matches!(x, Item::Value(_)));
            match items.get(*i) {
                Some(Item::Value(v)) if plain => Some(v),
                _ => None,
            }
        }
        _ => None,
    };
    next.map_or(node.span, |n| locate(n, rest))
}

/// 오류에 보이는 값
fn show(v: &Val) -> String {
    match v {
        Val::Bool(b) => format!("bool {b}"),
        Val::Int(i) => format!("int {i}"),
        Val::Float(x) => format!("float {x:?}"),
        Val::Str(s) if s.chars().count() <= 40 => format!("str {s:?}"),
        other => tname(other).to_string(),
    }
}

impl<'a> Ev<'a, '_> {
    /// 지금 식이 속한 파일
    pub(super) fn file_of(&self, cur: &Option<Rc<Obj<'a>>>) -> usize {
        let d = cur.as_ref().map_or(self.cur_doc.get(), |o| o.doc);
        self.docs[d].file
    }

    /// `파일:줄:칸`
    fn place(&self, span: Span) -> String {
        let e = self.err(span, "");
        match e.file {
            Some(f) => format!("{f}:{}:{}", e.line, e.column),
            None => format!("{}:{}", e.line, e.column),
        }
    }

    // ── 단언 모으기 ────────────────────────────────────────────

    /// 문서의 단언들. 조건을 계산하는 중에 다시 부르면 조건 없는 단언만 돌려준다.
    pub(super) fn doc_asserts(&self, i: usize) -> R<Rc<Vec<Assert>>> {
        let slot = &self.docs[i];
        {
            let a = slot.asserts.borrow();
            if a.state != Progress::Todo {
                return Ok(a.list.clone());
            }
        }
        let list = self.collect(i, true)?;
        *slot.asserts.borrow_mut() = Asserts {
            state: Progress::Partial,
            list: Rc::new(list),
        };
        self.set_limits(i);
        let list = Rc::new(self.collect(i, false)?);
        *slot.asserts.borrow_mut() = Asserts {
            state: Progress::Done,
            list: list.clone(),
        };
        self.set_limits(i);
        Ok(list)
    }

    fn collect(&self, i: usize, only_static: bool) -> R<Vec<Assert>> {
        let mut out = Vec::new();
        for b in self.docs[i].schemas.iter().filter(|b| !b.is_let()) {
            let mut fields = Vec::new();
            self.in_doc(i, || {
                self.entries(&b.entries, &None, true, only_static, &mut fields)
            })?;
            for f in fields {
                out.push(self.to_assert(f)?);
            }
        }
        Ok(out)
    }

    /// 다른 문서의 식을 그 문서 기준으로 계산한다
    fn in_doc<T>(&self, doc: usize, f: impl FnOnce() -> R<T>) -> R<T> {
        let prev = self.cur_doc.replace(doc);
        let prev_calls = self.calls.replace(None);
        let r = f();
        self.cur_doc.set(prev);
        *self.calls.borrow_mut() = prev_calls;
        r
    }

    /// 공개 이름의 함수 단언은 호스트 함수에 대한 것이다
    fn to_assert(&self, f: Field) -> R<Assert> {
        let host = match (&f.target, f.ty.fn_types()) {
            (Target::Path(p), Some(types)) => match &p[..] {
                [Seg::Key(k)] if !k.starts_with('_') => Some((k.clone(), types)),
                _ => None,
            },
            _ => None,
        };
        let Some((name, types)) = host else {
            return Ok(Assert {
                target: f.target,
                ty: f.ty,
                span: f.span,
            });
        };
        if RESERVED.contains(&name.as_str()) {
            return Err(self.err(
                f.span,
                format!("'{name}' 은 내장 이름이라 함수 단언을 쓸 수 없습니다"),
            ));
        }
        for t in &types {
            if t.nothing || t.args().chain(&t.result).any(Ty::has_fn) {
                return Err(self.err(
                    f.span,
                    format!("{name}: 호스트 함수는 함수나 nothing(!)을 주고받을 수 없습니다 (DaUN 함수면 이름을 _ 로 시작합니다)"),
                ));
            }
        }
        Ok(Assert {
            target: Target::Host(name),
            ty: f.ty,
            span: f.span,
        })
    }

    /// 항목들을 계산해 `out` 에 넣는다. 적지 않은 키를 허용하면(`...`) true.
    fn entries(
        &self,
        entries: &'a [SchemaEntry],
        env: &Env<'a>,
        top: bool,
        only_static: bool,
        out: &mut Vec<Field>,
    ) -> R<bool> {
        let mut open = false;
        for e in entries {
            if only_static && entry_dynamic(e) {
                continue;
            }
            match e {
                SchemaEntry::Open(_) => open = true,
                SchemaEntry::Spread(s) => {
                    let mut inner = Vec::new();
                    open |= self.spread(s, env, top, only_static, &mut inner)?;
                    for mut f in inner {
                        f.direct = false;
                        put(out, f);
                    }
                }
                SchemaEntry::Field {
                    key,
                    optional,
                    schema,
                    span,
                } => {
                    let Some(ty) = self.ty(schema, env)? else {
                        continue;
                    };
                    let target = match key {
                        SchemaKey::Path(p) => Target::Path(p.clone()),
                        SchemaKey::Param { name, path } => {
                            Target::Param(name.clone(), path.clone())
                        }
                        SchemaKey::Computed(n) => self.computed_target(n, env, top)?,
                    };
                    put(
                        out,
                        Field {
                            target,
                            optional: *optional,
                            ty: Rc::new(ty),
                            span: *span,
                            direct: !matches!(key, SchemaKey::Computed(_)),
                        },
                    );
                }
            }
        }
        Ok(open)
    }

    fn computed_target(&self, n: &'a Node, env: &Env<'a>, top: bool) -> R<Target> {
        let s = match self.eval(n, env, &None)? {
            Val::Str(s) => s,
            other => {
                return Err(self.err(
                    n.span,
                    format!(
                        "계산된 키는 문자열이어야 합니다 (받은 값: {})",
                        tname(&other)
                    ),
                ))
            }
        };
        if !top {
            return Ok(Target::Path(vec![Seg::Key(s.to_string())]));
        }
        let bad = || self.err(n.span, format!("경로로 읽을 수 없습니다: {s:?}"));
        let (param, text) = match s.strip_prefix('$') {
            Some(t) => (true, t),
            None => (false, &*s),
        };
        let mut path = split_path(text).ok_or_else(bad)?;
        if !param {
            return Ok(Target::Path(path));
        }
        match path.remove(0) {
            Seg::Key(name) => Ok(Target::Param(name, path)),
            Seg::Index(_) => Err(bad()),
        }
    }

    fn spread(
        &self,
        s: &'a SchemaSpread,
        env: &Env<'a>,
        top: bool,
        only_static: bool,
        out: &mut Vec<Field>,
    ) -> R<bool> {
        match s {
            SchemaSpread::Entries(e) => self.entries(e, env, top, only_static, out),
            SchemaSpread::When(c, a) => {
                if self.cond(c, env, &None)? {
                    self.spread(a, env, top, only_static, out)
                } else {
                    Ok(false)
                }
            }
            SchemaSpread::If(c, a, b) => {
                let s = if self.cond(c, env, &None)? { a } else { b };
                self.spread(s, env, top, only_static, out)
            }
            SchemaSpread::Merge(all) => {
                let mut open = false;
                for s in all {
                    if only_static && spread_dynamic(s) {
                        continue;
                    }
                    let mut inner = Vec::new();
                    open |= self.spread(s, env, top, only_static, &mut inner)?;
                    for mut f in inner {
                        f.direct = false;
                        put(out, f);
                    }
                }
                Ok(open)
            }
            SchemaSpread::For {
                var,
                list,
                cond,
                body,
                ..
            } => {
                let items = match self.eval(list, env, &None)? {
                    Val::List(l) => l,
                    Val::None => Rc::new(Vec::new()),
                    other => {
                        return Err(self.err(
                            list.span,
                            format!(
                                "for 는 리스트만 돌 수 있습니다 (받은 값: {})",
                                tname(&other)
                            ),
                        ))
                    }
                };
                let mut open = false;
                for item in items.iter() {
                    let e = bind(env, var, item.clone());
                    if let Some(c) = cond {
                        if !self.cond(c, &e, &None)? {
                            continue;
                        }
                    }
                    let mut inner = Vec::new();
                    open |= self.spread(body, &e, top, only_static, &mut inner)?;
                    for mut f in inner {
                        f.direct = false;
                        put(out, f);
                    }
                }
                Ok(open)
            }
            SchemaSpread::Import(n) => {
                let NodeKind::Call { args, .. } = &n.kind else {
                    unreachable!("파서가 import 호출만 넣는다")
                };
                let (NodeKind::Str(path), NodeKind::Str(name)) = (&args[0].kind, &args[1].kind)
                else {
                    unreachable!("파서가 문자열인지 확인한다")
                };
                let f = *self
                    .edges
                    .get(&(n.span.file, path.clone()))
                    .ok_or_else(|| {
                        self.err(n.span, format!("임포트한 파일을 찾지 못했습니다: {path}"))
                    })?;
                let blocks = || {
                    self.file_docs[f]
                        .clone()
                        .flat_map(|d| self.docs[d].schemas.iter().map(move |b| (d, b)))
                        .filter_map(|(d, b)| b.name.as_deref().map(|n| (d, n, b)))
                };
                let Some((d, _, b)) = blocks().find(|(_, n, _)| *n == &name[2..]) else {
                    let known: Vec<String> = blocks().map(|(_, n, _)| format!("$${n}")).collect();
                    let known = if known.is_empty() {
                        "없음".to_string()
                    } else {
                        known.join(", ")
                    };
                    return Err(self.err(
                        n.span,
                        format!(
                            "{} 에 {name} 블록이 없습니다 (있는 블록: {known})",
                            self.file_name(f)
                        ),
                    ));
                };
                self.in_doc(d, || self.entries(&b.entries, &None, top, only_static, out))
            }
        }
    }

    /// 조건이 거짓인 `(when …)` 이면 `None`
    fn ty(&self, s: &'a SchemaNode, env: &Env<'a>) -> R<Option<Ty>> {
        let must = |s: &'a SchemaNode| -> R<Ty> {
            self.ty(s, env)?.ok_or_else(|| {
                self.err(
                    s.span,
                    "조건이 거짓이라 타입이 없습니다 (when 은 키의 스키마 자리에만 쓸 수 있습니다)",
                )
            })
        };
        let all = |l: &'a [SchemaNode]| l.iter().map(must).collect::<R<Vec<Ty>>>();
        Ok(Some(match &s.kind {
            SchemaKind::Type(t) => Ty::Basic(*t),
            SchemaKind::Named(name) => {
                let file = s.span.file;
                if self.named_def(file, name, 0)?.is_none() {
                    return Err(self.err(
                        s.span,
                        format!("타입 '{name}' 이 없습니다 ($$let 에서 이름을 정합니다)"),
                    ));
                }
                Ty::Named {
                    name: name.clone(),
                    file,
                }
            }
            SchemaKind::Literal(t) => Ty::Literal(t.clone()),
            SchemaKind::Invalid => return Err(self.err(s.span, "읽지 못한 스키마입니다")),
            SchemaKind::Map(entries) => {
                let mut fields = Vec::new();
                let open = self.entries(entries, env, false, false, &mut fields)?;
                let fields = fields
                    .into_iter()
                    .map(|f| FieldTy {
                        name: match f.target {
                            Target::Path(mut p) => match p.pop() {
                                Some(Seg::Key(k)) => k,
                                _ => unreachable!("맵 스키마의 키는 이름 하나다"),
                            },
                            _ => unreachable!("$이름 은 블록 바로 아래에만 있다"),
                        },
                        optional: f.optional,
                        ty: f.ty,
                    })
                    .collect();
                Ty::Map { fields, open }
            }
            SchemaKind::List(a) => Ty::List(Box::new(must(a)?)),
            SchemaKind::Nullable(a) => Ty::Nullable(Box::new(must(a)?)),
            SchemaKind::Union(l) => Ty::Union(all(l)?),
            SchemaKind::Fn(f) => {
                let parts: Vec<&SchemaNode> = match &f.result.kind {
                    SchemaKind::Union(l) => l.iter().collect(),
                    _ => vec![&f.result],
                };
                let nothing = parts.iter().any(|p| p.kind == SchemaKind::Nothing);
                let mut results = parts
                    .into_iter()
                    .filter(|p| p.kind != SchemaKind::Nothing)
                    .map(must)
                    .collect::<R<Vec<Ty>>>()?;
                Ty::Fn(Rc::new(FnTy {
                    required: all(&f.required)?,
                    optional: all(&f.optional)?,
                    rest: f.rest.as_ref().map(must).transpose()?,
                    result: match results.len() {
                        0 | 1 => results.pop(),
                        _ => Some(Ty::Union(results)),
                    },
                    nothing,
                }))
            }
            SchemaKind::Nothing => unreachable!("! 는 함수의 결과에서 걸러진다"),
            SchemaKind::When(c, a) => {
                return if self.cond(c, env, &None)? {
                    self.ty(a, env)
                } else {
                    Ok(None)
                }
            }
            SchemaKind::If(c, a, b) => {
                return self.ty(if self.cond(c, env, &None)? { a } else { b }, env)
            }
        }))
    }

    /// `file` 의 `$$let` 에서 `name` 을 정한 자리: (문서, 스키마). 임포트한 `$$let` 도 따라간다.
    fn named_def(
        &self,
        file: usize,
        name: &str,
        depth: usize,
    ) -> R<Option<(usize, &'a SchemaNode)>> {
        for d in self.file_docs[file].clone() {
            for b in self.docs[d].schemas.iter().filter(|b| b.is_let()) {
                for e in &b.entries {
                    match e {
                        SchemaEntry::Field {
                            key: SchemaKey::Path(p),
                            schema,
                            ..
                        } if matches!(&p[..], [Seg::Key(k)] if k == name) => {
                            return Ok(Some((d, schema)));
                        }
                        SchemaEntry::Spread(SchemaSpread::Import(n)) if depth < 16 => {
                            let NodeKind::Call { args, .. } = &n.kind else {
                                continue;
                            };
                            let NodeKind::Str(path) = &args[0].kind else {
                                continue;
                            };
                            let Some(&f) = self.edges.get(&(n.span.file, path.clone())) else {
                                continue;
                            };
                            if let Some(found) = self.named_def(f, name, depth + 1)? {
                                return Ok(Some(found));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        Ok(None)
    }

    /// `$$let` 의 이름이 가리키는 타입. 다른 이름을 그대로 가리키면 끝까지 따라간다.
    fn named_ty(&self, file: usize, name: &str) -> R<Rc<Ty>> {
        let key = (file, name.to_string());
        if let Some(t) = self.named.borrow().get(&key) {
            return Ok(t.clone());
        }
        let mut seen = vec![key.clone()];
        let (mut file, mut name) = (file, name.to_string());
        let ty = loop {
            let (d, s) = self
                .named_def(file, &name, 0)?
                .expect("타입을 만들 때 이름이 있는지 확인했다");
            let ty = self
                .in_doc(d, || self.ty(s, &None))?
                .ok_or_else(|| self.err(s.span, "조건이 거짓이라 타입이 없습니다"))?;
            if ty.has_fn() {
                return Err(self.err(s.span, "$$let 에는 함수 타입을 쓸 수 없습니다"));
            }
            match ty {
                Ty::Named { name: n, file: f } => {
                    if seen.contains(&(f, n.clone())) {
                        return Err(
                            self.err(s.span, format!("타입 '{n}' 이 자기 자신을 가리킵니다"))
                        );
                    }
                    seen.push((f, n.clone()));
                    (file, name) = (f, n);
                }
                other => break Rc::new(other),
            }
        };
        self.named.borrow_mut().insert(key, ty.clone());
        Ok(ty)
    }

    fn file_scope(&self, file: usize) -> R<Rc<FileScope>> {
        if let Some(s) = &*self.scopes[file].borrow() {
            return Ok(s.clone());
        }
        let mut scope = FileScope::default();
        let mut done = true;
        for d in self.file_docs[file].clone() {
            if self.docs[d].schemas.is_empty() {
                continue;
            }
            for a in self.doc_asserts(d)?.iter() {
                match &a.target {
                    Target::Param(name, path) => {
                        scope
                            .params
                            .push((name.clone(), path.clone(), a.ty.clone(), a.span));
                    }
                    Target::Host(name) => {
                        let types = a.ty.fn_types().expect("함수 단언만 호스트 대상이 된다");
                        if let Some(old) = scope.hosts.get(name) {
                            if **old != types {
                                return Err(self.err(
                                    a.span,
                                    format!("호스트 함수 '{name}' 의 단언이 이 파일에 이미 다르게 있습니다"),
                                ));
                            }
                        }
                        scope.hosts.insert(name.clone(), Rc::new(types));
                    }
                    Target::Path(_) => {}
                }
            }
            done &= self.docs[d].asserts.borrow().state == Progress::Done;
        }
        let scope = Rc::new(scope);
        if done {
            *self.scopes[file].borrow_mut() = Some(scope.clone());
        }
        Ok(scope)
    }

    pub(super) fn host_contract(&self, file: usize, name: &str) -> R<Option<Contract>> {
        Ok(self.file_scope(file)?.hosts.get(name).cloned())
    }

    // ── 검사 ──────────────────────────────────────────────────

    /// 파일에서 쓰는 플레이스홀더의 값을 검사한다
    pub(super) fn check_params(&self, file: usize) -> R<()> {
        for (name, path, ty, at) in &self.file_scope(file)?.params {
            let Some(v) = self.ctx.params.get(name) else {
                continue;
            };
            let mut docs = self.file_docs[file].clone();
            let Some(used) = docs.find_map(|d| find_param(self.docs[d].node, name)) else {
                continue;
            };
            self.check_at(from_value(v), path, ty, &format!("${name}"), *at, |_| used)?;
        }
        Ok(())
    }

    /// `(default $name.path 값)` 에서 기본값을 쓸 때: 플레이스홀더의 단언으로 검사한다
    pub(super) fn check_default(
        &self,
        name: &str,
        path: &[Seg],
        v: &Val<'a>,
        span: Span,
        file: usize,
    ) -> R<()> {
        for (n, p, ty, at) in &self.file_scope(file)?.params {
            if let (true, Some(rest)) = (n == name, p.strip_prefix(path)) {
                let base = path_text(&format!("${name}"), path);
                self.check_at(v.clone(), rest, ty, &base, *at, |_| span)?;
            }
        }
        Ok(())
    }

    /// 문서 최상위 키의 단언마다 검사한 결과
    pub(super) fn doc_errors(&self, i: usize) -> Vec<Error> {
        let slot = &self.docs[i];
        let base = slot.label.unwrap_or("");
        let (root, asserts) = match (self.doc_root(i, slot.node.span), self.doc_asserts(i)) {
            (Ok(r), Ok(a)) => (r, a),
            (_, Err(e)) => return vec![e],
            _ => return Vec::new(),
        };
        asserts
            .iter()
            .filter_map(|a| match &a.target {
                Target::Path(p) => self
                    .check_at(root.clone(), p, &a.ty, base, a.span, |at| {
                        locate(slot.node, at)
                    })
                    .err(),
                _ => None,
            })
            .collect()
    }

    /// 문서 최상위 키의 단언을 검사한다
    pub(super) fn check_doc(&self, i: usize) -> R<()> {
        let slot = &self.docs[i];
        if slot.checked.replace(true) || slot.schemas.is_empty() {
            return Ok(());
        }
        let root = self.doc_root(i, slot.node.span)?;
        let base = slot.label.unwrap_or("");
        for a in self.doc_asserts(i)?.iter() {
            if let Target::Path(p) = &a.target {
                self.check_at(root.clone(), p, &a.ty, base, a.span, |at| {
                    locate(slot.node, at)
                })?;
            }
        }
        Ok(())
    }

    /// 다른 문서가 참조하거나 임포트해서 쓴 문서들의 단언. 검사하다가 새로 쓰는 문서도 이어서 검사한다.
    pub(super) fn check_used_docs(&self) -> R<()> {
        let mut files = HashSet::from([0]);
        loop {
            let mut found = false;
            for (i, d) in self.docs.iter().enumerate() {
                let used = matches!(&*d.root.borrow(), State::Done(_));
                if !used || d.checked.get() {
                    continue;
                }
                found = true;
                if files.insert(d.file) {
                    self.check_params(d.file)?;
                }
                self.check_doc(i)?;
            }
            if !found {
                return Ok(());
            }
        }
    }

    /// `root` 에서 `path` 를 따라간 값을 검사한다. 그 자리가 없으면 검사하지 않는다.
    pub(super) fn check_at(
        &self,
        root: Val<'a>,
        path: &[Seg],
        ty: &Ty,
        base: &str,
        assert_at: Span,
        value_at: impl Fn(&[Seg]) -> Span,
    ) -> R<()> {
        let mut v = root;
        for s in path {
            let next = match (&v, s) {
                (Val::Map(m), Seg::Key(k)) => self.map_get(m, k, assert_at)?,
                (Val::Map(m), Seg::Index(i)) => self.map_get(m, &i.to_string(), assert_at)?,
                (Val::List(l), Seg::Index(i)) => l.get(*i).cloned(),
                _ => None,
            };
            match next {
                None | Some(Val::None) => return Ok(()),
                Some(x) => v = x,
            }
        }
        let mut here = path.to_vec();
        if let Some(m) = self.mismatch(&v, ty, &mut here)? {
            return Err(self.err(
                value_at(&m.path),
                format!(
                    "{}: {}\n  단언: {}",
                    path_text(base, &m.path),
                    m.message,
                    self.place(assert_at)
                ),
            ));
        }
        Ok(())
    }

    /// `match`: 값에 맞는 첫 갈래의 식. `None` 이면 `nothing`.
    pub(super) fn pick(&self, v: &Val<'a>, arms: &'a [Arm], span: Span) -> R<Option<&'a Node>> {
        for a in arms {
            let fits = match &a.pattern {
                None => true,
                Some(p) => {
                    let ty = self.ty(p, &None)?.expect("패턴에는 조건식이 없다");
                    let prev = self.deciding.replace(true);
                    let m = self.mismatch(v, &ty, &mut Vec::new());
                    self.deciding.set(prev);
                    m?.is_none()
                }
            };
            if fits {
                return Ok(a.body.as_ref());
            }
        }
        let all = arms.iter().flat_map(|a| &a.pattern);
        let all = all
            .map(|p| Ok(self.ty(p, &None)?.map_or(String::new(), |t| t.to_string())))
            .collect::<R<Vec<_>>>()?;
        Err(self.err(
            span,
            format!(
                "맞는 갈래가 없습니다: {} (갈래: {}). 나머지는 else -> 식 으로 받습니다",
                match v {
                    Val::None => "nothing".to_string(),
                    v => show(v),
                },
                all.join(", ")
            ),
        ))
    }

    /// 값이 스키마에 맞으면 `None`
    fn mismatch(&self, v: &Val<'a>, ty: &Ty, path: &mut Vec<Seg>) -> R<Option<Mismatch>> {
        let no = |path: &[Seg], message: String| {
            Ok(Some(Mismatch {
                path: path.to_vec(),
                message,
            }))
        };
        let expected = |path: &[Seg]| {
            let hint = match (v, ty) {
                (Val::Float(_), Ty::Basic(BasicType::Int)) => " (정수로 바꾸려면 (int …))",
                _ => "",
            };
            no(
                path,
                format!("단언은 {ty} 인데 값은 {} 입니다{hint}", show(v)),
            )
        };
        self.cost(1, Span::default())?;
        match (ty, v) {
            (Ty::Named { name, file }, _) => {
                let t = self.named_ty(*file, name)?;
                let depth = self.named_depth.get();
                if depth >= NAMED_DEPTH {
                    return no(path, format!("타입 {name} 을 너무 깊이 따라 들어갔습니다"));
                }
                self.named_depth.set(depth + 1);
                let m = self.mismatch(v, &t, path);
                self.named_depth.set(depth);
                m
            }
            (Ty::Basic(t), _) if t.name() == tname(v) => Ok(None),
            (Ty::Literal(l), _) => {
                let same = match (l, v) {
                    (Literal::Str(s), Val::Str(x)) => **x == **s,
                    (Literal::Bool(a), Val::Bool(b)) => a == b,
                    // 숫자는 `==` 처럼 수치로 비교한다
                    (Literal::Int(i), Val::Int(_) | Val::Float(_)) => {
                        self.equal(&Val::Int(*i), v)?
                    }
                    (Literal::Float(x), Val::Int(_) | Val::Float(_)) => {
                        self.equal(&Val::Float(*x), v)?
                    }
                    _ => false,
                };
                if same {
                    Ok(None)
                } else {
                    expected(path)
                }
            }
            (Ty::List(t), Val::List(l)) => {
                for (i, x) in l.iter().enumerate() {
                    path.push(Seg::Index(i));
                    let m = self.mismatch(x, t, path)?;
                    path.pop();
                    if m.is_some() {
                        return Ok(m);
                    }
                }
                Ok(None)
            }
            (Ty::Map { fields, open }, Val::Map(m)) => {
                for f in fields {
                    let x = match self.map_get(m, &f.name, Span::default()) {
                        Err(e) if e.unknown && !self.deciding.get() => continue,
                        x => x?,
                    };
                    match x {
                        None | Some(Val::None) if f.optional => {}
                        None | Some(Val::None) => {
                            return no(path, format!("키 '{}' 가 없습니다 (단언: {ty})", f.name))
                        }
                        Some(x) => {
                            path.push(Seg::Key(f.name.clone()));
                            let m = self.mismatch(&x, &f.ty, path)?;
                            path.pop();
                            if m.is_some() {
                                return Ok(m);
                            }
                        }
                    }
                }
                if *open {
                    return Ok(None);
                }
                let keys = match self.public_keys(m) {
                    Err(e) if e.unknown && !self.deciding.get() => return Ok(None),
                    k => k?,
                };
                for k in keys {
                    if fields.iter().any(|f| f.name == k) {
                        continue;
                    }
                    match self.map_get(m, &k, Span::default()) {
                        // 값은 몰라도 키는 있다
                        Err(e) if e.unknown => {}
                        x => {
                            if matches!(x?, None | Some(Val::None)) {
                                continue;
                            }
                        }
                    }
                    path.push(Seg::Key(k));
                    let r = no(
                        path,
                        format!("단언에 없는 키입니다 (단언: {ty}). 다른 키도 허용하려면 단언에 ... 을 넣습니다"),
                    );
                    path.pop();
                    return r;
                }
                Ok(None)
            }
            (Ty::Nullable(_), Val::Null) => Ok(None),
            (Ty::Nullable(t), _) => self.one_of(v, std::slice::from_ref(&**t), path, expected),
            (Ty::Union(all), _) => self.one_of(v, all, path, expected),
            (Ty::Fn(t), Val::Fn(f)) => {
                // 단언대로 부를 수 있어야 하므로 받는 인자 수가 똑같아야 한다
                let n = f.params.len();
                // 내장 함수는 부를 때 인자를 확인한다
                if matches!(f.body, Body::Builtin(_)) {
                    return Ok(None);
                }
                if t.rest.is_none() && t.required.len() == n && t.optional.is_empty() {
                    return Ok(None);
                }
                no(
                    path,
                    format!(
                        "단언은 인자 {}를 받는 함수인데 이 함수는 {n}개를 받습니다 (단언: {ty})",
                        t.len_text()
                    ),
                )
            }
            _ => expected(path),
        }
    }

    /// `all` 중 하나에 맞으면 `None`. 값과 종류가 같은 타입이 하나뿐이면 그 안의 어긋난 자리를 알려 준다.
    fn one_of(
        &self,
        v: &Val<'a>,
        all: &[Ty],
        path: &mut Vec<Seg>,
        expected: impl Fn(&[Seg]) -> R<Option<Mismatch>>,
    ) -> R<Option<Mismatch>> {
        let mut same_kind = Vec::new();
        for t in all {
            let Some(m) = self.mismatch(v, t, path)? else {
                return Ok(None);
            };
            if matches!(
                (t, v),
                (Ty::Map { .. }, Val::Map(_))
                    | (Ty::List(_), Val::List(_))
                    | (Ty::Fn(_), Val::Fn(_))
            ) || m.path.len() > path.len()
            {
                same_kind.push(m);
            }
        }
        match same_kind.len() {
            1 => Ok(same_kind.pop()),
            _ => expected(path),
        }
    }

    // ── 함수 ──────────────────────────────────────────────────

    /// 인자에 맞는 함수 타입들 (하나 이상). 없으면 오류.
    pub(super) fn check_args(
        &self,
        c: &Contract,
        name: &str,
        vals: &[Val<'a>],
        span: Span,
    ) -> R<Vec<Rc<FnTy>>> {
        let mut fits = Vec::new();
        let mut why = String::new();
        for t in c.iter() {
            match self.args_mismatch(t, vals)? {
                None => fits.push(t.clone()),
                Some(m) => why = m,
            }
        }
        if fits.is_empty() {
            let types: Vec<String> = c.iter().map(|t| Ty::Fn(t.clone()).to_string()).collect();
            if c.len() > 1 {
                why = "인자에 맞는 단언이 없습니다".into();
            }
            return Err(self.err(
                span,
                format!("{name}: {why}\n  단언: {}", types.join(" | ")),
            ));
        }
        Ok(fits)
    }

    fn args_mismatch(&self, t: &FnTy, vals: &[Val<'a>]) -> R<Option<String>> {
        if !t.accepts_len(vals.len()) {
            return Ok(Some(format!(
                "인자 {}를 받습니다 (받은 인자: {}개)",
                t.len_text(),
                vals.len()
            )));
        }
        for (i, v) in vals.iter().enumerate() {
            let ty = t.arg(i).expect("인자 수를 확인했다");
            if let Some(m) = self.mismatch(v, ty, &mut Vec::new())? {
                let at = path_text("", &m.path);
                let at = if at.is_empty() {
                    at
                } else {
                    format!("의 {at}")
                };
                return Ok(Some(format!("{}번째 인자{at}: {}", i + 1, m.message)));
            }
        }
        Ok(None)
    }

    /// 결과가 함수 타입들 중 하나에 맞는지 보고 그 타입을 돌려준다
    pub(super) fn check_result<'t>(
        &self,
        fits: &'t [Rc<FnTy>],
        name: &str,
        v: &Val<'a>,
        span: Span,
    ) -> R<&'t FnTy> {
        let mut why = String::new();
        for t in fits {
            why = match (&t.result, v) {
                (_, Val::None) if t.nothing => return Ok(t),
                (_, Val::None) => {
                    "결과가 nothing 입니다 (허용하려면 결과 타입에 | ! 를 붙입니다)".into()
                }
                (None, _) => format!("단언은 ! 인데 결과는 {} 입니다", show(v)),
                (Some(ty), _) => match self.mismatch(v, ty, &mut Vec::new())? {
                    None => return Ok(t),
                    Some(m) => {
                        let at = path_text("", &m.path);
                        let at = if at.is_empty() {
                            at
                        } else {
                            format!("의 {at}")
                        };
                        format!("결과{at}: {}", m.message)
                    }
                },
            };
        }
        let types: Vec<String> = fits.iter().map(|t| Ty::Fn(t.clone()).to_string()).collect();
        Err(self.err(
            span,
            format!("{name}: {why}\n  단언: {}", types.join(" | ")),
        ))
    }

    pub(super) fn limit_args(&self, t: &FnTy, vals: Vec<Val<'a>>) -> R<Vec<Val<'a>>> {
        vals.into_iter()
            .enumerate()
            .map(|(i, v)| match t.arg(i) {
                Some(ty) => self.constrain(v, ty),
                None => Ok(v),
            })
            .collect()
    }

    /// 문서 최상위 맵에 함수 단언을 적어 둔다
    pub(super) fn set_limits(&self, i: usize) {
        let slot = &self.docs[i];
        let root = match &*slot.root.borrow() {
            State::Done(Val::Map(MapRef::Lazy(o))) => o.clone(),
            _ => return,
        };
        for a in slot.asserts.borrow().list.iter() {
            if let Target::Path(p) = &a.target {
                if a.ty.has_fn() {
                    self.add_limit(&root, p.clone(), &a.ty);
                }
            }
        }
    }

    fn add_limit(&self, o: &Rc<Obj<'a>>, path: Vec<Seg>, ty: &Rc<Ty>) {
        let mut limits = o.limits.borrow_mut();
        if limits.iter().any(|(p, t)| *p == path && **t == **ty) {
            return;
        }
        if let Some(Seg::Key(k)) = path.first() {
            o.limited.borrow_mut().remove(k);
        }
        limits.push((path, ty.clone()));
    }

    /// 맵에서 꺼낸 값에 적어 둔 함수 단언을 건다
    pub(super) fn limit(&self, o: &Rc<Obj<'a>>, key: &str, v: Val<'a>) -> R<Val<'a>> {
        if let Some(v) = o.limited.borrow().get(key) {
            return Ok(v.clone());
        }
        let mine: Vec<_> = o
            .limits
            .borrow()
            .iter()
            .filter(|(p, _)| matches!(p.first(), Some(Seg::Key(k)) if k == key))
            .cloned()
            .collect();
        let mut v = v;
        for (path, ty) in mine {
            v = self.constrain_path(v, &path[1..], &ty)?;
        }
        o.limited.borrow_mut().insert(key.to_string(), v.clone());
        Ok(v)
    }

    fn constrain_path(&self, v: Val<'a>, path: &[Seg], ty: &Rc<Ty>) -> R<Val<'a>> {
        let Some((seg, rest)) = path.split_first() else {
            return self.constrain(v, ty);
        };
        Ok(match (v, seg) {
            (Val::Map(MapRef::Lazy(o)), Seg::Key(_)) => {
                self.add_limit(&o, path.to_vec(), ty);
                Val::Map(MapRef::Lazy(o))
            }
            (Val::Map(MapRef::Strict(m)), Seg::Key(k)) => {
                let all = m
                    .iter()
                    .map(|(n, x)| {
                        let x = if n == k {
                            self.constrain_path(x.clone(), rest, ty)?
                        } else {
                            x.clone()
                        };
                        Ok((n.clone(), x))
                    })
                    .collect::<R<Vec<_>>>()?;
                Val::Map(MapRef::Strict(Rc::new(all)))
            }
            (Val::List(l), Seg::Index(i)) => {
                let mut all = l.to_vec();
                if let Some(x) = all.get_mut(*i) {
                    *x = self.constrain_path(x.clone(), rest, ty)?;
                }
                Val::List(Rc::new(all))
            }
            (v, _) => v,
        })
    }

    /// 값 안의 함수들에 타입의 함수 단언을 건다. 함수가 없으면 그대로다.
    pub(super) fn constrain(&self, v: Val<'a>, ty: &Ty) -> R<Val<'a>> {
        if !ty.has_fn() {
            return Ok(v);
        }
        Ok(match (ty, v) {
            (Ty::Nullable(t), v) => self.constrain(v, t)?,
            (_, Val::Fn(f)) => {
                let types: Vec<Rc<FnTy>> = match ty {
                    Ty::Fn(t) => vec![t.clone()],
                    Ty::Union(all) => all.iter().filter_map(Ty::fn_types).flatten().collect(),
                    _ => Vec::new(),
                };
                if types.is_empty() {
                    return Ok(Val::Fn(f));
                }
                let mut c = (*f).clone();
                c.contracts.push(Rc::new(types));
                Val::Fn(Rc::new(c))
            }
            (Ty::Union(all), v) => {
                for t in all {
                    if self.mismatch(&v, t, &mut Vec::new())?.is_none() {
                        return self.constrain(v, t);
                    }
                }
                v
            }
            (Ty::Map { fields, .. }, Val::Map(m)) => {
                let mut v = Val::Map(m);
                for f in fields.iter().filter(|f| f.ty.has_fn()) {
                    v = self.constrain_path(v, &[Seg::Key(f.name.clone())], &f.ty)?;
                }
                v
            }
            (Ty::List(t), Val::List(l)) => Val::List(Rc::new(
                l.iter()
                    .map(|x| self.constrain(x.clone(), t))
                    .collect::<R<_>>()?,
            )),
            (_, v) => v,
        })
    }
}
