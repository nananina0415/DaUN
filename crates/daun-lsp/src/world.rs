//! 값을 계산하지 않고 이름이 가리키는 값·정의·단언을 찾는다.
//!
//! 앱이 넣는 값은 알 수 없으므로 조건식은 양쪽 갈래를 모두 본다. `$$` 단언은 값과 나란히 따라간다.

use std::cell::{Cell, OnceCell};
use std::collections::HashMap;
use std::rc::Rc;

use daun::ast::*;

use crate::index::*;
use crate::store::{resolve, File, Store};

/// 한 번에 볼 파일들: 시작한 파일들과 그 임포트 전부
pub struct World {
    pub files: Vec<Rc<File>>,
    by_path: HashMap<String, usize>,
}

impl World {
    pub fn load(store: &Store, paths: impl IntoIterator<Item = String>) -> Self {
        let mut w = World {
            files: Vec::new(),
            by_path: HashMap::new(),
        };
        for p in paths {
            w.add(store, p);
        }
        w
    }

    /// 저장소 대신 `file` 의 내용으로 시작한다
    pub fn with_file(store: &Store, file: File) -> Self {
        let mut w = World::load(store, []);
        w.by_path.insert(file.path.clone(), 0);
        w.files.push(Rc::new(file));
        w.follow(store, 0);
        w
    }

    fn add(&mut self, store: &Store, path: String) {
        if self.by_path.contains_key(&path) {
            return;
        }
        if let Ok(f) = store.get(&path) {
            self.by_path.insert(path, self.files.len());
            self.files.push(f);
            self.follow(store, self.files.len() - 1);
        }
    }

    /// `from` 번째부터의 파일들이 임포트한 파일을 모두 더한다
    fn follow(&mut self, store: &Store, from: usize) {
        let mut i = from;
        while i < self.files.len() {
            let f = self.files[i].clone();
            for n in Index::new(&f).nodes {
                if let Some(p) = import_path(n) {
                    let path = resolve(&f.path, p);
                    if !self.by_path.contains_key(&path) {
                        if let Ok(f) = store.get(&path) {
                            self.by_path.insert(path, self.files.len());
                            self.files.push(f);
                        }
                    }
                }
            }
            i += 1;
        }
    }

    pub fn file(&self, path: &str) -> Option<usize> {
        self.by_path.get(path).copied()
    }

    /// `file` 에서 임포트한 경로가 가리키는 파일
    pub fn imported(&self, file: usize, path: &str) -> Option<usize> {
        self.file(&resolve(&self.files[file].path, path))
    }
}

/// `(import "경로" …)` 의 경로
pub fn import_path(n: &Node) -> Option<&str> {
    match &n.kind {
        NodeKind::Call { head, args } if head == "import" => match &args.first()?.kind {
            NodeKind::Str(p) => Some(p),
            _ => None,
        },
        _ => None,
    }
}

/// 파일 안의 자리
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Place {
    pub file: usize,
    pub start: usize,
    pub end: usize,
}

/// 단언의 대상
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// (파일, 문서)의 최상위
    Doc(usize, usize),
    /// 파일의 플레이스홀더들. 경로의 첫 칸이 이름이다.
    Params(usize),
}

#[derive(Clone)]
pub struct Assert<'a> {
    pub target: Target,
    pub path: Vec<String>,
    /// 경로 칸마다의 자리
    pub at: Vec<Place>,
    /// 스키마를 쓴 파일
    pub file: usize,
    pub schema: &'a SchemaNode,
}

/// 정적으로 아는 값
#[derive(Clone)]
pub enum Val<'a> {
    /// (파일, 노드). 식이면 `reduce` 로 푼다.
    Node(usize, &'a Node),
    /// 모든 항목이 이 노드의 값인 리스트 (`for`)
    Each(usize, &'a Node),
    Type(usize, &'a SchemaNode),
    Basic(BasicType),
    /// 단언의 대상과 그 안의 경로
    Assert(Target, Vec<String>),
}

/// 이름 하나를 찾은 결과
#[derive(Clone, Default)]
pub struct Found<'a> {
    pub vals: Vec<Val<'a>>,
    /// 값을 정한 자리들
    pub defs: Vec<Place>,
    /// 모양을 단언한 자리들
    pub types: Vec<Place>,
}

impl<'a> Found<'a> {
    fn join(&mut self, other: Found<'a>) {
        self.vals.extend(other.vals);
        for (to, from) in [(&mut self.defs, other.defs), (&mut self.types, other.types)] {
            for p in from {
                if !to.contains(&p) {
                    to.push(p);
                }
            }
        }
    }

    fn vals(vals: Vec<Val<'a>>) -> Self {
        Found {
            vals,
            ..Found::default()
        }
    }
}

pub struct Member<'a> {
    pub name: String,
    pub found: Found<'a>,
    /// `키?: 스키마`
    pub optional: bool,
}

/// 경로 한 칸
#[derive(Clone, Copy)]
pub enum Step<'s> {
    Key(&'s str),
    Index(usize),
    /// 리스트의 아무 항목
    Any,
}

pub fn step_of(s: &Seg) -> Step<'_> {
    match s {
        Seg::Key(k) => Step::Key(k),
        Seg::Index(i) => Step::Index(*i),
    }
}

/// 한 질문에서 풀어 볼 식의 수. 순환 참조와 갈래가 많은 식에서도 끝나게 한다.
const FUEL: u32 = 50_000;
const DEPTH: u32 = 60;

pub struct Analysis<'a> {
    pub world: &'a World,
    pub index: Vec<Index<'a>>,
    asserts: Vec<OnceCell<Vec<Assert<'a>>>>,
    fuel: Cell<u32>,
    depth: Cell<u32>,
}

impl<'a> Analysis<'a> {
    pub fn new(world: &'a World) -> Self {
        Analysis {
            world,
            index: world.files.iter().map(|f| Index::new(f)).collect(),
            asserts: world.files.iter().map(|_| OnceCell::new()).collect(),
            fuel: Cell::new(FUEL),
            depth: Cell::new(0),
        }
    }

    pub fn file(&self, i: usize) -> &'a File {
        &self.world.files[i]
    }

    fn place(file: usize, at: Bytes) -> Place {
        Place {
            file,
            start: at.0,
            end: at.1,
        }
    }

    // ── 단언 ───────────────────────────────────────────────────

    /// 파일의 `$$` 단언 전부 (임포트해 펼친 것 포함). 직접 쓴 것이 앞에 온다.
    pub fn asserts(&self, file: usize) -> &[Assert<'a>] {
        self.asserts[file].get_or_init(|| {
            let (mut own, mut spread) = (Vec::new(), Vec::new());
            for (i, d) in self.file(file).docs.iter().enumerate() {
                for b in d.schemas.iter().filter(|b| !b.is_let()) {
                    self.collect(file, &b.entries, (file, i), &mut own, &mut spread, 0);
                }
            }
            own.extend(spread);
            own
        })
    }

    /// `src`: 스키마를 쓴 파일, `to`: 단언이 유효한 (파일, 문서)
    fn collect(
        &self,
        src: usize,
        entries: &'a [SchemaEntry],
        to: (usize, usize),
        own: &mut Vec<Assert<'a>>,
        spread: &mut Vec<Assert<'a>>,
        depth: usize,
    ) {
        for e in entries {
            match e {
                SchemaEntry::Field {
                    key, schema, span, ..
                } => {
                    let seg = |s: &Seg| match s {
                        Seg::Key(k) => k.clone(),
                        Seg::Index(i) => i.to_string(),
                    };
                    let (target, path) = match key {
                        SchemaKey::Path(p) => {
                            (Target::Doc(to.0, to.1), p.iter().map(seg).collect())
                        }
                        SchemaKey::Param { name, path } => {
                            let mut all = vec![name.clone()];
                            all.extend(path.iter().map(seg));
                            (Target::Params(to.0), all)
                        }
                        SchemaKey::Computed(_) => continue,
                    };
                    let at = path_spans(&self.file(src).src, span.start)
                        .into_iter()
                        .map(|b| Self::place(src, b))
                        .collect();
                    own.push(Assert {
                        target,
                        path,
                        at,
                        file: src,
                        schema,
                    });
                }
                SchemaEntry::Spread(s) => self.collect_spread(src, s, to, spread, depth),
                SchemaEntry::Open(_) => {}
            }
        }
    }

    fn collect_spread(
        &self,
        src: usize,
        s: &'a SchemaSpread,
        to: (usize, usize),
        out: &mut Vec<Assert<'a>>,
        depth: usize,
    ) {
        let mut inner = Vec::new();
        match s {
            SchemaSpread::Entries(e) => self.collect(src, e, to, out, &mut inner, depth),
            SchemaSpread::When(_, a) => self.collect_spread(src, a, to, out, depth),
            SchemaSpread::If(_, a, b) => {
                self.collect_spread(src, a, to, out, depth);
                self.collect_spread(src, b, to, out, depth);
            }
            SchemaSpread::Merge(all) => {
                for s in all {
                    self.collect_spread(src, s, to, out, depth);
                }
            }
            SchemaSpread::For { body, .. } => self.collect_spread(src, body, to, out, depth),
            SchemaSpread::Import(n) if depth < 16 => {
                if let Some((file, b)) = self.imported_block(src, n) {
                    self.collect(file, &b.entries, to, out, &mut inner, depth + 1);
                }
            }
            SchemaSpread::Import(_) => {}
        }
        out.extend(inner);
    }

    /// `(import "경로" "$$이름")` 이 가리키는 블록
    fn imported_block(&self, file: usize, n: &Node) -> Option<(usize, &'a SchemaBlock)> {
        let NodeKind::Call { args, .. } = &n.kind else {
            return None;
        };
        let NodeKind::Str(label) = &args.get(1)?.kind else {
            return None;
        };
        let name = label.strip_prefix("$$")?;
        let target = self.world.imported(file, import_path(n)?)?;
        let blocks = self.file(target).docs.iter().flat_map(|d| &d.schemas);
        blocks
            .filter(|b| b.name.as_deref() == Some(name))
            .map(|b| (target, b))
            .next()
    }

    /// `(import "경로" "레이블"?)` 이 가리키는 문서
    fn imported_doc(&self, file: usize, n: &Node) -> Option<(usize, usize)> {
        let NodeKind::Call { args, .. } = &n.kind else {
            return None;
        };
        let target = self.world.imported(file, import_path(n)?)?;
        let docs = &self.file(target).docs;
        let doc = match args.get(1).map(|a| &a.kind) {
            Some(NodeKind::Str(l)) => docs.iter().position(|d| d.label.as_ref() == Some(l))?,
            _ => docs
                .iter()
                .position(|d| !d.label.as_deref().unwrap_or("").starts_with('_'))?,
        };
        Some((target, doc))
    }

    // ── 값 ─────────────────────────────────────────────────────

    pub fn doc_vals(&self, file: usize, doc: usize) -> Vec<Val<'a>> {
        vec![
            Val::Node(file, &self.file(file).docs[doc].body),
            Val::Assert(Target::Doc(file, doc), Vec::new()),
        ]
    }

    /// 질문 하나를 시작한다
    pub fn reset(&self) {
        self.fuel.set(FUEL);
    }

    /// 식을 풀어 리터럴과 타입만 남긴다
    pub fn reduce(&self, vals: &[Val<'a>]) -> Vec<Val<'a>> {
        let mut out = Vec::new();
        for v in vals {
            match v {
                Val::Node(f, n) => {
                    if self.fuel.get() == 0 || self.depth.get() > DEPTH {
                        break;
                    }
                    self.fuel.set(self.fuel.get() - 1);
                    self.depth.set(self.depth.get() + 1);
                    out.extend(self.reduce_node(*f, n));
                    self.depth.set(self.depth.get() - 1);
                }
                v => out.push(v.clone()),
            }
        }
        out
    }

    fn reduce_node(&self, f: usize, n: &'a Node) -> Vec<Val<'a>> {
        let node = |n: &'a Node| self.reduce(&[Val::Node(f, n)]);
        match &n.kind {
            NodeKind::Ref(r) => {
                let found = self.path(f, n, r.path.len());
                self.reduce(&found.vals)
            }
            NodeKind::Param { path, .. } | NodeKind::Var { path, .. } => {
                let found = self.path(f, n, path.len() + 1);
                self.reduce(&found.vals)
            }
            NodeKind::Apply { func, .. } => {
                let mut out = Vec::new();
                for v in node(func) {
                    if let Val::Node(ff, fun) = v {
                        if let Some(body) = fn_body(fun) {
                            out.extend(self.reduce(&[Val::Node(ff, body)]));
                        }
                    }
                }
                let vals = [Val::Node(f, func)];
                for (ff, s) in self.signatures(&vals) {
                    out.push(Val::Type(ff, &s.result));
                }
                out
            }
            NodeKind::Call { head, args } => self.reduce_call(f, n, head, args),
            NodeKind::Match { arms, .. } => {
                arms.iter().flat_map(|a| &a.body).flat_map(node).collect()
            }
            NodeKind::Invalid | NodeKind::Patched(_) => Vec::new(),
            _ => vec![Val::Node(f, n)],
        }
    }

    fn reduce_call(&self, f: usize, n: &'a Node, head: &str, args: &'a [Node]) -> Vec<Val<'a>> {
        use BasicType::*;
        let all = |nodes: &'a [Node]| -> Vec<Val<'a>> {
            nodes
                .iter()
                .flat_map(|n| self.reduce(&[Val::Node(f, n)]))
                .collect()
        };
        if self.binding(f, n, head).is_some() {
            return self.reduce(&self.call_result(f, n, head));
        }
        match head {
            "fn" => vec![Val::Node(f, n)],
            "let" | "when" | "if" => all(args.get(1..).unwrap_or(&[])),
            "default" => all(args),
            "for" => args.last().map(|b| Val::Each(f, b)).into_iter().collect(),
            "import" => match self.imported_doc(f, n) {
                Some((f, d)) => self.reduce(&self.doc_vals(f, d)),
                None => Vec::new(),
            },
            "merge" => {
                let mut out = Vec::new();
                // 뒤의 맵이 우선한다
                for v in all(args).into_iter().rev() {
                    match v {
                        Val::Each(f, n) => out.extend(self.reduce(&[Val::Node(f, n)])),
                        Val::Node(_, list) if matches!(list.kind, NodeKind::List(_)) => {
                            out.extend(self.reduce(&self.step(&[v], Step::Any).vals));
                        }
                        v => out.push(v),
                    }
                }
                out
            }
            "get" => {
                let Some(first) = args.first() else {
                    return Vec::new();
                };
                let mut vals = vec![Val::Node(f, first)];
                for a in &args[1..] {
                    let step = match &a.kind {
                        NodeKind::Str(s) => Step::Key(s),
                        NodeKind::Int(i) => Step::Index(*i as usize),
                        _ => return Vec::new(),
                    };
                    vals = self.step(&vals, step).vals;
                }
                self.reduce(&vals)
            }
            "map" | "flatmap" => {
                let mut out = Vec::new();
                for v in args
                    .first()
                    .map_or(Vec::new(), |f_| self.reduce(&[Val::Node(f, f_)]))
                {
                    if let Val::Node(ff, fun) = v {
                        if let Some(b) = fn_body(fun) {
                            if head == "map" {
                                out.push(Val::Each(ff, b));
                            } else {
                                out.extend(self.reduce(&[Val::Node(ff, b)]));
                            }
                        }
                    }
                }
                if out.is_empty() {
                    out.push(Val::Basic(List));
                }
                out
            }
            "filter" => all(args.get(1..).unwrap_or(&[])),
            "fold" => {
                let mut out = args
                    .get(1)
                    .map_or(Vec::new(), |n| self.reduce(&[Val::Node(f, n)]));
                for v in args
                    .first()
                    .map_or(Vec::new(), |n| self.reduce(&[Val::Node(f, n)]))
                {
                    if let Val::Node(ff, fun) = v {
                        out.extend(
                            fn_body(fun).map_or(Vec::new(), |b| self.reduce(&[Val::Node(ff, b)])),
                        );
                    }
                }
                out
            }
            "+" | "-" | "*" | "/" | "float" => vec![Val::Basic(Float)],
            "int" | "floor" | "ceil" | "round" | "div" | "len" => vec![Val::Basic(Int)],
            "==" | "!=" | "<" | "<=" | ">" | ">=" | "and" | "or" | "not" | "bool" => {
                vec![Val::Basic(Bool)]
            }
            "fmt" | "str" => vec![Val::Basic(Str)],
            "range" | "keys" => vec![Val::Basic(List)],
            _ => self.call_result(f, n, head),
        }
    }

    /// 변수에 묶은 함수나 호스트 함수를 부른 결과
    fn call_result(&self, f: usize, n: &'a Node, head: &str) -> Vec<Val<'a>> {
        if let Some(b) = self.binding(f, n, head) {
            let vals = self.bound(f, b).vals;
            let mut out = Vec::new();
            for v in self.reduce(&vals) {
                if let Val::Node(ff, fun) = v {
                    out.extend(fn_body(fun).map(|b| Val::Node(ff, b)));
                }
            }
            out.extend(
                self.signatures(&vals)
                    .into_iter()
                    .map(|(f, s)| Val::Type(f, &s.result)),
            );
            return out;
        }
        self.host(f, head)
            .into_iter()
            .map(|(_, f, s)| Val::Type(f, &s.result))
            .collect()
    }

    /// 이름이 `name` 인 호스트 함수의 단언: (적은 자리, 파일, 함수 타입)
    pub fn host(&self, file: usize, name: &str) -> Vec<(Place, usize, &'a SchemaFn)> {
        self.asserts(file)
            .iter()
            .filter(|a| {
                matches!(a.target, Target::Doc(..)) && a.path.len() == 1 && a.path[0] == name
            })
            .flat_map(|a| {
                let leaves = self.leaves(a.file, a.schema);
                leaves.into_iter().filter_map(|(f, s)| match &s.kind {
                    SchemaKind::Fn(s) => Some((a.at[0], f, &**s)),
                    _ => None,
                })
            })
            .collect()
    }

    /// 값의 타입으로 적힌 스키마들 (단언한 그대로)
    pub fn schemas(&self, vals: &[Val<'a>]) -> Vec<(usize, &'a SchemaNode)> {
        let mut out: Vec<(usize, &'a SchemaNode)> = Vec::new();
        let mut add = |f: usize, s: &'a SchemaNode| {
            if !out.iter().any(|(_, x)| std::ptr::eq(*x, s)) {
                out.push((f, s));
            }
        };
        for v in vals {
            match v {
                Val::Type(f, s) => add(*f, s),
                Val::Assert(t, path) => {
                    for a in self.asserts_at(*t) {
                        if a.path == *path {
                            add(a.file, a.schema);
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn asserts_at(&self, t: Target) -> impl Iterator<Item = &Assert<'a>> {
        let (Target::Doc(f, _) | Target::Params(f)) = t;
        self.asserts(f).iter().filter(move |a| a.target == t)
    }

    /// `A | B`, `A?`, 조건을 갈래로 나누고 `$$let` 의 이름을 정의로 바꾼 스키마들
    fn leaves(&self, f: usize, s: &'a SchemaNode) -> Vec<(usize, &'a SchemaNode)> {
        self.leaves_in(f, s, 0)
    }

    fn leaves_in(&self, f: usize, s: &'a SchemaNode, depth: usize) -> Vec<(usize, &'a SchemaNode)> {
        match &s.kind {
            SchemaKind::Nullable(a) | SchemaKind::When(_, a) => self.leaves_in(f, a, depth),
            SchemaKind::Union(all) => all
                .iter()
                .flat_map(|a| self.leaves_in(f, a, depth))
                .collect(),
            SchemaKind::If(_, a, b) => {
                let mut out = self.leaves_in(f, a, depth);
                out.extend(self.leaves_in(f, b, depth));
                out
            }
            // 이름이 이름을 가리키는 순환에서도 끝난다
            SchemaKind::Named(name) if depth < 16 => match self.named(f, name, 0) {
                Some((g, def, _)) => self.leaves_in(g, def, depth + 1),
                None => Vec::new(),
            },
            SchemaKind::Named(_) => Vec::new(),
            _ => vec![(f, s)],
        }
    }

    /// `file` 의 `$$let` 에서 `name` 을 정한 자리: (파일, 스키마, 이름 자리). 임포트한 `$$let` 도 따라간다.
    pub fn named(
        &self,
        file: usize,
        name: &str,
        depth: usize,
    ) -> Option<(usize, &'a SchemaNode, Place)> {
        let blocks = self.file(file).docs.iter().flat_map(|d| &d.schemas);
        for b in blocks.filter(|b| b.is_let()) {
            for e in &b.entries {
                match e {
                    SchemaEntry::Field {
                        key: SchemaKey::Path(p),
                        schema,
                        span,
                        ..
                    } if matches!(&p[..], [Seg::Key(k)] if k == name) => {
                        let at = Self::place(file, (span.start, span.start + name.len()));
                        return Some((file, schema, at));
                    }
                    SchemaEntry::Spread(SchemaSpread::Import(n)) if depth < 16 => {
                        if let Some((g, _)) = self.imported_block(file, n) {
                            if let Some(found) = self.named(g, name, depth + 1) {
                                return Some(found);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        None
    }

    /// 값의 타입을 갈래로 나눈 것
    pub fn type_leaves(&self, vals: &[Val<'a>]) -> Vec<(usize, &'a SchemaNode)> {
        self.schemas(vals)
            .into_iter()
            .flat_map(|(f, s)| self.leaves(f, s))
            .collect()
    }

    fn signatures(&self, vals: &[Val<'a>]) -> Vec<(usize, &'a SchemaFn)> {
        self.type_leaves(&self.with_types(vals))
            .into_iter()
            .filter_map(|(f, s)| match &s.kind {
                SchemaKind::Fn(s) => Some((f, &**s)),
                _ => None,
            })
            .collect()
    }

    /// 참조가 가리키는 자리의 단언까지 붙인 값들
    pub fn with_types(&self, vals: &[Val<'a>]) -> Vec<Val<'a>> {
        let mut out = vals.to_vec();
        out.extend(
            self.reduce(vals)
                .into_iter()
                .filter(|v| matches!(v, Val::Type(..) | Val::Assert(..))),
        );
        out
    }

    // ── 경로 ───────────────────────────────────────────────────

    /// 값들 안의 이름 전부
    pub fn members(&self, vals: &[Val<'a>]) -> Vec<Member<'a>> {
        let mut out: Vec<Member<'a>> = Vec::new();
        for v in self.reduce(vals) {
            for m in self.members_of(&v) {
                match out.iter_mut().find(|x| x.name == m.name) {
                    Some(x) => {
                        x.found.join(m.found);
                        x.optional |= m.optional;
                    }
                    None => out.push(m),
                }
            }
        }
        out
    }

    fn members_of(&self, v: &Val<'a>) -> Vec<Member<'a>> {
        match v {
            Val::Node(f, n) => match &n.kind {
                NodeKind::Map(entries) => self.map_members(*f, entries),
                _ => Vec::new(),
            },
            Val::Type(f, s) => {
                let mut out = Vec::new();
                for (f, s) in self.leaves(*f, s) {
                    if let SchemaKind::Map(e) = &s.kind {
                        self.schema_members(f, e, &mut out);
                    }
                }
                out
            }
            Val::Assert(t, path) => {
                let mut out: Vec<Member<'a>> = Vec::new();
                let mut exact = Vec::new();
                for a in self.asserts_at(*t) {
                    if !a.path.starts_with(path) {
                        continue;
                    }
                    let Some(name) = a.path.get(path.len()) else {
                        exact.extend(self.members_of(&Val::Type(a.file, a.schema)));
                        continue;
                    };
                    let at = a.at.get(path.len()).copied();
                    match out.iter_mut().find(|m| m.name == *name) {
                        Some(m) => m.found.types.extend(at),
                        None => {
                            let mut inner = path.clone();
                            inner.push(name.clone());
                            out.push(Member {
                                name: name.clone(),
                                found: Found {
                                    vals: vec![Val::Assert(*t, inner)],
                                    defs: Vec::new(),
                                    types: at.into_iter().collect(),
                                },
                                optional: false,
                            });
                        }
                    }
                }
                exact.extend(out);
                exact
            }
            _ => Vec::new(),
        }
    }

    fn map_members(&self, f: usize, entries: &'a [Entry]) -> Vec<Member<'a>> {
        let mut out: Vec<Member<'a>> = Vec::new();
        for e in entries {
            let (name, at, value) = match e {
                Entry::Pair {
                    key: Key::Name(name, at),
                    value,
                } => (name, bytes(*at), value),
                Entry::Mark {
                    key,
                    span,
                    value: Some(value),
                    ..
                } => (key, (span.start + 1, span.end), value),
                _ => continue,
            };
            out.push(Member {
                name: name.clone(),
                found: Found {
                    vals: vec![Val::Node(f, value)],
                    defs: vec![Self::place(f, at)],
                    types: Vec::new(),
                },
                optional: false,
            });
        }
        // 직접 쓴 키가 우선하고, 펼친 것끼리는 뒤가 우선한다
        for e in entries.iter().rev() {
            if let Entry::Spread(n) = e {
                for m in self.members(&[Val::Node(f, n)]) {
                    if !out.iter().any(|x| x.name == m.name) {
                        out.push(m);
                    }
                }
            }
        }
        out
    }

    fn schema_members(&self, f: usize, entries: &'a [SchemaEntry], out: &mut Vec<Member<'a>>) {
        for e in entries {
            match e {
                SchemaEntry::Field {
                    key: SchemaKey::Path(p),
                    optional,
                    schema,
                    span,
                } => {
                    if let [Seg::Key(name)] = &p[..] {
                        out.push(Member {
                            name: name.clone(),
                            found: Found {
                                vals: vec![Val::Type(f, schema)],
                                defs: Vec::new(),
                                types: vec![Self::place(f, bytes(*span))],
                            },
                            optional: *optional,
                        });
                    }
                }
                SchemaEntry::Spread(s) => self.spread_members(f, s, out),
                _ => {}
            }
        }
    }

    fn spread_members(&self, f: usize, s: &'a SchemaSpread, out: &mut Vec<Member<'a>>) {
        match s {
            SchemaSpread::Entries(e) => self.schema_members(f, e, out),
            SchemaSpread::When(_, a) | SchemaSpread::For { body: a, .. } => {
                self.spread_members(f, a, out);
            }
            SchemaSpread::If(_, a, b) => {
                self.spread_members(f, a, out);
                self.spread_members(f, b, out);
            }
            SchemaSpread::Merge(all) => all.iter().for_each(|s| self.spread_members(f, s, out)),
            SchemaSpread::Import(_) => {}
        }
    }

    /// 값들 안의 한 칸
    pub fn step(&self, vals: &[Val<'a>], step: Step) -> Found<'a> {
        let mut out = Found::default();
        if let Step::Key(k) = step {
            for m in self.members(vals) {
                if m.name == k {
                    out.join(m.found);
                }
            }
            return out;
        }
        for v in self.reduce(vals) {
            match &v {
                Val::Each(f, n) => out.vals.push(Val::Node(*f, n)),
                Val::Node(f, n) => {
                    if let NodeKind::List(items) = &n.kind {
                        self.items(*f, items, step, &mut out);
                    }
                }
                Val::Assert(..) => {
                    if let Step::Index(i) = step {
                        let name = i.to_string();
                        for m in self.members_of(&v) {
                            if m.name == name {
                                out.join(m.found);
                            }
                        }
                    }
                    for (f, s) in self.type_leaves(std::slice::from_ref(&v)) {
                        if let SchemaKind::List(a) = &s.kind {
                            out.vals.push(Val::Type(f, a));
                        }
                    }
                }
                Val::Type(..) => {
                    for (f, s) in self.type_leaves(std::slice::from_ref(&v)) {
                        if let SchemaKind::List(a) = &s.kind {
                            out.vals.push(Val::Type(f, a));
                        }
                    }
                }
                Val::Basic(_) => {}
            }
        }
        out
    }

    fn items(&self, f: usize, items: &'a [Item], step: Step, out: &mut Found<'a>) {
        let plain = items.iter().all(|i| matches!(i, Item::Value(_)));
        if let (Step::Index(i), true) = (step, plain) {
            if let Some(Item::Value(n)) = items.get(i) {
                out.join(Found {
                    vals: vec![Val::Node(f, n)],
                    defs: vec![Self::place(f, bytes(n.span))],
                    types: Vec::new(),
                });
            }
            return;
        }
        for it in items {
            match it {
                Item::Value(n) => out.vals.push(Val::Node(f, n)),
                Item::Spread(n) => out.join(self.step(&[Val::Node(f, n)], Step::Any)),
            }
        }
    }

    fn walk<'s>(&self, mut at: Found<'a>, path: impl IntoIterator<Item = Step<'s>>) -> Found<'a> {
        for s in path {
            at = self.step(&at.vals, s);
        }
        at
    }

    /// 노드가 쓴 경로의 앞에서 `len` 칸까지. `$이름` 과 변수는 이름이 첫 칸이다.
    pub fn path(&self, f: usize, n: &'a Node, len: usize) -> Found<'a> {
        let info = self.index[f].info(n);
        match &n.kind {
            NodeKind::Ref(r) => {
                let path = r.path[..len.min(r.path.len())].iter().map(step_of);
                let base = match (&r.doc, r.up) {
                    (Some(label), _) => match self.label(f, label) {
                        Some(d) => self.doc_vals(f, d),
                        None => Vec::new(),
                    },
                    (None, None) => self.doc_vals(f, self.index[f].scopes[info.scope].doc),
                    (None, Some(up)) => match self.enclosing_map(f, info.scope, up) {
                        Some(map) => self.map_vals(f, map),
                        None => Vec::new(),
                    },
                };
                self.walk(Found::vals(base), path)
            }
            NodeKind::Param { name, path } => {
                let base = Found::vals(vec![Val::Assert(Target::Params(f), Vec::new())]);
                let path = path[..len.saturating_sub(1).min(path.len())]
                    .iter()
                    .map(step_of);
                self.walk(base, std::iter::once(Step::Key(name)).chain(path))
            }
            NodeKind::Var { name, path } => {
                let Some(b) = self.binding(f, n, name) else {
                    return Found::default();
                };
                let path = &path[..len.saturating_sub(1).min(path.len())];
                self.walk(self.bound(f, b), path.iter().map(step_of))
            }
            _ => Found::default(),
        }
    }

    /// 맵 리터럴의 값과, 그 자리에 단언된 모양
    fn map_vals(&self, f: usize, map: &'a Node) -> Vec<Val<'a>> {
        let mut out = vec![Val::Node(f, map)];
        out.extend(self.expected(f, map));
        out
    }

    pub fn label(&self, f: usize, label: &str) -> Option<usize> {
        let docs = &self.file(f).docs;
        docs.iter().position(|d| d.label.as_deref() == Some(label))
    }

    /// `up` 단계 위의 맵 (0: 지금 맵)
    pub fn enclosing_map(&self, f: usize, scope: usize, up: usize) -> Option<&'a Node> {
        let mut left = up;
        let mut at = Some(scope);
        while let Some(i) = at {
            let s = &self.index[f].scopes[i];
            if let ScopeKind::Map(m) = s.kind {
                if left == 0 {
                    return Some(m);
                }
                left -= 1;
            }
            at = s.parent;
        }
        None
    }

    /// `n` 에서 보이는 변수의 스코프 번호
    pub fn binding(&self, f: usize, n: &Node, name: &str) -> Option<usize> {
        let mut at = Some(self.index[f].info(n).scope);
        while let Some(i) = at {
            let s = &self.index[f].scopes[i];
            if matches!(s.kind, ScopeKind::Var { name: x, .. } if x == name) {
                return Some(i);
            }
            at = s.parent;
        }
        None
    }

    fn bound(&self, f: usize, scope: usize) -> Found<'a> {
        let ScopeKind::Var { at, bound, .. } = self.index[f].scopes[scope].kind else {
            return Found::default();
        };
        let vals = match bound {
            Bound::Value(n) => vec![Val::Node(f, n)],
            Bound::Item(n) => self.step(&[Val::Node(f, n)], Step::Any).vals,
            Bound::Arg(n, i) => {
                let sigs = self.signatures(&self.expected(f, n));
                let mut vals: Vec<Val<'a>> = sigs
                    .into_iter()
                    .filter_map(|(f, s)| arg_type(s, i).map(|t| Val::Type(f, t)))
                    .collect();
                vals.extend(self.passed(f, n, i));
                vals
            }
        };
        Found {
            vals,
            defs: vec![Self::place(f, at)],
            types: Vec::new(),
        }
    }

    /// `(map (fn [x] …) 리스트)` 처럼 바로 넘긴 함수가 받을 값
    fn passed(&self, f: usize, fun: &'a Node, i: usize) -> Vec<Val<'a>> {
        let Parent::Arg(call, 0) = self.index[f].info(fun).parent else {
            return Vec::new();
        };
        let NodeKind::Call { head, args } = &call.kind else {
            return Vec::new();
        };
        let list = match (head.as_str(), i) {
            ("map" | "filter" | "flatmap", 0) => args.get(1),
            ("fold", 0) => return args.get(1).map(|n| Val::Node(f, n)).into_iter().collect(),
            ("fold", 1) => args.get(2),
            _ => None,
        };
        list.map_or(Vec::new(), |l| {
            self.step(&[Val::Node(f, l)], Step::Any).vals
        })
    }

    // ── 자리에 올 값 ───────────────────────────────────────────

    /// 노드가 놓인 자리에 단언된 모양
    pub fn expected(&self, f: usize, n: &'a Node) -> Vec<Val<'a>> {
        match self.index[f].info(n).parent {
            Parent::Doc(d) => vec![Val::Assert(Target::Doc(f, d), Vec::new())],
            Parent::Key(m, k) => self.step(&self.expected(f, m), Step::Key(k)).vals,
            Parent::Item(l, i) => self.step(&self.expected(f, l), Step::Index(i)).vals,
            Parent::Spread(m) => self.expected(f, m),
            Parent::Arg(call, i) => self.expected_arg(f, call, i),
            Parent::Arm(m) => self.expected(f, m),
            Parent::Other => Vec::new(),
        }
    }

    fn expected_arg(&self, f: usize, call: &'a Node, i: usize) -> Vec<Val<'a>> {
        let sigs = match &call.kind {
            NodeKind::Apply { func, .. } => self.signatures(&[Val::Node(f, func)]),
            NodeKind::Call { head, args } => {
                if let Some(b) = self.binding(f, call, head) {
                    self.signatures(&self.bound(f, b).vals)
                } else {
                    match (head.as_str(), i) {
                        ("if", 1 | 2) | ("when" | "let", 1) => return self.expected(f, call),
                        ("if" | "when", 0) | ("and" | "or" | "not", _) => {
                            return vec![Val::Basic(BasicType::Bool)]
                        }
                        ("default", 1) => {
                            let mut out = self.expected(f, call);
                            out.extend(self.with_types(&[Val::Node(f, &args[0])]));
                            return out;
                        }
                        ("merge", _) => return self.expected(f, call),
                        ("filter", 1) => return self.expected(f, call),
                        ("for", _) if i + 1 == args.len() => {
                            return self.step(&self.expected(f, call), Step::Any).vals
                        }
                        ("fn", 1) => {
                            let sigs = self.signatures(&self.expected(f, call));
                            let result = |(f, s): (usize, &'a SchemaFn)| Val::Type(f, &s.result);
                            return sigs.into_iter().map(result).collect();
                        }
                        // 비교하는 상대의 타입
                        ("==" | "!=", _) if args.len() == 2 => {
                            return self.with_types(&[Val::Node(f, &args[1 - i])])
                        }
                        _ => self.host(f, head).into_iter().map(|h| (h.1, h.2)).collect(),
                    }
                }
            }
            _ => return Vec::new(),
        };
        sigs.into_iter()
            .filter_map(|(f, s)| arg_type(s, i).map(|t| Val::Type(f, t)))
            .collect()
    }

    // ── 적힌 이름 ──────────────────────────────────────────────

    pub fn mention_at(&self, f: usize, offset: usize) -> Option<Mention<'a>> {
        let hit = |end: usize| {
            self.index[f]
                .mentions
                .iter()
                .filter(|m| m.at.0 <= offset && offset < m.at.1 + end)
                .min_by_key(|m| m.at.1 - m.at.0)
                .copied()
        };
        // 이름 바로 뒤에 있는 커서도 그 이름으로 본다
        hit(0).or_else(|| hit(1))
    }

    pub fn found(&self, f: usize, m: &Mention<'a>) -> Found<'a> {
        let own = Self::place(f, m.at);
        let at = |file: usize, b: Bytes, vals| Found {
            vals,
            defs: vec![Self::place(file, b)],
            types: Vec::new(),
        };
        match m.what {
            What::Key { map, name, value } => {
                let typed = self.step(&self.expected(f, map), Step::Key(name));
                let mut out = at(
                    f,
                    m.at,
                    value.map(|v| Val::Node(f, v)).into_iter().collect(),
                );
                out.join(Found {
                    defs: Vec::new(),
                    ..typed
                });
                out
            }
            What::Step(n, i) => self.path(f, n, i + 1),
            What::Label(n) => {
                let NodeKind::Ref(Ref { doc: Some(l), .. }) = &n.kind else {
                    return Found::default();
                };
                match self.label(f, l) {
                    Some(d) => {
                        let span = self.file(f).docs[d].label_span;
                        at(f, span.map_or((0, 0), bytes), self.doc_vals(f, d))
                    }
                    None => Found::default(),
                }
            }
            What::Head(n) => {
                let NodeKind::Call { head, .. } = &n.kind else {
                    return Found::vals(vec![Val::Node(f, n)]);
                };
                if let Some(b) = self.binding(f, n, head) {
                    return self.bound(f, b);
                }
                let mut out = Found::default();
                for (p, ..) in self.host(f, head) {
                    out.join(Found {
                        types: vec![p],
                        ..Found::default()
                    });
                }
                out
            }
            What::DocLabel(d) => at(f, m.at, self.doc_vals(f, d)),
            What::ImportPath(n) => match import_path(n).and_then(|p| self.world.imported(f, p)) {
                Some(target) => at(target, (0, 0), Vec::new()),
                None => Found::default(),
            },
            What::ImportLabel(n) => {
                if let Some((file, b)) = self.imported_block(f, n) {
                    return at(file, bytes(b.span), Vec::new());
                }
                match self.imported_doc(f, n) {
                    Some((file, d)) => {
                        let span = self.file(file).docs[d].label_span;
                        at(file, span.map_or((0, 0), bytes), self.doc_vals(file, d))
                    }
                    None => Found::default(),
                }
            }
            What::Schema {
                doc,
                key,
                schema,
                n,
                top,
            } => {
                let mut out = Found {
                    types: vec![own],
                    ..Found::default()
                };
                match key {
                    SchemaKey::Path(path) if top => {
                        let body = vec![Val::Node(f, &self.file(f).docs[doc].body)];
                        let path_ = path[..(n + 1).min(path.len())].iter().map(step_of);
                        let data = self.walk(Found::vals(body), path_);
                        if n + 1 == path.len() {
                            out.vals.push(Val::Type(f, schema));
                        }
                        out.join(data);
                    }
                    SchemaKey::Param { path, .. } if n < path.len() => {}
                    _ => out.vals.push(Val::Type(f, schema)),
                }
                out
            }
            What::Block => at(f, m.at, Vec::new()),
            What::TypeName(name) => match self.named(f, name, 0) {
                Some((g, def, place)) => Found {
                    vals: vec![Val::Type(g, def)],
                    defs: vec![place],
                    types: Vec::new(),
                },
                None => Found::default(),
            },
            What::Bind(s) => self.bound(f, s),
        }
    }
}

/// n번째 인자의 타입
fn arg_type(s: &SchemaFn, i: usize) -> Option<&SchemaNode> {
    let fixed = s.required.iter().chain(&s.optional);
    fixed.chain(s.rest.iter().cycle()).nth(i)
}

pub fn fn_body(n: &Node) -> Option<&Node> {
    match &n.kind {
        NodeKind::Call { head, args } if head == "fn" => args.get(1),
        _ => None,
    }
}
