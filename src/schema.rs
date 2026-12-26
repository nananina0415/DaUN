//! Rust 타입의 모양을 스키마 단언(`$$`)의 표기로 옮긴다.
//!
//! `derive(Schema)` 로 만든 타입은 이름을 지닌다. 모듈을 쓸 때 두 번 이상 쓰이거나 자기 안에 다시 나오는 타입은
//! `$$let` 에 한 번 적고 이름으로 부르며, 한 번만 쓰이는 타입은 그 자리에 펼친다.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;
use std::rc::Rc;

use crate::Value;

/// DaUN 값으로 읽을 수 있는 타입의 모양. `#[derive(daun::Schema)]` 로 만든다 (기능 `derive`).
pub trait Schema {
    fn shape() -> Shape;

    /// 에디터에 보일 설명
    fn docs() -> String {
        String::new()
    }

    /// 맵의 필드일 때 키가 없어도 되는지 (`Option`)
    fn optional() -> bool {
        false
    }
}

/// 스키마 하나
#[derive(Debug, Clone, PartialEq)]
pub struct Shape(Kind);

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Any,
    /// `$$` 표기 그대로
    Text(String),
    List(Box<Shape>),
    OneOf(Vec<Shape>),
    Map {
        fields: Vec<Field>,
        /// 적지 않은 키도 받는지
        open: bool,
    },
    /// 이름이 있는 타입 (`derive` 한 Rust 타입)
    Named(Rc<Named>),
    /// 자기 안에 다시 나온 타입
    Ref(&'static str),
}

#[derive(Debug, PartialEq)]
struct Named {
    /// 타입을 가리는 열쇠 (`std::any::type_name`)
    id: &'static str,
    /// `$$let` 에 쓸 이름의 바탕 (Rust 타입 이름)
    name: &'static str,
    docs: String,
    shape: Shape,
}

/// 맵 스키마의 키 하나
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    name: String,
    docs: String,
    optional: bool,
    shape: Shape,
}

impl Field {
    pub fn new(
        name: impl Into<String>,
        docs: impl Into<String>,
        optional: bool,
        shape: Shape,
    ) -> Field {
        Field {
            name: name.into(),
            docs: docs.into(),
            optional,
            shape,
        }
    }

    pub(crate) fn shape(&self) -> &Shape {
        &self.shape
    }
}

const ANY: &str = "null | bool | int | float | str | list | map";

impl Shape {
    /// 아무 값
    pub fn any() -> Shape {
        Shape(Kind::Any)
    }

    /// `$$` 표기로 쓴 스키마: `int | "fill"`
    pub fn text(s: impl Into<String>) -> Shape {
        Shape(Kind::Text(s.into()))
    }

    /// 바로 그 글자: `"row"`
    pub fn word(s: &str) -> Shape {
        Shape::text(quote(s))
    }

    pub fn list(item: Shape) -> Shape {
        Shape(match item.0 {
            Kind::Any => Kind::Text("list".into()),
            _ => Kind::List(Box::new(item)),
        })
    }

    pub fn map(fields: Vec<Field>, open: bool) -> Shape {
        Shape(if fields.is_empty() && open {
            Kind::Text("map".into())
        } else {
            Kind::Map { fields, open }
        })
    }

    /// 이 중 하나에 맞는 값
    pub fn one_of(all: Vec<Shape>) -> Shape {
        let mut out: Vec<Shape> = Vec::new();
        for s in all {
            let inner = match s.0 {
                Kind::Any => return s,
                Kind::OneOf(inner) => inner,
                _ => vec![s],
            };
            for s in inner {
                if !out.contains(&s) {
                    out.push(s);
                }
            }
        }
        match out.len() {
            1 => out.remove(0),
            _ => Shape(Kind::OneOf(out)),
        }
    }

    /// `null` 을 뺀 모양
    pub(crate) fn without_null(self) -> Shape {
        match self.0 {
            Kind::OneOf(all) => {
                let rest = all.into_iter().filter(|s| !s.is_null());
                Shape::one_of(rest.collect())
            }
            other => Shape(other),
        }
    }

    fn is_null(&self) -> bool {
        self.0 == Kind::Text("null".into())
    }

    fn or_null(self) -> Shape {
        Shape::one_of(vec![self, Shape::text("null")])
    }

    /// 이름이 있는 타입. 자기 안에 다시 나오면 이름으로 부른다. `derive` 가 쓴다.
    #[doc(hidden)]
    pub fn named(
        id: &'static str,
        name: &'static str,
        docs: impl Into<String>,
        f: impl FnOnce() -> Shape,
    ) -> Shape {
        thread_local!(static OPEN: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) });
        if OPEN.with_borrow(|o| o.contains(&id)) {
            return Shape(Kind::Ref(id));
        }
        OPEN.with_borrow_mut(|o| o.push(id));
        let shape = f();
        OPEN.with_borrow_mut(|o| o.pop());
        Shape(Kind::Named(Rc::new(Named {
            id,
            name,
            docs: docs.into(),
            shape,
        })))
    }

    /// 문서 최상위의 키들로 본 모양: 구조체의 필드들, 또는 키 하나짜리 맵으로 읽는 열거형의 항목들
    pub(crate) fn targets(self) -> Option<Vec<Field>> {
        match self.0 {
            Kind::Named(n) => n.shape.clone().targets(),
            Kind::Map { fields, .. } => Some(fields),
            Kind::OneOf(all) => {
                let mut out = Vec::new();
                for s in all {
                    match s.0 {
                        Kind::Map { fields, .. } if fields.len() == 1 => out.extend(fields),
                        _ => return None,
                    }
                }
                Some(out)
            }
            _ => None,
        }
    }

    /// 한 줄로 쓴 스키마
    pub(crate) fn line(&self, names: &Names) -> String {
        match &self.0 {
            Kind::Any => ANY.into(),
            Kind::Text(s) => s.clone(),
            Kind::List(s) => format!("[{}]", s.line(names)),
            Kind::OneOf(all) => join(
                all.iter()
                    .map(|s| (s.line(names), s.is_simple(names)))
                    .collect(),
            ),
            Kind::Map { fields, open } => {
                let mut all: Vec<String> = fields
                    .iter()
                    .map(|f| format!("{}: {}", f.key(), f.shape.line(names)))
                    .collect();
                if *open {
                    all.push("...".into());
                }
                if all.is_empty() {
                    return "{}".into();
                }
                format!("{{ {} }}", all.join(", "))
            }
            Kind::Named(n) => match names.get(n.id) {
                Some(name) => name.to_string(),
                None => n.shape.line(names),
            },
            Kind::Ref(id) => names.get(id).unwrap_or("map").to_string(),
        }
    }

    /// `?` 를 바로 붙일 수 있는지
    fn is_simple(&self, names: &Names) -> bool {
        match &self.0 {
            Kind::Any | Kind::OneOf(_) => false,
            Kind::Text(s) => !s.contains('|') && !s.contains("->"),
            Kind::List(_) | Kind::Map { .. } | Kind::Ref(_) => true,
            Kind::Named(n) => names.get(n.id).is_some() || n.shape.is_simple(names),
        }
    }

    fn has_docs(&self, names: &Names) -> bool {
        match &self.0 {
            Kind::Any | Kind::Text(_) | Kind::Ref(_) => false,
            Kind::List(s) => s.has_docs(names),
            Kind::OneOf(all) => all.iter().any(|s| s.has_docs(names)),
            Kind::Map { fields, .. } => fields
                .iter()
                .any(|f| !f.docs(names).is_empty() || f.shape.has_docs(names)),
            Kind::Named(n) => names.get(n.id).is_none() && n.shape.has_docs(names),
        }
    }

    /// 펼쳐 쓰는 이름 있는 타입의 설명 (`Option`, 리스트 안쪽까지 본다). `$$let` 에 적는 타입이면 거기에 있다.
    fn inline_docs<'s>(&'s self, names: &Names) -> &'s str {
        match &self.0 {
            Kind::Named(n) if names.get(n.id).is_none() => &n.docs,
            Kind::List(s) => s.inline_docs(names),
            Kind::OneOf(all) => {
                let mut rest = all.iter().filter(|s| !s.is_null());
                match (rest.next(), rest.next()) {
                    (Some(one), None) => one.inline_docs(names),
                    _ => "",
                }
            }
            _ => "",
        }
    }

    /// 묶음 표기. 설명이 있는 맵은 여러 줄로 쓴다. `indent` 는 지금 줄의 들여쓰기.
    fn flow(&self, indent: usize, names: &Names) -> String {
        if !self.has_docs(names) {
            return self.line(names);
        }
        match &self.0 {
            Kind::List(s) => format!("[{}]", s.flow(indent, names)),
            Kind::OneOf(all) => join(
                all.iter()
                    .map(|s| (s.flow(indent, names), s.is_simple(names)))
                    .collect(),
            ),
            Kind::Map { fields, open } => {
                let mut out = String::from("{\n");
                let last = fields.len() - 1;
                for (i, f) in fields.iter().enumerate() {
                    comment(&mut out, f.docs(names), indent + 2);
                    let end = if i < last || *open { "," } else { "" };
                    let value = f.shape.flow(indent + 2, names);
                    let _ = writeln!(out, "{:1$}{2}: {value}{end}", "", indent + 2, f.key());
                }
                if *open {
                    let _ = writeln!(out, "{:1$}...", "", indent + 2);
                }
                let _ = write!(out, "{:indent$}}}", "");
                out
            }
            Kind::Named(n) => n.shape.flow(indent, names),
            Kind::Any | Kind::Text(_) | Kind::Ref(_) => self.line(names),
        }
    }

    /// `이름:` 뒤에 올 값과 줄 끝. 설명이 있는 맵은 블록으로 쓴다.
    pub(crate) fn write_value(&self, out: &mut String, indent: usize, names: &Names) {
        match &self.0 {
            Kind::Named(n) if names.get(n.id).is_none() => n.shape.write_value(out, indent, names),
            Kind::Map { fields, open } if self.has_docs(names) => {
                out.push('\n');
                for f in fields {
                    f.write(out, indent + 2, &f.key(), names);
                }
                if *open {
                    let _ = writeln!(out, "{:1$}...", "", indent + 2);
                }
            }
            _ => {
                let _ = writeln!(out, " {}", self.flow(indent, names));
            }
        }
    }

    /// 안에 든 이름 있는 타입을 모두 센다
    fn walk(&self, seen: &mut Names) {
        match &self.0 {
            Kind::Named(n) => {
                *seen.count.entry(n.id).or_default() += 1;
                if seen.visited.insert(n.id) {
                    seen.order.push(n.clone());
                    n.shape.walk(seen);
                }
            }
            Kind::Ref(id) => {
                seen.recursive.insert(id);
            }
            Kind::List(s) => s.walk(seen),
            Kind::OneOf(all) => all.iter().for_each(|s| s.walk(seen)),
            Kind::Map { fields, .. } => fields.iter().for_each(|f| f.shape.walk(seen)),
            Kind::Any | Kind::Text(_) => {}
        }
    }
}

/// `$$let` 에 적을 타입과 그 이름
#[derive(Default)]
pub(crate) struct Names {
    count: HashMap<&'static str, usize>,
    visited: HashSet<&'static str>,
    recursive: HashSet<&'static str>,
    order: Vec<Rc<Named>>,
    /// 타입 열쇠 → `$$let` 의 이름
    names: HashMap<&'static str, String>,
    /// `$$let` 에 적을 타입들 (처음 나온 차례)
    defs: Vec<Rc<Named>>,
}

impl Names {
    /// 두 번 이상 쓰이거나 자기 안에 다시 나오는 타입에 이름을 준다. 이름이 겹치면 뒤에 숫자를 붙인다.
    pub(crate) fn new<'s>(roots: impl IntoIterator<Item = &'s Shape>) -> Names {
        let mut n = Names::default();
        for s in roots {
            s.walk(&mut n);
        }
        let mut taken: HashSet<String> = HashSet::new();
        for t in std::mem::take(&mut n.order) {
            if n.count[t.id] < 2 && !n.recursive.contains(t.id) {
                continue;
            }
            let base = type_name(t.name);
            let mut name = base.clone();
            let mut i = 2;
            while !taken.insert(name.clone()) {
                name = format!("{base}{i}");
                i += 1;
            }
            n.names.insert(t.id, name);
            n.defs.push(t);
        }
        n
    }

    fn get(&self, id: &str) -> Option<&str> {
        self.names.get(id).map(String::as_str)
    }

    /// `$$let:` 블록. 적을 타입이 없으면 빈 글자.
    pub(crate) fn write_let(&self, out: &mut String) {
        if self.defs.is_empty() {
            return;
        }
        out.push_str("\n$$let:\n");
        for t in &self.defs {
            comment(out, &t.docs, 2);
            let _ = write!(out, "  {}:", self.names[t.id]);
            t.shape.write_value(out, 2, self);
        }
    }
}

/// `$$let` 에서 쓸 수 있는 이름: 대문자로 시작하는 식별자
fn type_name(rust: &str) -> String {
    let mut s: String = rust
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if !s.starts_with(|c: char| c.is_ascii_uppercase()) {
        let mut c = s.chars();
        s = match c.next() {
            Some(f) if f.is_ascii_lowercase() => f.to_ascii_uppercase().to_string() + c.as_str(),
            _ => format!("T{s}"),
        };
    }
    s
}

impl Field {
    fn key(&self) -> String {
        let mark = if self.optional { "?" } else { "" };
        format!("{}{mark}", key_text(&self.name))
    }

    /// 자기 설명이 없으면 펼쳐 쓰는 타입의 설명
    fn docs<'s>(&'s self, names: &Names) -> &'s str {
        if self.docs.is_empty() {
            self.shape.inline_docs(names)
        } else {
            &self.docs
        }
    }

    /// `$$` 블록 바로 아래의 대상으로 쓴다. 대상에는 `?` 를 붙이지 않는다.
    pub(crate) fn write_target(&self, out: &mut String, indent: usize, names: &Names) {
        self.write(out, indent, &key_text(&self.name), names);
    }

    /// `$이름: …`
    pub(crate) fn write_placeholder(&self, out: &mut String, names: &Names) {
        self.write(out, 2, &format!("${}", self.name), names);
    }

    fn write(&self, out: &mut String, indent: usize, key: &str, names: &Names) {
        comment(out, self.docs(names), indent);
        let _ = write!(out, "{:indent$}{key}:", "");
        self.shape.write_value(out, indent, names);
    }
}

/// `a | b`. 하나와 null 뿐이면 `a?`.
fn join(mut all: Vec<(String, bool)>) -> String {
    let null = all.len();
    all.retain(|(s, _)| s != "null");
    let null = all.len() < null;
    if let ([(one, true)], true) = (&all[..], null) {
        return format!("{one}?");
    }
    let mut out: Vec<String> = all
        .into_iter()
        // 함수 타입의 결과는 `|` 까지 묶으므로 괄호로 나눈다
        .map(|(s, _)| {
            if s.contains("->") {
                format!("({s})")
            } else {
                s
            }
        })
        .collect();
    if null {
        out.push("null".into());
    }
    out.join(" | ")
}

pub(crate) fn comment(out: &mut String, docs: &str, indent: usize) {
    for l in docs.lines() {
        let text = format!("{:indent$}# {l}", "");
        let _ = writeln!(out, "{}", text.trim_end());
    }
}

fn quote(s: &str) -> String {
    let s = s
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n");
    format!("\"{s}\"")
}

fn key_text(name: &str) -> String {
    let start = |c: char| c.is_ascii_alphabetic() || c == '_';
    let ident = name.starts_with(start) && name.chars().all(|c| start(c) || c.is_ascii_digit());
    if ident {
        name.into()
    } else {
        quote(name)
    }
}

macro_rules! basic {
    ($($text:literal: $($t:ty)*;)*) => {$($(
        impl Schema for $t {
            fn shape() -> Shape {
                Shape::text($text)
            }
        }
    )*)*};
}
basic! {
    "null": ();
    "bool": bool;
    "int": i8 i16 i32 i64 isize u8 u16 u32 u64 usize;
    "str": String str char;
}

macro_rules! float {
    ($($t:ty)*) => {$(
        impl Schema for $t {
            fn shape() -> Shape {
                Shape::one_of(vec![Shape::text("int"), Shape::text("float")])
            }
        }
    )*};
}
float!(f32 f64);

impl Schema for Value {
    fn shape() -> Shape {
        Shape::any()
    }
}

impl<T: Schema> Schema for Option<T> {
    fn shape() -> Shape {
        T::shape().or_null()
    }
    fn optional() -> bool {
        true
    }
}

macro_rules! same {
    ($($t:ty)*) => {$(
        impl<T: Schema + ?Sized> Schema for $t {
            fn shape() -> Shape {
                T::shape()
            }
            fn docs() -> String {
                T::docs()
            }
            fn optional() -> bool {
                T::optional()
            }
        }
    )*};
}
same!(&T Box<T> std::rc::Rc<T> std::sync::Arc<T>);

impl<T: Schema> Schema for Vec<T> {
    fn shape() -> Shape {
        Shape::list(T::shape())
    }
}

impl<T: Schema, const N: usize> Schema for [T; N] {
    fn shape() -> Shape {
        Shape::list(T::shape())
    }
}

macro_rules! tuple {
    ($($t:ident)*) => {
        impl<$($t: Schema),*> Schema for ($($t,)*) {
            fn shape() -> Shape {
                Shape::list(Shape::one_of(vec![$($t::shape()),*]))
            }
        }
    };
}
tuple!(A B);
tuple!(A B C);
tuple!(A B C D);

// 키를 미리 알 수 없는 맵은 값의 모양까지 적을 표기가 없다
impl<V> Schema for BTreeMap<String, V> {
    fn shape() -> Shape {
        Shape::text("map")
    }
}
impl<V, S> Schema for HashMap<String, V, S> {
    fn shape() -> Shape {
        Shape::text("map")
    }
}
