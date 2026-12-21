//! 파싱 결과(구문 트리). 평가 전의 모습 그대로이며 모든 노드에 원본 위치가 붙는다.

/// 원본 문자열의 바이트 범위.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Span { start, end }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub kind: NodeKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NodeKind {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<Item>),
    Map(Vec<Entry>),
    /// `@a.b`, `@.x`, `@..x`
    Ref(Ref),
    /// `$name`, `$name.a.0`
    Param {
        name: String,
        path: Vec<Seg>,
    },
    /// 지역 변수와 그 안의 경로: `u`, `u.hp`, `u.0`
    Var {
        name: String,
        path: Vec<Seg>,
    },
    /// `(head args…)`. 중위식 `(calc a + b)` 도 `+` 호출로 바뀌어 여기에 들어간다.
    Call {
        head: String,
        args: Vec<Node>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Value(Node),
    /// `...식`
    Spread(Node),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    Pair {
        key: Key,
        value: Node,
    },
    /// `...식`
    Spread(Node),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    /// 식별자 키 또는 따옴표 키
    Name(String, Span),
    /// `(식): 값`
    Computed(Node),
}

/// 문서 하나: `---` 로 나뉜 구간. `--- 이름` 으로 레이블을 붙일 수 있다.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    /// `--- tokens` 의 `tokens`. `_` 로 시작하면 참조만 되고 결과에서는 빠진다.
    pub label: Option<String>,
    pub body: Node,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ref {
    /// `@@레이블.경로` 의 레이블. `None` 이면 지금 문서.
    pub doc: Option<String>,
    /// `None`: 문서 최상위부터 (`@a`). `Some(0)`: 지금 맵 (`@.a`). `Some(1)`: 한 단계 위 (`@..a`).
    pub up: Option<usize>,
    pub path: Vec<Seg>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Seg {
    Key(String),
    Index(usize),
}
