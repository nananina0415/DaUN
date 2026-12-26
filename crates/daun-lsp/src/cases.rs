//! `match` 가 받을 수 있는 값의 갈래: 빠진 갈래 찾기와 자동완성에 쓴다.

use std::fmt;

use daun::ast::*;

use crate::world::{Analysis, Val};

#[derive(Clone, PartialEq)]
pub enum Case {
    Literal(Literal),
    Type(BasicType),
}

impl fmt::Display for Case {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Case::Literal(l) => write!(f, "{l}"),
            Case::Type(t) => f.write_str(t.name()),
        }
    }
}

/// `A | B` 의 갈래들
pub fn alternatives(s: &SchemaNode) -> &[SchemaNode] {
    match &s.kind {
        SchemaKind::Union(all) => all,
        _ => std::slice::from_ref(s),
    }
}

/// 갈래를 모은다. 모르는 타입이 섞여 있으면 거짓.
fn split(s: &SchemaNode, out: &mut Vec<Case>) -> bool {
    let mut add = |c: Case| {
        if !out.contains(&c) {
            out.push(c);
        }
        true
    };
    match &s.kind {
        SchemaKind::Type(BasicType::Bool) => {
            add(Case::Literal(Literal::Bool(true))) && add(Case::Literal(Literal::Bool(false)))
        }
        SchemaKind::Type(t) => add(Case::Type(*t)),
        SchemaKind::Literal(l) => add(Case::Literal(l.clone())),
        SchemaKind::Map(_) => add(Case::Type(BasicType::Map)),
        SchemaKind::List(_) => add(Case::Type(BasicType::List)),
        SchemaKind::Nullable(a) => {
            let known = split(a, out);
            let null = Case::Type(BasicType::Null);
            if !out.contains(&null) {
                out.push(null);
            }
            known
        }
        SchemaKind::Union(all) => all.iter().fold(true, |ok, a| split(a, out) && ok),
        SchemaKind::When(_, a) => split(a, out),
        SchemaKind::If(_, a, b) => {
            let known = split(a, out);
            split(b, out) && known
        }
        SchemaKind::Named(_) | SchemaKind::Fn(_) | SchemaKind::Nothing | SchemaKind::Invalid => {
            false
        }
    }
}

/// 값의 타입이 단언되어 있으면 그 갈래들
pub fn cases<'a>(a: &Analysis<'a>, value: &'a Node) -> Option<Vec<Case>> {
    let vals = a.with_types(&[Val::Node(0, value)]);
    let mut out = Vec::new();
    for (_, s) in a.schemas(&vals) {
        if !split(s, &mut out) {
            return None;
        }
    }
    (!out.is_empty()).then_some(out)
}

/// 패턴이 갈래를 받을 수 있는지. 맵과 리스트는 안의 모양까지 보지 않는다.
fn covers(p: &SchemaNode, c: &Case) -> bool {
    match (&p.kind, c) {
        (SchemaKind::Nullable(a), _) => *c == Case::Type(BasicType::Null) || covers(a, c),
        (SchemaKind::Union(all), _) => all.iter().any(|p| covers(p, c)),
        (SchemaKind::Type(t), Case::Type(x)) => t == x,
        (SchemaKind::Map(_), Case::Type(x)) => *x == BasicType::Map,
        (SchemaKind::List(_), Case::Type(x)) => *x == BasicType::List,
        (SchemaKind::Literal(l), Case::Literal(x)) => l == x,
        (SchemaKind::Type(t), Case::Literal(l)) => {
            *t == match l {
                Literal::Bool(_) => BasicType::Bool,
                Literal::Int(_) => BasicType::Int,
                Literal::Float(_) => BasicType::Float,
                Literal::Str(_) => BasicType::Str,
            }
        }
        _ => false,
    }
}

/// `else` 가 없는 `match` 에서 빠진 갈래들
pub fn missing<'a>(a: &Analysis<'a>, m: &'a Node) -> Vec<Case> {
    let NodeKind::Match { value, arms } = &m.kind else {
        return Vec::new();
    };
    if arms.iter().any(|a| a.pattern.is_none()) {
        return Vec::new();
    }
    let mut all = cases(a, value).unwrap_or_default();
    all.retain(|c| {
        let mut patterns = arms.iter().flat_map(|a| &a.pattern);
        !patterns.any(|p| covers(p, c))
    });
    all
}
