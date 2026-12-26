//! 에디터 기능. 자리는 바이트 위치로 받는다.

use std::collections::HashMap;
use std::rc::Rc;

use daun::ast::*;
use daun::{Checked, Context, Value};
use lsp_types::{Diagnostic, DiagnosticSeverity, DocumentSymbol, Location, Range, SymbolKind};

use crate::builtins::builtin;
use crate::cases::missing;
use crate::index::*;
use crate::show;
use crate::store::{resolve, scan, File, Store};
use crate::text::{error_offset, path_uri, range};
use crate::world::*;

#[derive(Default)]
pub struct Ide {
    pub store: Rc<std::cell::RefCell<Store>>,
    /// 작업 폴더들
    pub roots: Vec<String>,
}

impl Ide {
    pub fn world(&self, path: &str) -> World {
        World::load(&self.store.borrow(), [path.to_string()])
    }

    fn check(&self, file: &File) -> Checked {
        let mut ctx = Context::new();
        let store = self.store.clone();
        let base = file.path.clone();
        // `@이름` 은 검사하는 파일 쪽의 모듈 폴더에서 찾는다
        ctx.set_loader(move |p| {
            let p = resolve(&base, p);
            store.borrow().get(&p).map(|f| f.src.clone())
        });
        ctx.check(&file.path, &file.src)
    }

    // ── 오류 ───────────────────────────────────────────────────

    pub fn diagnostics(&self, path: &str) -> Vec<Diagnostic> {
        let world = self.world(path);
        let Some(file) = world.files.first() else {
            return Vec::new();
        };
        let errors = if file.patch || !file.errors.is_empty() {
            file.errors.clone()
        } else {
            self.check(file).errors
        };
        let index = Index::new(file);
        let mut out: Vec<Diagnostic> = Vec::new();
        for e in errors {
            let real = e.file.as_deref().map(|f| resolve(path, f));
            let elsewhere = real.as_deref().filter(|f| *f != path);
            let mut message = match elsewhere {
                // 임포트한 파일의 오류는 임포트한 자리에 보인다
                Some(f) => format!(
                    "{}:{}:{}: {}",
                    relative(path, f),
                    e.line,
                    e.column,
                    e.message
                ),
                None => e.message.clone(),
            };
            if !e.chain.is_empty() {
                message.push_str(&format!("\n참조 경로: {}", e.chain.join(" → ")));
            }
            let (start, end) = match elsewhere {
                Some(f) => import_of(&world, &index, f),
                None => {
                    let at = error_offset(&file.src, e.line, e.column);
                    error_range(file, &index, at)
                }
            };
            let d = Diagnostic {
                range: range(&file.src, start, end),
                severity: Some(DiagnosticSeverity::ERROR),
                source: Some("daun".into()),
                message,
                ..Diagnostic::default()
            };
            if !out.contains(&d) {
                out.push(d);
            }
        }
        if file.errors.is_empty() {
            out.extend(missing_arms(&world));
        }
        out
    }

    // ── 이동 ───────────────────────────────────────────────────

    fn locate(&self, a: &Analysis, places: &[Place]) -> Vec<Location> {
        places
            .iter()
            .map(|p| {
                let f = a.file(p.file);
                Location {
                    uri: path_uri(&f.path),
                    range: range(&f.src, p.start, p.end),
                }
            })
            .collect()
    }

    /// 값을 정한 자리. 앱이 넣는 값이면 단언한 자리.
    pub fn definition(&self, path: &str, offset: usize) -> Vec<Location> {
        self.go(path, offset, |f| {
            if f.defs.is_empty() {
                f.types
            } else {
                f.defs
            }
        })
    }

    /// 모양을 단언한 자리
    pub fn type_definition(&self, path: &str, offset: usize) -> Vec<Location> {
        self.go(path, offset, |f| f.types)
    }

    fn go(&self, path: &str, offset: usize, pick: fn(Found) -> Vec<Place>) -> Vec<Location> {
        let world = self.world(path);
        if world.files.is_empty() {
            return Vec::new();
        }
        let a = Analysis::new(&world);
        match a.mention_at(0, offset) {
            Some(m) => self.locate(&a, &pick(a.found(0, &m))),
            None => Vec::new(),
        }
    }

    /// 작업 폴더 전체에서 같은 이름을 쓴 자리
    pub fn references(&self, path: &str, offset: usize, declaration: bool) -> Vec<Location> {
        let mut paths = vec![path.to_string()];
        paths.extend(self.store.borrow().opened().iter().map(|f| f.path.clone()));
        paths.extend(scan(&self.roots));
        let world = World::load(&self.store.borrow(), paths);
        if world.files.is_empty() {
            return Vec::new();
        }
        let a = Analysis::new(&world);
        let Some(m) = a.mention_at(0, offset) else {
            return Vec::new();
        };
        let found = a.found(0, &m);
        let mut target = if found.defs.is_empty() {
            found.types.clone()
        } else {
            found.defs.clone()
        };
        if matches!(m.what, What::Schema { .. }) {
            target.extend(&found.types);
        }
        // 정의를 모르는 플레이스홀더와 호스트 함수는 이 파일에서 같은 이름을 찾는다
        let loose = target.is_empty().then(|| loose_name(&m)).flatten();
        let mut out = Vec::new();
        for (f, index) in a.index.iter().enumerate() {
            for x in &index.mentions {
                a.reset();
                let own = Place {
                    file: f,
                    start: x.at.0,
                    end: x.at.1,
                };
                let same = match &loose {
                    Some(n) => f == 0 && loose_name(x).as_ref() == Some(n),
                    None => {
                        let g = a.found(f, x);
                        g.defs.iter().chain(&g.types).any(|p| target.contains(p))
                    }
                };
                if same && (declaration || !target.contains(&own)) && !out.contains(&own) {
                    out.push(own);
                }
            }
        }
        self.locate(&a, &out)
    }

    // ── 호버 ───────────────────────────────────────────────────

    /// (마크다운, 이름의 범위)
    pub fn hover(&self, path: &str, offset: usize) -> Option<(String, Range)> {
        let world = self.world(path);
        let file = world.files.first()?;
        let a = Analysis::new(&world);
        let m = a.mention_at(0, offset)?;
        let name = &file.src[m.at.0..m.at.1];
        let at = range(&file.src, m.at.0, m.at.1);
        let code = |s: &str| format!("```daun\n{s}\n```");
        let found = a.found(0, &m);
        let place = found.defs.first().or(found.types.first()).copied();
        let mut parts = Vec::new();
        match m.what {
            What::Head(n) if a.binding(0, n, name).is_none() => {
                let hosts = a.host(0, name);
                if let Some(b) = builtin(name) {
                    parts.push(code(b.usage));
                    parts.push(b.about.into());
                } else if hosts.is_empty() {
                    parts.push(code(name));
                    parts.push(
                        "앱이 등록하는 함수입니다. `$$` 블록에 타입을 적으면 인자를 검사합니다."
                            .into(),
                    );
                } else {
                    for s in host_types(&a, 0, name) {
                        parts.push(code(&show::typed(name, &s)));
                    }
                }
            }
            // `(map abs …)` 처럼 이름으로 넘긴 내장 함수
            What::Step(n, 0)
                if found.defs.is_empty()
                    && matches!(n.kind, NodeKind::Var { .. })
                    && builtin(name).is_some() =>
            {
                let b = builtin(name)?;
                parts.push(code(b.usage));
                parts.push(b.about.into());
            }
            What::ImportPath(_) | What::ImportLabel(_) | What::Block => {
                parts.push(code(name));
            }
            _ => {
                let mut text = match m.what {
                    What::Step(n, 0) if matches!(n.kind, NodeKind::Param { .. }) => {
                        format!("${name}")
                    }
                    What::Schema {
                        key: SchemaKey::Param { .. },
                        n: 0,
                        ..
                    } => format!("${name}"),
                    What::Label(_) => format!("@@{name}"),
                    _ => name.to_string(),
                };
                let ty = show::type_of(&a, &found.vals);
                if let Some(t) = &ty {
                    text = show::typed(&text, t);
                }
                if let Some(v) = self.value_of(&a, &found.vals) {
                    text.push_str(&format!(" = {v}"));
                }
                parts.push(code(&text));
                let param =
                    matches!(m.what, What::Step(n, _) if matches!(n.kind, NodeKind::Param { .. }));
                if param && ty.is_none() {
                    parts.push(
                        "앱이 넣는 값입니다. `$$` 블록에 타입을 적으면 검사와 자동완성이 됩니다."
                            .into(),
                    );
                }
            }
        }
        if let Some(p) = place {
            let f = a.file(p.file);
            parts.extend(show::comment(f, p));
            if p.file != 0 {
                parts.push(format!("`{}`", relative(path, &f.path)));
            }
        }
        // 직접 쓴 키에는 단언에 적은 설명도 보인다
        if let (Some(_), Some(p)) = (found.defs.first(), found.types.first()) {
            parts.extend(show::comment(a.file(p.file), *p));
        }
        // 타입이 $$let 의 이름이면 그 정의와 설명
        if !matches!(m.what, What::TypeName(_)) {
            let mut shown = Vec::new();
            for (f, s) in a.schemas(&found.vals) {
                let Some(name) = named_in(s) else { continue };
                let Some((g, def, at)) = a.named(f, name, 0) else {
                    continue;
                };
                if shown.contains(&at) {
                    continue;
                }
                shown.push(at);
                parts.push(code(&show::typed(name, &show::schema(a.file(g), def))));
                parts.extend(show::comment(a.file(g), at));
            }
        }
        Some((parts.join("\n\n"), at))
    }

    /// 데이터에 적힌 값의 계산 결과
    fn value_of(&self, a: &Analysis, vals: &[Val]) -> Option<String> {
        let (f, n) = vals.iter().find_map(|v| match v {
            Val::Node(f, n) => Some((*f, *n)),
            _ => None,
        })?;
        let literal = match &n.kind {
            NodeKind::Null => Some(Value::Null),
            NodeKind::Bool(b) => Some(Value::Bool(*b)),
            NodeKind::Int(i) => Some(Value::Int(*i)),
            NodeKind::Float(x) => Some(Value::Float(*x)),
            NodeKind::Str(s) => Some(Value::Str(s.clone())),
            _ => None,
        };
        let v = literal.or_else(|| {
            let values = self.check(a.file(f)).values;
            values
                .into_iter()
                .find(|(s, _)| (s.start, s.end) == (n.span.start, n.span.end))
                .map(|(_, v)| v)
        })?;
        Some(show::value(&v))
    }

    // ── 문서 개요 ──────────────────────────────────────────────

    pub fn symbols(&self, path: &str) -> Vec<DocumentSymbol> {
        let Ok(file) = self.store.borrow().get(path) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for d in &file.docs {
            let mut inner = keys(&file, &d.body);
            for b in &d.schemas {
                let end = b.entries.iter().map(entry_end).max().unwrap_or(0);
                let name = format!("$${}", b.name.as_deref().unwrap_or(""));
                inner.push(symbol(
                    &file,
                    name,
                    SymbolKind::INTERFACE,
                    (b.span.start, end),
                    bytes(b.span),
                    Vec::new(),
                ));
            }
            match (&d.label, d.label_span) {
                (Some(l), Some(s)) => out.push(symbol(
                    &file,
                    l.clone(),
                    SymbolKind::MODULE,
                    (s.start, d.span.end),
                    bytes(s),
                    inner,
                )),
                _ => out.extend(inner),
            }
        }
        out
    }
}

/// `else` 가 없고 단언된 타입의 갈래가 빠진 `match`
fn missing_arms(world: &World) -> Vec<Diagnostic> {
    let a = Analysis::new(world);
    let file = a.file(0);
    let mut out = Vec::new();
    for m in &a.index[0].matches {
        a.reset();
        let names: Vec<String> = missing(&a, m).iter().map(|c| c.to_string()).collect();
        if names.is_empty() {
            continue;
        }
        let mut heads = a.index[0].mentions.iter();
        let head = heads.find(|x| matches!(x.what, What::Head(n) if std::ptr::eq(n, *m)));
        let (start, end) = head.map_or(bytes(m.span), |x| x.at);
        out.push(Diagnostic {
            range: range(&file.src, start, end),
            severity: Some(DiagnosticSeverity::WARNING),
            source: Some("daun".into()),
            message: format!("빠진 갈래가 있습니다: {}", names.join(", ")),
            ..Diagnostic::default()
        });
    }
    out
}

/// `A`, `A?`, `[A]` 의 이름 `A`
fn named_in(s: &SchemaNode) -> Option<&str> {
    match &s.kind {
        SchemaKind::Named(n) => Some(n),
        SchemaKind::Nullable(a) | SchemaKind::List(a) => named_in(a),
        _ => None,
    }
}

/// `host` 함수의 타입을 쓴 그대로
pub fn host_types(a: &Analysis, file: usize, name: &str) -> Vec<String> {
    let hosts: Vec<Place> = a.host(file, name).into_iter().map(|h| h.0).collect();
    let mut out = Vec::new();
    for x in a.asserts(file) {
        if x.path.len() == 1 && x.path[0] == name && hosts.contains(&x.at[0]) {
            out.push(show::schema(a.file(x.file), x.schema));
        }
    }
    out
}

/// 정의를 몰라도 같은 것으로 볼 이름
fn loose_name(m: &Mention) -> Option<String> {
    match m.what {
        What::Step(n, i) => match &n.kind {
            NodeKind::Param { name, path } => Some(format!("${name}{:?}", &path[..i])),
            _ => None,
        },
        What::Head(n) => match &n.kind {
            NodeKind::Call { head, .. } if builtin(head).is_none() => Some(head.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// 오류 자리에서 시작하는 가장 짧은 값, 없으면 낱말 하나
fn error_range(file: &File, index: &Index, at: usize) -> Bytes {
    let src = &file.src;
    let node = index
        .nodes
        .iter()
        .filter(|n| n.span.start == at && n.span.end > at)
        .map(|n| n.span.end)
        .min();
    let name = index
        .mentions
        .iter()
        .filter(|m| m.at.0 == at)
        .map(|m| m.at.1)
        .min();
    let line_end = at + src[at..].find('\n').unwrap_or(src.len() - at);
    if let Some(end) = name.or(node) {
        // 여러 줄에 걸친 값은 첫 줄만 표시한다
        return (at, end.min(line_end).max(at + 1).min(src.len()));
    }
    let word = src[at..line_end]
        .find(|c: char| !c.is_alphanumeric() && c != '_')
        .unwrap_or(line_end - at);
    let one = src[at..line_end].chars().next().map_or(0, char::len_utf8);
    if word.max(one) == 0 {
        // 줄 끝의 오류는 앞 글자에 보인다
        let back = src[..at].chars().next_back().filter(|c| *c != '\n');
        return (at - back.map_or(0, char::len_utf8), at);
    }
    (at, at + word.max(one))
}

/// `target` 파일을 (다른 파일을 거쳐서라도) 임포트하는 자리
fn import_of(world: &World, index: &Index, target: &str) -> Bytes {
    let indexes: HashMap<usize, Index> = (1..world.files.len())
        .map(|i| (i, Index::new(&world.files[i])))
        .collect();
    let mut first = None;
    for n in &index.nodes {
        let Some(f) = import_path(n).and_then(|p| world.imported(0, p)) else {
            continue;
        };
        first = first.or(Some(bytes(n.span)));
        let mut seen = vec![f];
        let mut i = 0;
        while i < seen.len() {
            let f = seen[i];
            if world.files[f].path == target {
                return bytes(n.span);
            }
            for n in indexes.get(&f).map_or(&[][..], |x| &x.nodes) {
                if let Some(g) = import_path(n).and_then(|p| world.imported(f, p)) {
                    if !seen.contains(&g) {
                        seen.push(g);
                    }
                }
            }
            i += 1;
        }
    }
    first.unwrap_or((0, 0))
}

/// `from` 파일이 있는 폴더에서 `to` 로 가는 상대 경로
pub fn relative(from: &str, to: &str) -> String {
    let a: Vec<&str> = from.split('/').collect();
    let b: Vec<&str> = to.split('/').collect();
    let dir = &a[..a.len() - 1];
    let same = dir
        .iter()
        .zip(&b[..b.len() - 1])
        .take_while(|(x, y)| x == y)
        .count();
    let mut out: Vec<&str> = vec![".."; dir.len() - same];
    out.extend(&b[same..]);
    out.join("/")
}

#[allow(deprecated)] // `deprecated` 칸도 채워야 만들 수 있다
fn symbol(
    file: &File,
    name: String,
    kind: SymbolKind,
    whole: Bytes,
    at: Bytes,
    children: Vec<DocumentSymbol>,
) -> DocumentSymbol {
    let end = whole.1.max(at.1);
    let end = whole.0 + file.src[whole.0..end].trim_end().len();
    DocumentSymbol {
        name,
        detail: None,
        kind,
        tags: None,
        deprecated: None,
        range: range(&file.src, whole.0, end.max(at.1)),
        selection_range: range(&file.src, at.0, at.1),
        children: Some(children),
    }
}

fn keys(file: &File, n: &Node) -> Vec<DocumentSymbol> {
    let NodeKind::Map(entries) = &n.kind else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in entries {
        let (name, span, value) = match e {
            Entry::Pair {
                key: Key::Name(name, span),
                value,
            } => (name, span, Some(value)),
            Entry::Mark {
                key, span, value, ..
            } => (key, span, value.as_ref()),
            _ => continue,
        };
        let kind = match value.map(|v| &v.kind) {
            Some(NodeKind::Map(_)) => SymbolKind::OBJECT,
            Some(NodeKind::List(_)) => SymbolKind::ARRAY,
            Some(NodeKind::Call { head, .. }) if head == "fn" => SymbolKind::FUNCTION,
            _ => SymbolKind::PROPERTY,
        };
        let end = value.map_or(span.end, |v| v.span.end);
        // 빈 이름은 에디터가 받지 않는다
        let name = if name.is_empty() { "\"\"" } else { name };
        out.push(symbol(
            file,
            name.to_string(),
            kind,
            (span.start, end),
            bytes(*span),
            value.map_or_else(Vec::new, |v| keys(file, v)),
        ));
    }
    out
}

fn entry_end(e: &SchemaEntry) -> usize {
    match e {
        SchemaEntry::Field { schema, .. } => schema.span.end,
        SchemaEntry::Open(s) => s.end,
        SchemaEntry::Spread(s) => spread_end(s),
    }
}

fn spread_end(s: &SchemaSpread) -> usize {
    match s {
        SchemaSpread::Entries(e) => e.iter().map(entry_end).max().unwrap_or(0),
        SchemaSpread::Import(n) => n.span.end,
        SchemaSpread::When(_, a) | SchemaSpread::For { body: a, .. } => spread_end(a),
        SchemaSpread::If(_, _, b) => spread_end(b),
        SchemaSpread::Merge(all) => all.iter().map(spread_end).max().unwrap_or(0),
    }
}
