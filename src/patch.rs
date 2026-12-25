//! 패치: 원본 구문 트리 위에 패치 파일의 구문 트리를 겹친다 (평가 전).
//!
//! - 문서는 레이블로 짝을 짓는다. 레이블 없는 패치 문서는 원본 문서가 하나일 때 그 문서에 겹친다.
//! - 맵은 깊게 합치고, 맵이 아닌 값은 바꾼다. 원본과 모양(맵·리스트·값)이 같아야 한다.
//! - 키 앞 표시: `+키: 값` 새 키, `=키: 값` 통째로 교체, `!키` 지우기.
//! - 패치 값 안의 `self` 는 덮기 전 값이다.
//! - 문서 맨 처음의 `let:` 블록은 패치에서만 쓰는 지역 변수다. 쓰는 패치 값마다 `(let [...] 값)` 으로 감싼다.

use crate::ast::*;
use crate::error::Error;

type R<T> = Result<T, Error>;

/// 오류 위치를 계산할 파일들 (Span::file 번호 순서)
pub(crate) struct Files<'a> {
    pub names: &'a [Option<String>],
    pub srcs: &'a [&'a str],
}

impl Files<'_> {
    fn err(&self, span: Span, msg: impl Into<String>) -> Error {
        let mut e = Error::at(self.srcs[span.file], span.start, msg);
        if let Some(n) = &self.names[span.file] {
            e = e.with_file(n.clone());
        }
        e
    }

    fn name(&self, file: usize) -> String {
        self.names[file]
            .clone()
            .unwrap_or_else(|| "(원본)".to_string())
    }
}

/// 패치 문서 하나를 겹칠 때의 문맥: 파일들과 `let:` 블록의 지역 변수
struct Cx<'a> {
    files: &'a Files<'a>,
    /// (이름 노드, 값) 선언 순서대로
    locals: Vec<(Node, Node)>,
}

impl Cx<'_> {
    fn err(&self, span: Span, msg: impl Into<String>) -> Error {
        self.files.err(span, msg)
    }

    fn name(&self, file: usize) -> String {
        self.files.name(file)
    }

    /// 지역 변수를 쓰는 패치 값이면 `(let [이름 값 …] 패치 값)` 으로 감싼다
    fn wrap(&self, node: Node) -> Node {
        let names: Vec<&str> = self
            .locals
            .iter()
            .filter_map(|(n, _)| match &n.kind {
                NodeKind::Var { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        if !uses_any(&node, &names) {
            return node;
        }
        let span = node.span;
        let mut binds = Vec::new();
        for (n, v) in &self.locals {
            binds.push(Item::Value(n.clone()));
            binds.push(Item::Value(v.clone()));
        }
        Node {
            kind: NodeKind::Call {
                head: "let".into(),
                args: vec![
                    Node {
                        kind: NodeKind::List(binds),
                        span,
                    },
                    node,
                ],
            },
            span,
        }
    }
}

/// `patch` 의 문서들을 `base` 에 겹친다.
pub(crate) fn apply(base: &mut [Document], patch: Vec<Document>, files: &Files) -> R<()> {
    for mut pd in patch {
        let at = pd.body.span;
        let idx = match &pd.label {
            Some(l) => base.iter().position(|d| d.label.as_deref() == Some(l)),
            None if base.len() == 1 => Some(0),
            None => None,
        };
        let Some(i) = idx else {
            let labels: Vec<String> = base
                .iter()
                .map(|d| d.label.clone().unwrap_or_else(|| "(레이블 없음)".into()))
                .collect();
            let what = match &pd.label {
                Some(l) => format!("레이블이 '{l}' 인 문서가 원본에 없습니다"),
                None => "레이블 없는 패치 문서는 원본 문서가 하나일 때만 쓸 수 있습니다".into(),
            };
            return Err(files.err(at, format!("{what} (원본 문서: {})", labels.join(", "))));
        };
        let locals = take_let(&mut pd.body, files)?;
        let cx = Cx { files, locals };
        let path = base[i].label.clone().unwrap_or_default();
        merge_value(&mut base[i].body, pd.body, &path, &cx)?;
    }
    Ok(())
}

/// 문서 맨 처음의 `let:` 블록을 꺼내 (이름, 값) 목록으로 만든다
fn take_let(body: &mut Node, files: &Files) -> R<Vec<(Node, Node)>> {
    let NodeKind::Map(entries) = &mut body.kind else {
        return Ok(Vec::new());
    };
    if !matches!(entries.first(), Some(Entry::Let { .. })) {
        return Ok(Vec::new());
    }
    let Entry::Let { value, .. } = entries.remove(0) else {
        unreachable!()
    };
    let NodeKind::Map(binds) = value.kind else {
        return Err(files.err(value.span, "let 블록에는 이름: 값 을 씁니다"));
    };
    let mut out = Vec::new();
    for e in binds {
        let (name, kspan, v) = match e {
            Entry::Pair {
                key: Key::Name(k, ks),
                value,
            } => (k, ks, value),
            Entry::Pair {
                key: Key::Computed(n),
                ..
            }
            | Entry::Spread(n) => {
                return Err(files.err(n.span, "let 블록에는 이름: 값 만 쓸 수 있습니다"))
            }
            Entry::Mark { span, .. } | Entry::Let { span, .. } | Entry::Hidden { span, .. } => {
                return Err(files.err(span, "let 블록에는 이름: 값 만 쓸 수 있습니다"))
            }
        };
        let ident = name
            .bytes()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
        if !ident {
            return Err(files.err(
                kspan,
                format!("let 의 이름은 식별자여야 합니다 (맨 이름으로 참조하므로): {name}"),
            ));
        }
        if name == "self" {
            return Err(files.err(kspan, "self 는 예약어라 이름으로 쓸 수 없습니다"));
        }
        if uses_self(&v) {
            return Err(files.err(v.span, format!("let {name}: 덮기 전 값(self)이 없습니다")));
        }
        if uses_relative(&v) {
            return Err(files.err(
                v.span,
                format!(
                    "let {name}: 상대 참조(@.)는 쓸 수 없습니다 (@이름 이나 @@레이블 로 씁니다)"
                ),
            ));
        }
        reject_marks(&v, files)?;
        let n = Node {
            kind: NodeKind::Var {
                name,
                path: Vec::new(),
            },
            span: kspan,
        };
        out.push((n, v));
    }
    Ok(out)
}

/// 노드 안에 주어진 이름의 지역 변수가 있는지
fn uses_any(n: &Node, names: &[&str]) -> bool {
    any_node(
        n,
        &|n| matches!(&n.kind, NodeKind::Var { name, .. } if names.contains(&name.as_str())),
    )
}

fn uses_self(n: &Node) -> bool {
    uses_any(n, &["self"])
}

/// 노드 안에 상대 참조(`@.x`)가 있는지
fn uses_relative(n: &Node) -> bool {
    any_node(
        n,
        &|n| matches!(&n.kind, NodeKind::Ref(r) if r.up.is_some()),
    )
}

/// 노드나 그 안의 노드 중 `f` 를 만족하는 것이 있는지
fn any_node(n: &Node, f: &dyn Fn(&Node) -> bool) -> bool {
    if f(n) {
        return true;
    }
    match &n.kind {
        NodeKind::List(items) => items.iter().any(|it| match it {
            Item::Value(v) | Item::Spread(v) => any_node(v, f),
        }),
        NodeKind::Map(entries) => entries.iter().any(|e| match e {
            Entry::Pair { key, value } => {
                matches!(key, Key::Computed(k) if any_node(k, f)) || any_node(value, f)
            }
            Entry::Spread(v) | Entry::Let { value: v, .. } => any_node(v, f),
            Entry::Mark { value, .. } => value.as_ref().is_some_and(|v| any_node(v, f)),
            Entry::Hidden { .. } => false,
        }),
        NodeKind::Call { args, .. } => args.iter().any(|a| any_node(a, f)),
        NodeKind::Apply { func, args } => any_node(func, f) || args.iter().any(|a| any_node(a, f)),
        NodeKind::Match { value, arms } => {
            any_node(value, f) || arms.iter().flat_map(|a| &a.body).any(|a| any_node(a, f))
        }
        _ => false,
    }
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn shown(path: &str) -> String {
    if path.is_empty() {
        "(문서)".into()
    } else {
        path.to_string()
    }
}

/// 통째로 쓰는 값 안에 키 앞 표시가 있으면 오류 (표시는 원본에 겹치는 맵에서만 뜻이 있다)
fn reject_marks(n: &Node, files: &Files) -> R<()> {
    match &n.kind {
        NodeKind::List(items) => {
            for it in items {
                let (Item::Value(v) | Item::Spread(v)) = it;
                reject_marks(v, files)?;
            }
        }
        NodeKind::Map(entries) => {
            for e in entries {
                match e {
                    Entry::Pair { key, value } => {
                        if let Key::Computed(k) = key {
                            reject_marks(k, files)?;
                        }
                        reject_marks(value, files)?;
                    }
                    Entry::Spread(v) => reject_marks(v, files)?,
                    Entry::Mark { span, .. } => {
                        return Err(files.err(
                            *span,
                            "키 앞 표시(+ = !)는 원본에 겹치는 맵에서만 쓸 수 있습니다 (새로 쓰는 값 안에서는 쓸 수 없습니다)",
                        ))
                    }
                    Entry::Let { span, .. } => {
                        return Err(files.err(*span, "let 블록은 패치 문서 맨 처음에만 둘 수 있습니다"))
                    }
                    Entry::Hidden { .. } => {}
                }
            }
        }
        NodeKind::Call { args, .. } => {
            for a in args {
                reject_marks(a, files)?;
            }
        }
        NodeKind::Match { value, arms } => {
            reject_marks(value, files)?;
            for b in arms.iter().flat_map(|a| &a.body) {
                reject_marks(b, files)?;
            }
        }
        NodeKind::Apply { func, args } => {
            reject_marks(func, files)?;
            for a in args {
                reject_marks(a, files)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// 맵·리스트·그 밖의 값(스칼라) 중 무엇인지. 식은 평가해야 모양을 안다.
#[derive(PartialEq)]
enum Shape {
    Map,
    List,
    Scalar,
    Unknown,
}

fn shape(n: &Node) -> Shape {
    match &n.kind {
        NodeKind::Map(_) => Shape::Map,
        NodeKind::List(_) => Shape::List,
        NodeKind::Null
        | NodeKind::Bool(_)
        | NodeKind::Int(_)
        | NodeKind::Float(_)
        | NodeKind::Str(_) => Shape::Scalar,
        _ => Shape::Unknown,
    }
}

fn shape_name(s: &Shape) -> &'static str {
    match s {
        Shape::Map => "맵",
        Shape::List => "리스트",
        Shape::Scalar => "값",
        Shape::Unknown => "식",
    }
}

fn patched(prev: Prev, op: PatchOp, uses_prev: bool, span: Span) -> Node {
    Node {
        kind: NodeKind::Patched(Box::new(Patch {
            prev,
            op,
            uses_prev,
            span,
        })),
        span,
    }
}

fn self_node(span: Span) -> Node {
    Node {
        kind: NodeKind::Var {
            name: "self".to_string(),
            path: Vec::new(),
        },
        span,
    }
}

/// 원본 값 위에 (표시 없는) 패치 값을 겹친다.
fn merge_value(base: &mut Node, patch: Node, path: &str, files: &Cx) -> R<()> {
    let span = patch.span;
    match (shape(base), shape(&patch)) {
        (Shape::Map, Shape::Map) => {
            let NodeKind::Map(pentries) = patch.kind else {
                unreachable!()
            };
            let NodeKind::Map(bentries) = &mut base.kind else {
                unreachable!()
            };
            merge_entries(bentries, pentries, base.span, path, files)
        }
        // 원본이 식이면 구문 트리로 합칠 수 없으므로 평가할 때 깊게 합친다
        (Shape::Unknown, Shape::Map) => {
            let prev = Prev::Node(Box::new(base.clone()));
            let node = merge_node(patch, path, files)?;
            *base = patched(prev, PatchOp::Merge(node), true, span);
            Ok(())
        }
        (b, p) if b != Shape::Unknown && p != Shape::Unknown && b != p => Err(files.err(
            span,
            format!(
                "{}: 원본은 {}인데 패치는 {}입니다 (통째로 바꾸려면 키 앞에 = 를 붙입니다)",
                shown(path),
                shape_name(&b),
                shape_name(&p)
            ),
        )),
        (b, p) => {
            reject_marks(&patch, files.files)?;
            let patch = files.wrap(patch);
            let up = uses_self(&patch);
            *base = if b == p && b != Shape::Unknown && !up {
                // 모양이 같으면 바로 바꾼다
                patch
            } else {
                // 한쪽이라도 식이면 평가할 때 모양을 확인한다
                patched(
                    Prev::Node(Box::new(base.clone())),
                    PatchOp::Value(patch),
                    up,
                    span,
                )
            };
            Ok(())
        }
    }
}

/// 평가해야 모양을 아는 값 위에 겹칠 패치 맵을 `{ ...self, 패치 키… }` 노드로 만든다.
/// 패치 키는 모두 펼친 `self` 에서 찾는 키가 되므로, 없는 키는 평가할 때 오류가 난다.
fn merge_node(patch: Node, path: &str, files: &Cx) -> R<Node> {
    let span = patch.span;
    let NodeKind::Map(pentries) = patch.kind else {
        unreachable!("맵 패치만 넘어온다")
    };
    let mut entries = vec![Entry::Spread(self_node(span))];
    merge_entries(&mut entries, pentries, span, path, files)?;
    Ok(Node {
        kind: NodeKind::Map(entries),
        span,
    })
}

/// 원본 맵에서 직접 쓴 키의 자리
fn find(base: &[Entry], key: &str) -> Option<usize> {
    base.iter()
        .position(|e| matches!(e, Entry::Pair { key: Key::Name(k, _), .. } if k == key))
}

fn pair(key: String, span: Span, value: Node) -> Entry {
    Entry::Pair {
        key: Key::Name(key, span),
        value,
    }
}

fn pair_value(e: &mut Entry) -> &mut Node {
    match e {
        Entry::Pair { value, .. } => value,
        _ => unreachable!("find 는 키-값 항목만 찾는다"),
    }
}

fn merge_entries(
    base: &mut Vec<Entry>,
    patch: Vec<Entry>,
    base_span: Span,
    path: &str,
    files: &Cx,
) -> R<()> {
    // 펼치기나 계산된 키가 있으면 직접 쓰지 않은 키도 있을 수 있다 (평가할 때 확인)
    let dynamic = base.iter().any(|e| {
        matches!(
            e,
            Entry::Spread(_)
                | Entry::Pair {
                    key: Key::Computed(_),
                    ..
                }
        )
    });
    let unknown = |base: &[Entry], key: &str, span: Span| {
        let mut known: Vec<&str> = base
            .iter()
            .filter_map(|e| match e {
                Entry::Pair {
                    key: Key::Name(k, _),
                    ..
                } => Some(k.as_str()),
                _ => None,
            })
            .collect();
        known.sort_unstable();
        let known = if known.is_empty() {
            "없음".to_string()
        } else {
            known.join(", ")
        };
        files.err(
            span,
            format!(
                "{}: 원본에 없는 키입니다 (새로 만들려면 키 앞에 + 를 붙입니다)\n  원본: {} ({} 에 있는 키: {known})",
                join(path, key),
                files.name(base_span.file),
                shown(path)
            ),
        )
    };
    for pe in patch {
        match pe {
            Entry::Let { span, .. } => {
                return Err(files.err(span, "let 블록은 패치 문서 맨 처음에만 둘 수 있습니다"))
            }
            Entry::Pair {
                key: Key::Name(key, kspan),
                value,
            } => {
                let here = join(path, &key);
                match find(base, &key) {
                    Some(i) => merge_value(pair_value(&mut base[i]), value, &here, files)?,
                    None if dynamic => {
                        // 펼친 맵에서 온 키일 수 있다: 평가할 때 같은 맵에서 찾고, 없으면 오류
                        let span = value.span;
                        let (op, up) = if matches!(value.kind, NodeKind::Map(_)) {
                            (PatchOp::Merge(merge_node(value, &here, files)?), true)
                        } else {
                            reject_marks(&value, files.files)?;
                            let value = files.wrap(value);
                            let up = uses_self(&value);
                            (PatchOp::Value(value), up)
                        };
                        let value = patched(Prev::Spread(key.clone()), op, up, span);
                        base.push(pair(key, kspan, value));
                    }
                    None => return Err(unknown(base, &key, kspan)),
                }
            }
            Entry::Pair {
                key: Key::Computed(n),
                ..
            } => return Err(files.err(n.span, "패치에는 계산된 키를 쓸 수 없습니다")),
            Entry::Spread(n) => {
                return Err(files.err(n.span, "패치에는 펼치기(...)를 쓸 수 없습니다"))
            }
            Entry::Mark {
                mark,
                key,
                span,
                value,
            } => match (mark, value) {
                (Mark::Add, Some(v)) => {
                    let here = join(path, &key);
                    if find(base, &key).is_some() {
                        return Err(files.err(
                            span,
                            format!("{here}: 원본에 이미 있는 키입니다 (+ 는 새 키에만 씁니다)"),
                        ));
                    }
                    if uses_self(&v) {
                        return Err(files.err(
                            v.span,
                            format!("{here}: 새로 만드는 키에는 덮기 전 값(self)이 없습니다"),
                        ));
                    }
                    reject_marks(&v, files.files)?;
                    let v = files.wrap(v);
                    let value = if dynamic {
                        // 펼친 맵에 같은 키가 있으면 평가할 때 오류
                        let s = v.span;
                        patched(Prev::Spread(key.clone()), PatchOp::Add(v), false, s)
                    } else {
                        v
                    };
                    base.push(pair(key, span, value));
                }
                (Mark::Replace, Some(v)) => {
                    reject_marks(&v, files.files)?;
                    let v = files.wrap(v);
                    let up = uses_self(&v);
                    let s = v.span;
                    match find(base, &key) {
                        Some(i) => {
                            let bv = pair_value(&mut base[i]);
                            *bv = if up {
                                let prev = Prev::Node(Box::new(bv.clone()));
                                patched(prev, PatchOp::Set(v), true, s)
                            } else {
                                v
                            };
                        }
                        None if dynamic => {
                            let value = patched(Prev::Spread(key.clone()), PatchOp::Set(v), up, s);
                            base.push(pair(key, span, value));
                        }
                        None => return Err(unknown(base, &key, span)),
                    }
                }
                (Mark::Delete, None) => match find(base, &key) {
                    Some(i) => {
                        base.remove(i);
                    }
                    None if dynamic => base.push(Entry::Hidden { key, span }),
                    None => return Err(unknown(base, &key, span)),
                },
                _ => unreachable!("파서가 표시에 맞게 값을 만든다"),
            },
            Entry::Hidden { .. } => unreachable!("패치 파일 파서는 만들지 않는다"),
        }
    }
    Ok(())
}
