//! 임포트: 평가 전에 `(import "경로")` 가 가리키는 파일을 모두 불러와 파싱한다.
//!
//! - 경로는 문자열 리터럴만 쓸 수 있다. 그래서 평가하기 전에 어떤 파일이 필요한지 다 안다.
//! - 상대 경로는 임포트하는 파일의 폴더 기준이다. 이름 없는 소스면 그대로 쓴다.
//! - `@이름` 은 파일이 아니라 앱이 등록한 모듈이다. 어디서 임포트하든 같은 것을 가리킨다.
//! - 순환 임포트(a → b → a)는 오류다.

use std::collections::HashMap;
use std::rc::Rc;

use crate::ast::*;
use crate::error::Error;
use crate::Context;

type R<T> = Result<T, Error>;

/// 불러온 파일 하나
pub(crate) struct Loaded {
    pub name: String,
    pub src: Rc<str>,
    pub docs: Rc<Vec<Document>>,
}

/// 평가 단위의 파일들. 처음 `roots` 개는 호출한 쪽이 준 파일(원본, 패치), 그 뒤는 임포트한 파일.
pub(crate) struct ImportSet {
    pub loaded: Vec<Loaded>,
    /// (임포트하는 파일 번호, 쓴 경로) → 파일 번호
    pub edges: HashMap<(usize, String), usize>,
}

/// `base` 파일 기준으로 `rel` 을 푼다. `/` 로 잇고 `.`, `..` 를 정리한다.
pub(crate) fn resolve(base: Option<&str>, rel: &str) -> String {
    if rel.starts_with('@') {
        return rel.to_string();
    }
    let mut parts: Vec<&str> = Vec::new();
    if !rel.starts_with('/') {
        if let Some(b) = base {
            if let Some(i) = b.rfind('/') {
                parts.extend(b[..i].split('/'));
            }
        }
    }
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." if parts.last().is_some_and(|p| !p.is_empty() && *p != "..") => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    let joined = parts.join("/");
    if rel.starts_with('/') || base.is_some_and(|b| b.starts_with('/')) {
        format!("/{}", joined.trim_start_matches('/'))
    } else {
        joined
    }
}

/// 문서들 안의 `(import "경로" …)` 를 (쓴 파일 번호, 경로, 위치) 로 모은다.
fn imports_in(
    docs: &[Document],
    out: &mut Vec<(usize, String, Span)>,
    err: &dyn Fn(Span, &str) -> Error,
) -> R<()> {
    fn walk(
        n: &Node,
        out: &mut Vec<(usize, String, Span)>,
        err: &dyn Fn(Span, &str) -> Error,
    ) -> R<()> {
        match &n.kind {
            NodeKind::Call { head, args } => {
                if head == "import" {
                    match args.first().map(|a| &a.kind) {
                        Some(NodeKind::Str(p)) => out.push((n.span.file, p.clone(), n.span)),
                        _ => {
                            return Err(err(
                                n.span,
                                "import 의 경로는 문자열 리터럴이어야 합니다: (import \"경로\")",
                            ))
                        }
                    }
                }
                for a in args {
                    walk(a, out, err)?;
                }
            }
            NodeKind::Match { value, arms } => {
                walk(value, out, err)?;
                for b in arms.iter().flat_map(|a| &a.body) {
                    walk(b, out, err)?;
                }
            }
            NodeKind::Apply { func, args } => {
                walk(func, out, err)?;
                for a in args {
                    walk(a, out, err)?;
                }
            }
            NodeKind::List(items) => {
                for it in items {
                    let (Item::Value(v) | Item::Spread(v)) = it;
                    walk(v, out, err)?;
                }
            }
            NodeKind::Map(entries) => {
                for e in entries {
                    match e {
                        Entry::Pair { key, value } => {
                            if let Key::Computed(k) = key {
                                walk(k, out, err)?;
                            }
                            walk(value, out, err)?;
                        }
                        Entry::Spread(v) => walk(v, out, err)?,
                        Entry::Mark { value, .. } => {
                            if let Some(v) = value {
                                walk(v, out, err)?;
                            }
                        }
                        Entry::Let { value, .. } => walk(value, out, err)?,
                        Entry::Hidden { .. } => {}
                    }
                }
            }
            NodeKind::Patched(p) => {
                if let Prev::Node(n) = &p.prev {
                    walk(n, out, err)?;
                }
                let (PatchOp::Set(n) | PatchOp::Value(n) | PatchOp::Merge(n) | PatchOp::Add(n)) =
                    &p.op;
                walk(n, out, err)?;
            }
            _ => {}
        }
        Ok(())
    }
    for d in docs {
        walk(&d.body, out, err)?;
        for n in d.schemas.iter().flat_map(SchemaBlock::exprs) {
            walk(n, out, err)?;
        }
    }
    Ok(())
}

/// 처음 파일들의 임포트: (쓴 파일 번호, 경로, 위치)
pub(crate) type FirstImports = Vec<(usize, String, Span)>;

/// 처음 파일들(`names`, `srcs`, 그 구문 트리 `docs`)에 쓴 임포트를 찾는다.
pub(crate) fn scan(names: &[Option<String>], srcs: &[&str], docs: &[Document]) -> R<FirstImports> {
    let mut first = Vec::new();
    let err = |span: Span, m: &str| at(names, srcs, &[], span, m);
    imports_in(docs, &mut first, &err)?;
    Ok(first)
}

/// 처음 파일들(`names`, `srcs`, 그 구문 트리 `docs`)에서 시작해 임포트한 파일을 모두 불러온다.
pub(crate) fn load_all(
    ctx: &Context,
    names: &[Option<String>],
    srcs: &[&str],
    docs: &[Document],
) -> R<ImportSet> {
    load_from(ctx, names, srcs, scan(names, srcs, docs)?)
}

/// `scan` 으로 찾아 둔 임포트에서 시작해 임포트한 파일을 모두 불러온다.
pub(crate) fn load_from(
    ctx: &Context,
    names: &[Option<String>],
    srcs: &[&str],
    first: FirstImports,
) -> R<ImportSet> {
    let roots = names.len();
    let mut set = ImportSet {
        loaded: Vec::new(),
        edges: HashMap::new(),
    };
    // 파일 번호 → 이름 (처음 파일 + 불러온 파일)
    let mut all_names: Vec<Option<String>> = names.to_vec();
    let mut by_name: HashMap<String, usize> = names
        .iter()
        .enumerate()
        .filter_map(|(i, n)| n.clone().map(|n| (n, i)))
        .collect();

    for f in 0..roots {
        let mine: Vec<(usize, String, Span)> = first
            .iter()
            .filter(|(file, ..)| *file == f)
            .cloned()
            .collect();
        let mut stack = vec![f];
        visit(
            ctx,
            f,
            mine,
            &mut stack,
            &mut set,
            &mut all_names,
            &mut by_name,
            names,
            srcs,
        )?;
    }
    Ok(set)
}

fn at(names: &[Option<String>], srcs: &[&str], loaded: &[Loaded], span: Span, msg: &str) -> Error {
    let (name, src) = if span.file < names.len() {
        (names[span.file].clone(), srcs[span.file])
    } else {
        let l = &loaded[span.file - names.len()];
        (Some(l.name.clone()), &*l.src)
    };
    let e = Error::at(src, span.start, msg);
    match name {
        Some(n) => e.with_file(n),
        None => e,
    }
}

#[allow(clippy::too_many_arguments)]
fn visit(
    ctx: &Context,
    file: usize,
    imports: Vec<(usize, String, Span)>,
    stack: &mut Vec<usize>,
    set: &mut ImportSet,
    all_names: &mut Vec<Option<String>>,
    by_name: &mut HashMap<String, usize>,
    names: &[Option<String>],
    srcs: &[&str],
) -> R<()> {
    let roots = names.len();
    for (_, rel, span) in imports {
        if set.edges.contains_key(&(file, rel.clone())) {
            continue;
        }
        let target = resolve(all_names[file].as_deref(), &rel);
        let id = match by_name.get(&target) {
            Some(&id) => {
                if let Some(pos) = stack.iter().position(|&s| s == id) {
                    let mut chain: Vec<String> = stack[pos..]
                        .iter()
                        .map(|&s| all_names[s].clone().unwrap_or_else(|| "(원본)".into()))
                        .collect();
                    chain.push(target.clone());
                    return Err(
                        at(names, srcs, &set.loaded, span, "순환 임포트입니다").with_chain(chain)
                    );
                }
                id
            }
            None => {
                let src = ctx.load(&target).map_err(|m| {
                    at(
                        names,
                        srcs,
                        &set.loaded,
                        span,
                        &format!("파일을 불러올 수 없습니다: {target}: {m}"),
                    )
                })?;
                let id = roots + set.loaded.len();
                let docs = ctx
                    .parsed(&target, id, |src| {
                        crate::parser::Parser::with_file(src, id).parse_file()
                    })
                    .map_err(|e| e.with_file(target.clone()))?;
                set.loaded.push(Loaded {
                    name: target.clone(),
                    src,
                    docs,
                });
                all_names.push(Some(target.clone()));
                by_name.insert(target.clone(), id);
                // 새 파일의 임포트를 따라간다
                let mut inner = Vec::new();
                {
                    let loaded = &set.loaded;
                    let err = |span: Span, m: &str| at(names, srcs, loaded, span, m);
                    imports_in(&loaded[id - roots].docs, &mut inner, &err)?;
                }
                stack.push(id);
                visit(ctx, id, inner, stack, set, all_names, by_name, names, srcs)?;
                stack.pop();
                id
            }
        };
        set.edges.insert((file, rel), id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::resolve;

    #[test]
    fn resolves_relative_paths() {
        assert_eq!(resolve(Some("a/b/c.daun"), "d.daun"), "a/b/d.daun");
        assert_eq!(resolve(Some("a/b/c.daun"), "../d.daun"), "a/d.daun");
        assert_eq!(resolve(Some("a/b/c.daun"), "./x/../d.daun"), "a/b/d.daun");
        assert_eq!(resolve(Some("/root/c.daun"), "d.daun"), "/root/d.daun");
        assert_eq!(resolve(None, "d.daun"), "d.daun");
        assert_eq!(resolve(Some("c.daun"), "../d.daun"), "../d.daun");
        assert_eq!(resolve(Some("x"), "/abs/d.daun"), "/abs/d.daun");
        assert_eq!(resolve(Some("/root/c.daun"), "@app"), "@app");
        assert_eq!(resolve(Some("@lib/ui/c.daun"), "../d.daun"), "@lib/d.daun");
    }
}
