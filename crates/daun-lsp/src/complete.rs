//! 자동완성. 커서 자리에 표식 이름을 끼워 다시 읽고, 표식이 놓인 자리에서 올 수 있는 것을 찾는다.

use daun::ast::*;
use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionItemLabelDetails, CompletionTextEdit,
    Documentation, MarkupContent, MarkupKind, TextEdit,
};

use crate::builtins::{builtin, BUILTINS};
use crate::cases::{alternatives, cases, Case};
use crate::ide::{host_types, relative, Ide};
use crate::index::*;
use crate::show;
use crate::store::{modules, scan, File};
use crate::text::{is_ident, range};
use crate::world::*;

const MARK: &str = "daun_cursor_";

/// 커서가 놓인 글의 종류
enum Lex {
    Code,
    /// 따옴표 문자열 안. 여는 따옴표의 자리.
    Str(usize),
    /// 주석이나 `"""` 문자열 안
    Text,
}

fn lex(src: &str, offset: usize) -> Lex {
    let b = src.as_bytes();
    let mut i = 0;
    while i < offset {
        if b[i] == b'#' {
            i += src[i..].find('\n').unwrap_or(src.len() - i);
            if i >= offset {
                return Lex::Text;
            }
        } else if src[i..].starts_with("\"\"\"") {
            i = match src[i + 3..].find("\"\"\"") {
                Some(n) => i + 3 + n + 3,
                None => src.len() + 1,
            };
            if i > offset {
                return Lex::Text;
            }
        } else if b[i] == b'"' {
            let start = i;
            i += 1;
            while i < b.len() && b[i] != b'"' && b[i] != b'\n' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            if i >= offset {
                return Lex::Str(start);
            }
            i += 1;
        } else {
            i += 1;
        }
    }
    Lex::Code
}

struct Items {
    out: Vec<CompletionItem>,
    /// 바꿀 범위
    at: lsp_types::Range,
}

impl Items {
    fn add(
        &mut self,
        label: &str,
        insert: String,
        kind: CompletionItemKind,
    ) -> &mut CompletionItem {
        // 다른 갈래에서 온 같은 이름은 한 번만 보인다
        if let Some(i) = self.out.iter().position(|x| x.label == label) {
            return &mut self.out[i];
        }
        self.out.push(CompletionItem {
            label: label.to_string(),
            kind: Some(kind),
            // 쓴 순서대로 보인다
            sort_text: Some(format!("{:05}", self.out.len())),
            filter_text: Some(insert.clone()),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range: self.at,
                new_text: insert,
            })),
            ..CompletionItem::default()
        });
        self.out.last_mut().unwrap()
    }

    /// 스키마에 적은 값. `quote`: 따옴표까지 넣는다.
    fn literal(&mut self, l: &Literal, quote: bool, tail: &str) {
        if !quote && !matches!(l, Literal::Str(_)) {
            return;
        }
        let full = match l {
            Literal::Str(s) => {
                format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
            }
            l => l.to_string(),
        };
        let text = if quote {
            format!("{full}{tail}")
        } else {
            full[1..full.len() - 1].to_string()
        };
        self.add(&full, text, CompletionItemKind::ENUM_MEMBER);
    }

    fn names<'a>(&mut self, a: &Analysis<'a>, members: Vec<Member<'a>>, tail: &str) {
        for m in members {
            if m.name == MARK {
                continue;
            }
            let ty = show::type_of(a, &m.found.vals);
            let function = ty.as_ref().is_some_and(|t| t.starts_with("fn("));
            let key = show::key(&m.name);
            let item = self.add(
                &key,
                format!("{key}{tail}"),
                if function {
                    CompletionItemKind::FUNCTION
                } else {
                    CompletionItemKind::FIELD
                },
            );
            detail(item, ty);
            if m.optional && !tail.is_empty() {
                item.label_details = Some(CompletionItemLabelDetails {
                    detail: Some("?".into()),
                    description: None,
                });
            }
            let place = m.found.defs.first().or(m.found.types.first());
            item.documentation = place.and_then(|p| docs(show::comment(a.file(p.file), *p)));
        }
    }
}

fn detail(item: &mut CompletionItem, ty: Option<String>) {
    // 여러 줄 타입은 주석을 빼고 한 줄로 줄인다
    item.detail = ty.map(|t| {
        let lines = t.lines().filter(|l| !l.trim_start().starts_with('#'));
        let one: Vec<&str> = lines.flat_map(str::split_whitespace).collect();
        let one = one.join(" ");
        match one.char_indices().nth(80) {
            Some((i, _)) => format!("{}…", &one[..i]),
            None => one,
        }
    });
}

fn docs(text: Option<String>) -> Option<Documentation> {
    text.map(|value| {
        Documentation::MarkupContent(MarkupContent {
            kind: MarkupKind::Markdown,
            value,
        })
    })
}

fn is_mark(s: &Seg) -> bool {
    matches!(s, Seg::Key(k) if k == MARK)
}

impl Ide {
    pub fn complete(&self, path: &str, offset: usize) -> Vec<CompletionItem> {
        let Ok(file) = self.store.borrow().get(path) else {
            return Vec::new();
        };
        let src = &file.src;
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let (start, end, texts) = match lex(src, offset) {
            Lex::Text => return Vec::new(),
            Lex::Str(open) => {
                let line = &src[offset..];
                let line = &line[..line.find('\n').unwrap_or(line.len())];
                let end = offset + line.find('"').unwrap_or(0);
                let close = if line.contains('"') { "" } else { "\"" };
                // `$$이름` 자리는 `$$` 로 시작해야 읽힌다
                let texts = vec![format!("{MARK}{close}"), format!("$${MARK}{close}")];
                (open + 1, end, texts)
            }
            Lex::Code => {
                let start = offset - src[..offset].chars().rev().take_while(|c| word(*c)).count();
                let end = offset + src[offset..].chars().take_while(|c| word(*c)).count();
                let line = src[..start].rfind('\n').map_or(0, |i| i + 1);
                let lead = src[line..start].trim_start_matches([' ', '-']);
                let mut texts = vec![MARK.to_string()];
                // 줄 처음에서는 키를 쓰는 중으로 먼저 본다
                if lead.is_empty() || lead == "$" || lead.ends_with(['{', ',', '.', ' ']) {
                    let key = format!("{MARK}: null");
                    texts.insert(if lead.is_empty() { 0 } else { 1 }, key);
                }
                (start, end, texts)
            }
        };
        let mut items = Items {
            out: Vec::new(),
            at: range(src, start, end),
        };
        for text in texts {
            let marked = format!("{}{text}{}", &src[..start], &src[end..]);
            let f = File::new(path, marked);
            let world = World::with_file(&self.store.borrow(), f);
            let a = Analysis::new(&world);
            if self.at_mark(&a, start, &mut items) && !items.out.is_empty() {
                break;
            }
        }
        items.out
    }

    /// 표식을 찾았으면 참
    fn at_mark(&self, a: &Analysis, start: usize, items: &mut Items) -> bool {
        let index = &a.index[0];
        let src = &a.file(0).src;
        // `(이름` 자리: 묶음 괄호로 읽혔더라도 함수가 올 수 있다
        let after_paren = src[..start].ends_with('(');
        for m in &index.mentions {
            match m.what {
                What::Step(n, i) => match &n.kind {
                    NodeKind::Ref(r) if r.path.get(i).is_some_and(is_mark) => {
                        let before = a.path(0, n, i);
                        let mut found = a.members(&before.vals);
                        if i == 0 && r.doc.is_none() {
                            // 자기 자신을 가리키면 순환이다
                            let own = match a.index[0].info(n).parent {
                                Parent::Key(_, k) => Some(k),
                                _ => None,
                            };
                            found.retain(|m| Some(m.name.as_str()) != own);
                        }
                        items.names(a, found, "");
                        return true;
                    }
                    NodeKind::Param { name, .. } if i == 0 && name == MARK => {
                        self.params(a, items);
                        return true;
                    }
                    NodeKind::Var { name, .. } if i == 0 && name == MARK => {
                        self.value(a, n, after_paren, items);
                        return true;
                    }
                    NodeKind::Param { path, .. } | NodeKind::Var { path, .. }
                        if i > 0 && is_mark(&path[i - 1]) =>
                    {
                        let before = a.path(0, n, i);
                        items.names(a, a.members(&before.vals), "");
                        return true;
                    }
                    _ => {}
                },
                What::Label(n) => {
                    if matches!(&n.kind, NodeKind::Ref(r) if r.doc.as_deref() == Some(MARK)) {
                        for l in a.file(0).docs.iter().filter_map(|d| d.label.as_ref()) {
                            items.add(l, l.clone(), CompletionItemKind::MODULE);
                        }
                        return true;
                    }
                }
                What::Head(n) => {
                    if matches!(&n.kind, NodeKind::Call { head, .. } if head == MARK) {
                        self.functions(a, n, items);
                        return true;
                    }
                }
                What::Key { map, name, .. } if name == MARK => {
                    self.keys(a, map, items);
                    return true;
                }
                What::Schema {
                    doc, key, n, top, ..
                } => match key {
                    SchemaKey::Path(p) if p.get(n).is_some_and(is_mark) => {
                        if top {
                            self.targets(a, doc, &p[..n], items);
                        }
                        return true;
                    }
                    SchemaKey::Param { name, .. } if n == 0 && name == MARK => {
                        self.params(a, items);
                        return true;
                    }
                    SchemaKey::Param { path, .. } if n > 0 && is_mark(&path[n - 1]) => return true,
                    _ => {}
                },
                What::Bind(s) => {
                    if matches!(index.scopes[s].kind, ScopeKind::Var { name, .. } if name == MARK) {
                        return true;
                    }
                }
                _ => {}
            }
        }
        for m in &index.matches {
            if let Some(found) = self.pattern(a, m, items) {
                return found;
            }
        }
        for s in &index.bad_types {
            if src[s.span.start..].starts_with(MARK) {
                for t in BasicType::ALL {
                    items.add(t.name(), t.name().into(), CompletionItemKind::KEYWORD);
                }
                let f = items.add("fn", "fn".into(), CompletionItemKind::KEYWORD);
                f.detail = Some("fn(인자 타입, …) -> 결과 타입".into());
                return true;
            }
        }
        for n in &index.nodes {
            if let NodeKind::Str(s) = &n.kind {
                if s.strip_prefix("$$").unwrap_or(s) == MARK {
                    return self.string(a, n, items);
                }
            }
        }
        false
    }

    /// `match` 의 패턴 자리: 값의 타입에서 아직 쓰지 않은 갈래.
    /// 표식이 이 `match` 의 패턴이 아니면 `None`, 표식을 키로 끼운 글이라 읽을 수 없으면 거짓.
    fn pattern<'a>(&self, a: &Analysis<'a>, m: &'a Node, items: &mut Items) -> Option<bool> {
        let NodeKind::Match { value, arms } = &m.kind else {
            return None;
        };
        let src = &a.file(0).src;
        let mut used = Vec::new();
        let mut here = None;
        for p in arms.iter().flat_map(|a| &a.pattern) {
            for s in alternatives(p) {
                let text = &src[s.span.start..s.span.end];
                if text.trim_matches('"') == MARK {
                    here = Some((text.starts_with('"'), p.span.end));
                } else {
                    used.push(text);
                }
            }
        }
        let (quoted, end) = here?;
        if src[end..].starts_with(": null") {
            return Some(false);
        }
        // 이미 `->` 나 `|` 가 있으면 패턴만 넣는다
        let after = src[end..].trim_start();
        let tail = if after.starts_with("->") || after.starts_with('|') {
            ""
        } else {
            " -> "
        };
        for c in cases(a, value).unwrap_or_default() {
            if used.contains(&c.to_string().as_str()) {
                continue;
            }
            match c {
                Case::Literal(l) => items.literal(&l, !quoted, tail),
                Case::Type(t) if !quoted => {
                    let text = format!("{}{tail}", t.name());
                    items.add(t.name(), text, CompletionItemKind::KEYWORD);
                }
                Case::Type(_) => {}
            }
        }
        if !quoted {
            items.add("else", format!("else{tail}"), CompletionItemKind::KEYWORD);
            for t in BasicType::ALL {
                let text = format!("{}{tail}", t.name());
                items.add(t.name(), text, CompletionItemKind::KEYWORD);
            }
        }
        Some(true)
    }

    /// `$이름`: 단언한 것과 이 파일에서 쓴 것
    fn params(&self, a: &Analysis, items: &mut Items) {
        let base = [Val::Assert(Target::Params(0), Vec::new())];
        items.names(a, a.members(&base), "");
        for n in &a.index[0].nodes {
            if let NodeKind::Param { name, .. } = &n.kind {
                if name != MARK {
                    items.add(name, name.clone(), CompletionItemKind::VARIABLE);
                }
            }
        }
        for i in &mut items.out {
            i.kind = Some(CompletionItemKind::VARIABLE);
        }
    }

    fn variables(&self, a: &Analysis, n: &Node, items: &mut Items) {
        let mut at = Some(a.index[0].info(n).scope);
        while let Some(i) = at {
            let s = &a.index[0].scopes[i];
            if let ScopeKind::Var { name, at, .. } = s.kind {
                if name != MARK {
                    let m = Mention {
                        at,
                        what: What::Bind(i),
                    };
                    let ty = show::type_of(a, &a.found(0, &m).vals);
                    let item = items.add(name, name.into(), CompletionItemKind::VARIABLE);
                    detail(item, ty);
                }
            }
            at = s.parent;
        }
    }

    fn functions(&self, a: &Analysis, n: &Node, items: &mut Items) {
        self.variables(a, n, items);
        let named = a.asserts(0).iter().filter(|x| x.path.len() == 1);
        for x in named {
            let name = &x.path[0];
            // `_` 로 시작하는 단언은 문서의 함수이고 `(@_f …)` 로 부른다
            if let Some(t) = host_types(a, 0, name).into_iter().next() {
                if !name.starts_with('_') {
                    let f = items.add(name, name.clone(), CompletionItemKind::FUNCTION);
                    detail(f, Some(t));
                    let p = x.at[0];
                    f.documentation = docs(show::comment(a.file(p.file), p));
                }
            }
        }
        for n in &a.index[0].nodes {
            if let NodeKind::Call { head, .. } = &n.kind {
                if is_ident(head) && head != MARK && builtin(head).is_none() {
                    items.add(head, head.clone(), CompletionItemKind::FUNCTION);
                }
            }
        }
        for b in BUILTINS {
            let kind = if b.form {
                CompletionItemKind::KEYWORD
            } else {
                CompletionItemKind::FUNCTION
            };
            let f = items.add(b.name, b.name.into(), kind);
            f.detail = b.usage.lines().next().map(str::to_string);
            f.documentation = docs(Some(b.about.into()));
        }
    }

    /// 값 자리: 허용된 값, 지역 변수, 상수
    fn value<'a>(&self, a: &Analysis<'a>, n: &'a Node, after_paren: bool, items: &mut Items) {
        self.literals(a, n, true, items);
        // `(map 함수 …)` 의 함수 자리에는 내장 함수도 이름으로 쓴다
        let passed = match a.index[0].info(n).parent {
            Parent::Arg(call, 0) => matches!(&call.kind, NodeKind::Call { head, .. }
                if matches!(head.as_str(), "map" | "filter" | "fold" | "flatmap")),
            _ => false,
        };
        if after_paren || passed {
            self.functions(a, n, items);
        } else {
            self.variables(a, n, items);
        }
        for (k, about) in [("true", "bool"), ("false", "bool"), ("null", "null")] {
            let item = items.add(k, k.into(), CompletionItemKind::CONSTANT);
            item.detail = Some(about.into());
        }
    }

    /// 자리에 단언된 문자열들. `quote`: 따옴표까지 넣는다.
    fn literals<'a>(&self, a: &Analysis<'a>, n: &'a Node, quote: bool, items: &mut Items) {
        for (_, s) in a.type_leaves(&a.expected(0, n)) {
            if let SchemaKind::Literal(l) = &s.kind {
                items.literal(l, quote, "");
            }
        }
    }

    fn string<'a>(&self, a: &Analysis<'a>, n: &'a Node, items: &mut Items) -> bool {
        let Parent::Arg(call, i) = a.index[0].info(n).parent else {
            self.literals(a, n, false, items);
            return true;
        };
        let NodeKind::Call { head, args } = &call.kind else {
            self.literals(a, n, false, items);
            return true;
        };
        match (head.as_str(), i) {
            ("import", 0) => {
                let own = &a.file(0).path;
                let mut all = scan(&self.roots);
                all.extend(self.store.borrow().opened().iter().map(|f| f.path.clone()));
                let mut all: Vec<String> = all
                    .iter()
                    .filter(|p| *p != own)
                    .map(|p| relative(own, p))
                    .collect();
                // 가까운 파일부터. 모듈이 맨 앞에 온다
                all.sort_by_key(|p| (p.matches('/').count(), p.clone()));
                all.splice(0..0, modules(own));
                for p in all {
                    items.add(&p, p.clone(), CompletionItemKind::FILE);
                }
            }
            ("import", 1) => {
                let target = import_path(call).and_then(|p| a.world.imported(0, p));
                for d in target.map_or(&[][..], |t| &a.file(t).docs) {
                    if let Some(l) = &d.label {
                        items.add(l, l.clone(), CompletionItemKind::MODULE);
                    }
                    for b in d.schemas.iter().filter_map(|b| b.name.as_ref()) {
                        let name = format!("$${b}");
                        items.add(&name, name.clone(), CompletionItemKind::INTERFACE);
                    }
                }
            }
            // `(get 값 "키")`
            ("get", 1..) => {
                let mut vals = vec![Val::Node(0, &args[0])];
                for k in &args[1..i] {
                    vals = match &k.kind {
                        NodeKind::Str(s) => a.step(&vals, Step::Key(s)).vals,
                        _ => a.step(&vals, Step::Any).vals,
                    };
                }
                for m in a.members(&vals) {
                    items.add(&m.name, m.name.clone(), CompletionItemKind::FIELD);
                }
            }
            _ => self.literals(a, n, false, items),
        }
        true
    }

    /// 맵의 키 자리: 단언된 키 가운데 아직 쓰지 않은 것
    fn keys<'a>(&self, a: &Analysis<'a>, map: &'a Node, items: &mut Items) {
        let NodeKind::Map(entries) = &map.kind else {
            return;
        };
        let used: Vec<&str> = entries
            .iter()
            .filter_map(|e| match e {
                Entry::Pair {
                    key: Key::Name(k, _),
                    ..
                } => Some(k.as_str()),
                _ => None,
            })
            .collect();
        // 호스트 함수의 단언은 키가 아니다
        let root = matches!(a.index[0].info(map).parent, Parent::Doc(_));
        let mut all = a.members(&a.expected(0, map));
        all.retain(|m| {
            let host = root && !m.name.starts_with('_') && !a.host(0, &m.name).is_empty();
            !used.contains(&m.name.as_str()) && !host
        });
        all.sort_by_key(|m| m.optional);
        // 이미 `:` 가 있으면 이름만 바꾼다
        let src = &a.file(0).src;
        let marked = src.find(MARK).map_or("", |i| &src[i + MARK.len()..]);
        let typed = marked.trim_start_matches('"').trim_start().starts_with(':')
            && !marked.starts_with(": null");
        items.names(a, all, if typed { "" } else { ": " });
    }

    /// `$$` 블록 바로 아래의 대상: 문서의 키와 단언하지 않은 호스트 함수
    fn targets<'a>(&self, a: &Analysis<'a>, doc: usize, path: &[Seg], items: &mut Items) {
        let body = Val::Node(0, &a.file(0).docs[doc].body);
        let mut vals = vec![body];
        for s in path {
            vals = a.step(&vals, step_of(s)).vals;
        }
        items.names(a, a.members(&vals), "");
        if path.is_empty() {
            for n in &a.index[0].nodes {
                if let NodeKind::Call { head, .. } = &n.kind {
                    let bound = a.binding(0, n, head).is_some();
                    if is_ident(head) && builtin(head).is_none() && !bound {
                        items.add(head, head.clone(), CompletionItemKind::FUNCTION);
                    }
                }
            }
        }
    }
}
