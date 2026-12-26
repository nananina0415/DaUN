//! 파일 하나의 색인: 노드마다 스코프와 부모, 그리고 이름이 적힌 자리들.

use std::collections::HashMap;

use daun::ast::*;

use crate::store::File;
use crate::text::is_ident;

/// 바이트 범위
pub type Bytes = (usize, usize);

/// 이름 묶음이 가리키는 값
#[derive(Clone, Copy)]
pub enum Bound<'a> {
    /// `let` 의 값
    Value(&'a Node),
    /// `for` 가 도는 리스트의 항목
    Item(&'a Node),
    /// `(fn [인자…] …)` 의 n번째 인자
    Arg(&'a Node, usize),
}

pub enum ScopeKind<'a> {
    Doc,
    Map(&'a Node),
    Var {
        name: &'a str,
        at: Bytes,
        bound: Bound<'a>,
    },
}

pub struct Scope<'a> {
    pub parent: Option<usize>,
    pub doc: usize,
    pub kind: ScopeKind<'a>,
}

/// 노드가 놓인 자리
#[derive(Clone, Copy)]
pub enum Parent<'a> {
    Doc(usize),
    Key(&'a Node, &'a str),
    Item(&'a Node, usize),
    /// 맵이나 리스트에 펼친 값
    Spread(&'a Node),
    Arg(&'a Node, usize),
    /// `match` 의 갈래
    Arm(&'a Node),
    Other,
}

#[derive(Clone, Copy)]
pub struct Info<'a> {
    pub scope: usize,
    pub parent: Parent<'a>,
}

/// 이름이 적힌 자리의 종류
#[derive(Clone, Copy)]
pub enum What<'a> {
    /// 데이터 맵의 키
    Key {
        map: &'a Node,
        name: &'a str,
        value: Option<&'a Node>,
    },
    /// `@a.b`, `$a.b`, `a.b` 의 n번째 칸. `$이름` 과 변수는 이름이 0번째 칸이다.
    Step(&'a Node, usize),
    /// `@@레이블`
    Label(&'a Node),
    /// 식의 머리
    Head(&'a Node),
    /// `--- 레이블`
    DocLabel(usize),
    ImportPath(&'a Node),
    ImportLabel(&'a Node),
    /// `$$` 블록 안의 키의 n번째 칸. `top`: 블록 바로 아래.
    Schema {
        doc: usize,
        key: &'a SchemaKey,
        schema: &'a SchemaNode,
        n: usize,
        top: bool,
    },
    /// `$$이름`
    Block,
    /// `$$let` 에서 정한 타입 이름 (정한 자리와 쓴 자리)
    TypeName(&'a str),
    /// 묶은 변수의 이름 (스코프 번호)
    Bind(usize),
}

#[derive(Clone, Copy)]
pub struct Mention<'a> {
    pub at: Bytes,
    pub what: What<'a>,
}

pub struct Index<'a> {
    src: &'a str,
    pub scopes: Vec<Scope<'a>>,
    info: HashMap<*const Node, Info<'a>>,
    pub nodes: Vec<&'a Node>,
    pub mentions: Vec<Mention<'a>>,
    /// 읽지 못한 스키마들 (자동완성 자리를 찾는 데 쓴다)
    pub bad_types: Vec<&'a SchemaNode>,
    /// `match` 노드들
    pub matches: Vec<&'a Node>,
}

pub fn bytes(s: Span) -> Bytes {
    (s.start, s.end)
}

/// 공백·쉼표·주석을 건너뛴 자리
fn skip_ws(src: &str, mut at: usize) -> usize {
    let b = src.as_bytes();
    while let Some(c) = b.get(at) {
        match c {
            b' ' | b'\t' | b'\r' | b'\n' | b',' => at += 1,
            b'#' => at += src[at..].find('\n').unwrap_or(src.len() - at),
            _ => break,
        }
    }
    at
}

fn word_end(src: &str, at: usize) -> usize {
    at + src[at..]
        .bytes()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_')
        .count()
}

/// 따옴표 문자열의 끝
fn string_end(src: &str, at: usize) -> usize {
    let b = src.as_bytes();
    let mut i = at + 1;
    while i < b.len() && b[i] != b'"' && b[i] != b'\n' {
        i += if b[i] == b'\\' { 2 } else { 1 };
    }
    let mut end = (i + 1).min(src.len());
    while !src.is_char_boundary(end) {
        end += 1;
    }
    end
}

/// `at` 에서 시작하는 경로 `a.0."b"` 의 칸들. 앞의 묶음 괄호와 `@ $ .` 기호는 건너뛴다.
pub fn path_spans(src: &str, mut at: usize) -> Vec<Bytes> {
    let b = src.as_bytes();
    // `(calc @a)` 는 안쪽 값과 같은 노드가 되고 범위만 괄호 전체다
    while b.get(at) == Some(&b'(') {
        at = skip_ws(src, at + 1);
        let end = word_end(src, at);
        if &src[at..end] == "calc" {
            at = skip_ws(src, end);
        }
    }
    while matches!(b.get(at), Some(b'@' | b'$' | b'.')) {
        at += 1;
    }
    let mut out = Vec::new();
    loop {
        let end = match b.get(at) {
            Some(b'"') => string_end(src, at),
            Some(_) => word_end(src, at),
            None => return out,
        };
        if end == at {
            return out;
        }
        out.push((at, end));
        if b.get(end) != Some(&b'.') {
            return out;
        }
        at = end + 1;
    }
}

/// 호출의 머리 `(이름 …)` 자리. 중위식이면 없다.
fn head_span(src: &str, mut at: usize, head: &str) -> Option<Bytes> {
    while src.as_bytes().get(at) == Some(&b'(') {
        let inner = skip_ws(src, at + 1);
        if src[inner..].starts_with(head) {
            let end = inner + head.len();
            if !is_ident(head) || word_end(src, inner) == end {
                return Some((inner, end));
            }
        }
        let end = word_end(src, inner);
        at = if &src[inner..end] == "calc" {
            skip_ws(src, end)
        } else {
            inner
        };
    }
    None
}

fn var(n: &Node) -> Option<&str> {
    match &n.kind {
        NodeKind::Var { name, path } if path.is_empty() => Some(name),
        _ => None,
    }
}

impl<'a> Index<'a> {
    pub fn new(file: &'a File) -> Self {
        let mut ix = Index {
            src: &file.src,
            scopes: Vec::new(),
            info: HashMap::new(),
            nodes: Vec::new(),
            mentions: Vec::new(),
            bad_types: Vec::new(),
            matches: Vec::new(),
        };
        for (i, d) in file.docs.iter().enumerate() {
            let scope = ix.scope(None, i, ScopeKind::Doc);
            if let Some(s) = d.label_span {
                ix.mention(bytes(s), What::DocLabel(i));
            }
            ix.node(&d.body, scope, Parent::Doc(i));
            for b in &d.schemas {
                ix.mention(bytes(b.span), What::Block);
                if b.is_let() {
                    ix.type_names(&b.entries, scope, i);
                } else {
                    ix.entries(&b.entries, scope, i, true);
                }
            }
        }
        ix
    }

    pub fn info(&self, n: &Node) -> Info<'a> {
        self.info[&std::ptr::from_ref(n)]
    }

    fn scope(&mut self, parent: Option<usize>, doc: usize, kind: ScopeKind<'a>) -> usize {
        self.scopes.push(Scope { parent, doc, kind });
        self.scopes.len() - 1
    }

    fn mention(&mut self, at: Bytes, what: What<'a>) {
        self.mentions.push(Mention { at, what });
    }

    fn bind(&mut self, scope: usize, n: &'a Node, bound: Bound<'a>) -> usize {
        match var(n) {
            Some(name) => self.bind_name(scope, name, bytes(n.span), bound),
            None => scope,
        }
    }

    fn bind_name(&mut self, scope: usize, name: &'a str, at: Bytes, bound: Bound<'a>) -> usize {
        let doc = self.scopes[scope].doc;
        let s = self.scope(Some(scope), doc, ScopeKind::Var { name, at, bound });
        self.mention(at, What::Bind(s));
        s
    }

    fn node(&mut self, n: &'a Node, scope: usize, parent: Parent<'a>) {
        self.info.insert(n, Info { scope, parent });
        self.nodes.push(n);
        let src = self.src;
        match &n.kind {
            NodeKind::Map(entries) => {
                let doc = self.scopes[scope].doc;
                let inner = self.scope(Some(scope), doc, ScopeKind::Map(n));
                for e in entries {
                    self.entry(n, e, inner);
                }
            }
            NodeKind::List(items) => {
                for (i, it) in items.iter().enumerate() {
                    match it {
                        Item::Value(v) => self.node(v, scope, Parent::Item(n, i)),
                        Item::Spread(v) => self.node(v, scope, Parent::Spread(n)),
                    }
                }
            }
            NodeKind::Ref(r) => {
                let mut spans = path_spans(src, n.span.start).into_iter();
                if r.doc.is_some() {
                    if let Some(at) = spans.next() {
                        self.mention(at, What::Label(n));
                    }
                }
                for (i, at) in spans.enumerate().take(r.path.len()) {
                    self.mention(at, What::Step(n, i));
                }
            }
            NodeKind::Param { path, .. } | NodeKind::Var { path, .. } => {
                for (i, at) in path_spans(src, n.span.start)
                    .into_iter()
                    .enumerate()
                    .take(path.len() + 1)
                {
                    self.mention(at, What::Step(n, i));
                }
            }
            NodeKind::Call { head, args } => {
                if let Some(at) = head_span(src, n.span.start, head) {
                    self.mention(at, What::Head(n));
                }
                self.call(n, head, args, scope);
            }
            NodeKind::Match { value, arms } => {
                self.matches.push(n);
                if let Some(at) = head_span(src, n.span.start, "match") {
                    self.mention(at, What::Head(n));
                }
                self.node(value, scope, Parent::Other);
                let doc = self.scopes[scope].doc;
                for a in arms {
                    if let Some(p) = &a.pattern {
                        self.schema(p, scope, doc);
                    }
                    if let Some(b) = &a.body {
                        self.node(b, scope, Parent::Arm(n));
                    }
                }
            }
            NodeKind::Apply { func, args } => {
                self.node(func, scope, Parent::Other);
                for (i, a) in args.iter().enumerate() {
                    self.node(a, scope, Parent::Arg(n, i));
                }
            }
            _ => {}
        }
    }

    fn entry(&mut self, map: &'a Node, e: &'a Entry, scope: usize) {
        match e {
            Entry::Pair {
                key: Key::Name(name, at),
                value,
            } => {
                let value_ = Some(value);
                self.mention(
                    bytes(*at),
                    What::Key {
                        map,
                        name,
                        value: value_,
                    },
                );
                self.node(value, scope, Parent::Key(map, name));
            }
            Entry::Pair {
                key: Key::Computed(k),
                value,
            } => {
                self.node(k, scope, Parent::Other);
                self.node(value, scope, Parent::Other);
            }
            Entry::Spread(v) => self.node(v, scope, Parent::Spread(map)),
            Entry::Mark {
                key, span, value, ..
            } => {
                let value = value.as_ref();
                // 표시 한 글자를 뺀 자리
                let at = (span.start + 1, span.end);
                self.mention(
                    at,
                    What::Key {
                        map,
                        name: key,
                        value,
                    },
                );
                if let Some(v) = value {
                    self.node(v, scope, Parent::Key(map, key));
                }
            }
            Entry::Let { value, .. } => self.node(value, scope, Parent::Other),
            Entry::Hidden { .. } => {}
        }
    }

    fn call(&mut self, n: &'a Node, head: &str, args: &'a [Node], mut scope: usize) {
        let list = |i: usize| match args.get(i).map(|a| &a.kind) {
            Some(NodeKind::List(items)) => Some(items),
            _ => None,
        };
        match (head, list(0)) {
            ("let", Some(binds)) => {
                self.skip(&args[0], scope);
                for pair in binds.chunks(2) {
                    let (Item::Value(name) | Item::Spread(name)) = &pair[0];
                    self.skip(name, scope);
                    if let Some(Item::Value(v) | Item::Spread(v)) = pair.get(1) {
                        self.node(v, scope, Parent::Other);
                        scope = self.bind(scope, name, Bound::Value(v));
                    }
                }
                for (i, a) in args.iter().enumerate().skip(1) {
                    self.node(a, scope, Parent::Arg(n, i));
                }
            }
            ("fn", Some(names)) => {
                self.skip(&args[0], scope);
                for (i, it) in names.iter().enumerate() {
                    let (Item::Value(name) | Item::Spread(name)) = it;
                    self.skip(name, scope);
                    scope = self.bind(scope, name, Bound::Arg(n, i));
                }
                for (i, a) in args.iter().enumerate().skip(1) {
                    self.node(a, scope, Parent::Arg(n, i));
                }
            }
            ("for", _) => {
                let outer = scope;
                for (i, a) in args.iter().enumerate() {
                    let word = i == 1 || i == 3 && var(a) == Some("where");
                    if i == 0 || word {
                        self.skip(a, outer);
                    } else if i == 2 {
                        self.node(a, outer, Parent::Arg(n, i));
                        scope = self.bind(outer, &args[0], Bound::Item(a));
                    } else {
                        self.node(a, scope, Parent::Arg(n, i));
                    }
                }
            }
            _ => {
                for (i, a) in args.iter().enumerate() {
                    self.node(a, scope, Parent::Arg(n, i));
                    if head == "import" && matches!(a.kind, NodeKind::Str(_)) {
                        match i {
                            0 => self.mention(bytes(a.span), What::ImportPath(n)),
                            1 => self.mention(bytes(a.span), What::ImportLabel(n)),
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    /// 값이 아닌 노드(묶는 이름, `in`)도 자리는 적어 둔다
    fn skip(&mut self, n: &'a Node, scope: usize) {
        let parent = Parent::Other;
        self.info.insert(n, Info { scope, parent });
    }

    // ── `$$` 블록 ──────────────────────────────────────────────

    fn entries(&mut self, entries: &'a [SchemaEntry], scope: usize, doc: usize, top: bool) {
        for e in entries {
            match e {
                SchemaEntry::Field {
                    key, schema, span, ..
                } => {
                    if let SchemaKey::Computed(n) = key {
                        self.node(n, scope, Parent::Other);
                    } else {
                        for (n, at) in path_spans(self.src, span.start).into_iter().enumerate() {
                            self.mention(
                                at,
                                What::Schema {
                                    doc,
                                    key,
                                    schema,
                                    n,
                                    top,
                                },
                            );
                        }
                    }
                    self.schema(schema, scope, doc);
                }
                SchemaEntry::Spread(s) => self.spread(s, scope, doc, top),
                SchemaEntry::Open(_) => {}
            }
        }
    }

    /// `$$let` 의 항목: 이름을 정한 자리와 그 스키마
    fn type_names(&mut self, entries: &'a [SchemaEntry], scope: usize, doc: usize) {
        for e in entries {
            match e {
                SchemaEntry::Field {
                    key: SchemaKey::Path(p),
                    schema,
                    span,
                    ..
                } => {
                    if let [Seg::Key(k)] = &p[..] {
                        self.mention((span.start, span.start + k.len()), What::TypeName(k));
                    }
                    self.schema(schema, scope, doc);
                }
                SchemaEntry::Spread(s) => self.spread(s, scope, doc, true),
                _ => {}
            }
        }
    }

    fn spread(&mut self, s: &'a SchemaSpread, scope: usize, doc: usize, top: bool) {
        match s {
            SchemaSpread::Entries(e) => self.entries(e, scope, doc, top),
            SchemaSpread::Import(n) => self.node(n, scope, Parent::Other),
            SchemaSpread::When(c, a) => {
                self.node(c, scope, Parent::Other);
                self.spread(a, scope, doc, top);
            }
            SchemaSpread::If(c, a, b) => {
                self.node(c, scope, Parent::Other);
                self.spread(a, scope, doc, top);
                self.spread(b, scope, doc, top);
            }
            SchemaSpread::Merge(all) => {
                all.iter().for_each(|s| self.spread(s, scope, doc, top));
            }
            SchemaSpread::For {
                var,
                var_span,
                list,
                cond,
                body,
            } => {
                self.node(list, scope, Parent::Other);
                let inner = self.bind_name(scope, var, bytes(*var_span), Bound::Item(list));
                if let Some(c) = cond {
                    self.node(c, inner, Parent::Other);
                }
                self.spread(body, inner, doc, top);
            }
        }
    }

    fn schema(&mut self, s: &'a SchemaNode, scope: usize, doc: usize) {
        match &s.kind {
            SchemaKind::Type(_) | SchemaKind::Literal(_) | SchemaKind::Nothing => {}
            SchemaKind::Named(name) => self.mention(bytes(s.span), What::TypeName(name)),
            SchemaKind::Invalid => self.bad_types.push(s),
            SchemaKind::Map(e) => self.entries(e, scope, doc, false),
            SchemaKind::List(a) | SchemaKind::Nullable(a) => self.schema(a, scope, doc),
            SchemaKind::Union(all) => all.iter().for_each(|a| self.schema(a, scope, doc)),
            SchemaKind::Fn(f) => {
                let args = f.required.iter().chain(&f.optional).chain(&f.rest);
                args.for_each(|a| self.schema(a, scope, doc));
                self.schema(&f.result, scope, doc);
            }
            SchemaKind::When(c, a) => {
                self.node(c, scope, Parent::Other);
                self.schema(a, scope, doc);
            }
            SchemaKind::If(c, a, b) => {
                self.node(c, scope, Parent::Other);
                self.schema(a, scope, doc);
                self.schema(b, scope, doc);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 경로의_칸별_자리() {
        let at = |s: &str| -> Vec<String> {
            path_spans(s, 0)
                .into_iter()
                .map(|(a, b)| s[a..b].to_string())
                .collect()
        };
        assert_eq!(at("$theme.size.0 x"), ["theme", "size", "0"]);
        assert_eq!(at("@..a.\"b.c\".d"), ["a", "\"b.c\"", "d"]);
        assert_eq!(at("(calc (@@l.a) )"), ["l", "a"]);
        assert_eq!(at("$theme."), ["theme"]);
    }
}
