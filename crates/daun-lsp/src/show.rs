//! 사람에게 보여 줄 글: 타입, 값, 설명 주석.

use daun::ast::*;
use daun::Value;

use crate::store::File;
use crate::text::is_ident;
use crate::world::{Analysis, Place, Val};

/// 스키마를 쓴 그대로. 이어지는 줄은 첫 줄의 들여쓰기만큼 당긴다.
/// 블록 맵이면 줄을 바꾸고 두 칸 들여 첫 키 위의 주석부터 보인다.
pub fn schema(file: &File, s: &SchemaNode) -> String {
    let src = &file.src;
    let start = src[..s.span.start].rfind('\n').map_or(0, |i| i + 1);
    if matches!(s.kind, SchemaKind::Map(_)) && !src[s.span.start..].starts_with('{') {
        let mut from = start;
        for l in src[..start].split_inclusive('\n').rev() {
            if !l.trim_start().starts_with('#') {
                break;
            }
            from -= l.len();
        }
        let indent = s.span.start - start;
        let mut out = String::new();
        for l in src[from..s.span.end].trim_end().lines() {
            let lead = l.bytes().take_while(|c| *c == b' ').count();
            out.push_str("\n  ");
            out.push_str(&l[lead.min(indent)..]);
        }
        return out;
    }
    let indent = src[start..].bytes().take_while(|c| *c == b' ').count();
    let mut out = String::new();
    for (i, l) in src[s.span.start..s.span.end].trim_end().lines().enumerate() {
        if i > 0 {
            out.push('\n');
            let lead = l.bytes().take_while(|c| *c == b' ').count();
            out.push_str(&l[lead.min(indent)..]);
        } else {
            out.push_str(l);
        }
    }
    out
}

/// `이름: 타입`
pub fn typed(name: &str, ty: &str) -> String {
    let gap = if ty.starts_with('\n') { "" } else { " " };
    format!("{name}:{gap}{ty}")
}

/// 값의 타입. 단언이 있으면 단언을, 없으면 값에서 아는 만큼 보인다.
pub fn type_of<'a>(a: &Analysis<'a>, vals: &[Val<'a>]) -> Option<String> {
    let mut names: Vec<String> = Vec::new();
    let mut add = |s: String| {
        if !names.contains(&s) {
            names.push(s);
        }
    };
    let mut typed = a.schemas(vals);
    if typed.is_empty() {
        typed = a.schemas(&a.reduce(vals));
    }
    for (f, s) in &typed {
        add(schema(a.file(*f), s));
    }
    if typed.is_empty() {
        for v in a.reduce(vals) {
            match v {
                Val::Node(_, n) => add(match &n.kind {
                    NodeKind::Null => "null".into(),
                    NodeKind::Bool(_) => "bool".into(),
                    NodeKind::Int(_) => "int".into(),
                    NodeKind::Float(_) => "float".into(),
                    NodeKind::Str(_) => "str".into(),
                    NodeKind::List(_) => "list".into(),
                    NodeKind::Map(_) => "map".into(),
                    NodeKind::Call { args, .. } => format!("fn({})", params(args).join(", ")),
                    _ => continue,
                }),
                Val::Each(..) => add("list".into()),
                Val::Basic(b) => add(b.name().into()),
                Val::Assert(..) | Val::Type(..) => {}
            }
        }
        if names.is_empty() && !a.members(vals).is_empty() {
            names.push("map".into());
        }
    }
    (!names.is_empty()).then(|| names.join(" | "))
}

fn params(args: &[Node]) -> Vec<&str> {
    let Some(NodeKind::List(items)) = args.first().map(|a| &a.kind) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|i| match i {
            Item::Value(Node {
                kind: NodeKind::Var { name, .. },
                ..
            }) => Some(name.as_str()),
            _ => None,
        })
        .collect()
}

/// 정의 바로 위에 붙여 쓴 주석과 같은 줄 끝의 주석
pub fn comment(file: &File, at: Place) -> Option<String> {
    let src = &file.src;
    if at.end == 0 {
        return None;
    }
    let line = src[..at.start].rfind('\n').map_or(0, |i| i + 1);
    let mut out: Vec<&str> = Vec::new();
    // 줄 처음에 있는 이름에만 위 주석이 붙는다
    let first = src[line..at.start]
        .chars()
        .all(|c| matches!(c, ' ' | '-' | '+' | '=' | '!' | '$'));
    if first {
        for l in src[..line].lines().rev() {
            match l.trim_start().strip_prefix('#') {
                Some(c) => out.push(c.trim()),
                None => break,
            }
        }
        out.reverse();
        let rest = src[at.end..].lines().next().unwrap_or("");
        // 문자열 안의 `#` 은 주석이 아니다
        let mut quoted = false;
        for (i, c) in rest.char_indices() {
            match c {
                '"' => quoted = !quoted,
                '#' if !quoted => {
                    out.push(rest[i + 1..].trim());
                    break;
                }
                _ => {}
            }
        }
    }
    let text = out.join("  \n");
    (!text.trim().is_empty()).then_some(text)
}

pub fn value(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::Float(x) => format!("{x:?}"),
        Value::Str(s) => format!("{s:?}"),
        Value::List(l) => format!("[{}]", l.iter().map(value).collect::<Vec<_>>().join(", ")),
        Value::Map(_) => "{ … }".into(),
    }
}

/// 키나 경로 칸으로 쓸 모양
pub fn key(name: &str) -> String {
    if is_ident(name) {
        name.into()
    } else {
        format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
    }
}
