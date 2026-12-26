//! 파싱 결과(구문 트리). 평가 전의 모습 그대로이며 모든 노드에 원본 위치가 붙는다.

/// 원본 문자열의 바이트 범위.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    /// 어느 파일인지 (평가 단위 안의 번호). 직접 파싱한 파일은 0, 임포트·패치 파일은 1부터.
    pub file: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Span {
            start,
            end,
            file: 0,
        }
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
    /// 참조가 가리키는 함수 호출: `(@_f a b)`
    Apply {
        func: Box<Node>,
        args: Vec<Node>,
    },
    /// `(match 값 패턴 -> 식 … else -> 식)`. 위에서부터 처음 맞는 갈래를 쓴다.
    Match {
        value: Box<Node>,
        arms: Vec<Arm>,
    },
    /// 패치가 원본 위에 덮은 값 (패치를 적용한 결과에만 나온다)
    Patched(Box<Patch>),
    /// 읽지 못한 값 (`parse_lenient` 결과에만 나온다)
    Invalid,
}

/// `match` 의 갈래 하나
#[derive(Debug, Clone, PartialEq)]
pub struct Arm {
    /// `None` 이면 `else`. 조건식이 없는 스키마만 올 수 있다.
    pub pattern: Option<SchemaNode>,
    /// `None` 이면 `!` (`nothing`)
    pub body: Option<Node>,
}

/// 패치가 덮은 값 하나
#[derive(Debug, Clone, PartialEq)]
pub struct Patch {
    /// 덮기 전 값
    pub prev: Prev,
    pub op: PatchOp,
    /// 패치 값이 `self`(덮기 전 값)를 쓰는지
    pub uses_prev: bool,
    /// 패치에 쓴 자리 (오류 위치)
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Prev {
    /// 원본(또는 앞 패치)의 노드
    Node(Box<Node>),
    /// 원본 맵에 직접 쓰지 않고 펼치기·계산된 키로 생긴 키. 평가할 때 같은 맵에서 찾는다.
    Spread(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum PatchOp {
    /// 새 값으로 바꾼다 (`=키:`, 또는 원본과 모양이 같은 값)
    Set(Node),
    /// 새 값으로 바꾸되 원본과 모양(맵·리스트·값)이 같아야 한다 (평가해야 모양을 알 때)
    Value(Node),
    /// 맵 위에 맵을 깊게 합친다 (원본이 식이라 구문 트리로 합칠 수 없을 때).
    /// 노드는 `{ ...self, 패치 키… }` 모양이고, 원본이 맵인지 평가할 때 확인한다.
    Merge(Node),
    /// 펼친 맵·계산된 키 옆에 새 키를 만든다 (`+키:`). 그 키가 이미 있으면 평가할 때 오류.
    Add(Node),
}

/// 패치 파일에서 키 앞에 붙이는 표시
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// `+키: 값` 새 키
    Add,
    /// `=키: 값` 모양과 무관하게 교체
    Replace,
    /// `!키` 지우기
    Delete,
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
    /// 패치 파일의 표시 붙은 키 (`+키: 값`, `!키` …). 패치를 적용하면 다른 항목으로 바뀐다.
    Mark {
        mark: Mark,
        key: String,
        /// 표시부터 키 끝까지
        span: Span,
        /// `!키` 는 값이 없다
        value: Option<Node>,
    },
    /// 패치 문서 맨 처음의 `let:` 블록 (패치에서만 쓰는 지역 변수). 패치를 적용하면 사라진다.
    Let {
        /// `let` 키 자리
        span: Span,
        value: Node,
    },
    /// 펼친 맵·계산된 키에서 온 키를 지운다. 그런 키가 없으면 평가할 때 오류.
    Hidden {
        key: String,
        span: Span,
    },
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
    /// 레이블 자리. 레이블이 없으면 `None`.
    pub label_span: Option<Span>,
    /// 문서가 차지하는 범위 (`---` 줄은 빼고, 다음 `---` 앞까지)
    pub span: Span,
    pub body: Node,
    /// 최상위의 `$$` 블록들 (스키마 단언). 데이터가 아니므로 `body` 에는 들어가지 않는다.
    pub schemas: Vec<SchemaBlock>,
}

/// 타입 이름을 정하는 블록의 이름: `$$let`
pub const LET_BLOCK: &str = "let";

/// `$$:` 또는 `$$이름:` 블록
#[derive(Debug, Clone, PartialEq)]
pub struct SchemaBlock {
    /// `$$types` 의 `types`. 다른 파일이 이 이름으로 임포트한다. `$$let` 은 단언이 아니라 타입 이름을 정한다.
    pub name: Option<String>,
    pub entries: Vec<SchemaEntry>,
    /// `$$이름` 자리
    pub span: Span,
}

/// `$$` 블록이나 맵 스키마의 항목
#[derive(Debug, Clone, PartialEq)]
pub enum SchemaEntry {
    Field {
        key: SchemaKey,
        /// `키?: 스키마`
        optional: bool,
        schema: SchemaNode,
        /// 키 자리
        span: Span,
    },
    /// `...식`
    Spread(SchemaSpread),
    /// 식 없는 `...`: 적지 않은 키도 허용 (맵 스키마에서만)
    Open(Span),
}

#[derive(Debug, Clone, PartialEq)]
pub enum SchemaKey {
    /// `enemy.point`. 맵 스키마 안에서는 한 칸이다.
    Path(Vec<Seg>),
    /// `$theme`, `$theme.size`
    Param { name: String, path: Vec<Seg> },
    /// `(식): 스키마`. `$$` 블록 바로 아래에서는 문자열을 경로로 읽는다.
    Computed(Node),
}

/// 펼칠 수 있는 스키마 항목들
#[derive(Debug, Clone, PartialEq)]
pub enum SchemaSpread {
    Entries(Vec<SchemaEntry>),
    /// `(import "경로" "$$이름")` 호출 노드
    Import(Node),
    When(Node, Box<SchemaSpread>),
    If(Node, Box<SchemaSpread>, Box<SchemaSpread>),
    Merge(Vec<SchemaSpread>),
    /// `(merge …)` 안의 `(for 이름 in 리스트 where 조건 { … })`
    For {
        var: String,
        var_span: Span,
        list: Node,
        cond: Option<Node>,
        body: Box<SchemaSpread>,
    },
}

impl SchemaBlock {
    /// 타입 이름을 정하는 `$$let` 블록인지
    pub fn is_let(&self) -> bool {
        self.name.as_deref() == Some(LET_BLOCK)
    }

    /// 스키마 안에 쓴 식들 (조건, 리스트, 계산된 키, 임포트)
    pub fn exprs(&self) -> Vec<&Node> {
        let mut out = Vec::new();
        entry_exprs(&self.entries, &mut out);
        out
    }
}

fn entry_exprs<'a>(entries: &'a [SchemaEntry], out: &mut Vec<&'a Node>) {
    for e in entries {
        match e {
            SchemaEntry::Field { key, schema, .. } => {
                if let SchemaKey::Computed(n) = key {
                    out.push(n);
                }
                schema_exprs(schema, out);
            }
            SchemaEntry::Spread(s) => spread_exprs(s, out),
            SchemaEntry::Open(_) => {}
        }
    }
}

fn spread_exprs<'a>(s: &'a SchemaSpread, out: &mut Vec<&'a Node>) {
    match s {
        SchemaSpread::Entries(e) => entry_exprs(e, out),
        SchemaSpread::Import(n) => out.push(n),
        SchemaSpread::When(c, a) => {
            out.push(c);
            spread_exprs(a, out);
        }
        SchemaSpread::If(c, a, b) => {
            out.push(c);
            spread_exprs(a, out);
            spread_exprs(b, out);
        }
        SchemaSpread::Merge(all) => all.iter().for_each(|s| spread_exprs(s, out)),
        SchemaSpread::For {
            list, cond, body, ..
        } => {
            out.push(list);
            out.extend(cond);
            spread_exprs(body, out);
        }
    }
}

pub(crate) fn schema_exprs<'a>(s: &'a SchemaNode, out: &mut Vec<&'a Node>) {
    match &s.kind {
        SchemaKind::Type(_)
        | SchemaKind::Named(_)
        | SchemaKind::Literal(_)
        | SchemaKind::Nothing
        | SchemaKind::Invalid => {}
        SchemaKind::Map(e) => entry_exprs(e, out),
        SchemaKind::List(a) | SchemaKind::Nullable(a) => schema_exprs(a, out),
        SchemaKind::Union(all) => all.iter().for_each(|a| schema_exprs(a, out)),
        SchemaKind::Fn(f) => {
            for a in f.required.iter().chain(&f.optional).chain(&f.rest) {
                schema_exprs(a, out);
            }
            schema_exprs(&f.result, out);
        }
        SchemaKind::When(c, a) => {
            out.push(c);
            schema_exprs(a, out);
        }
        SchemaKind::If(c, a, b) => {
            out.push(c);
            schema_exprs(a, out);
            schema_exprs(b, out);
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SchemaNode {
    pub kind: SchemaKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SchemaKind {
    Type(BasicType),
    /// `$$let` 에서 이름 붙인 타입. 대문자로 시작한다.
    Named(String),
    /// `"row"`, `3`, `true`: 바로 그 값
    Literal(Literal),
    Map(Vec<SchemaEntry>),
    List(Box<SchemaNode>),
    /// `스키마?`
    Nullable(Box<SchemaNode>),
    Union(Vec<SchemaNode>),
    Fn(Box<SchemaFn>),
    /// 읽지 못한 스키마 (`parse_lenient` 결과에만 나온다)
    Invalid,
    /// `!`: 함수 결과가 `nothing` 일 수 있다 (함수의 결과 타입에만 나온다)
    Nothing,
    When(Node, Box<SchemaNode>),
    If(Node, Box<SchemaNode>, Box<SchemaNode>),
}

/// 스키마에 적은 값. `null` 은 `BasicType::Null` 이다.
#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
}

impl std::fmt::Display for Literal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Literal::Bool(b) => write!(f, "{b}"),
            Literal::Int(i) => write!(f, "{i}"),
            Literal::Float(x) => write!(f, "{x:?}"),
            Literal::Str(s) => write!(f, "{s:?}"),
        }
    }
}

/// `fn(필수; 선택, ...[나머지]) -> 결과`
#[derive(Debug, Clone, PartialEq)]
pub struct SchemaFn {
    pub required: Vec<SchemaNode>,
    pub optional: Vec<SchemaNode>,
    pub rest: Option<SchemaNode>,
    pub result: SchemaNode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BasicType {
    Null,
    Bool,
    Int,
    Float,
    Str,
    List,
    Map,
}

impl BasicType {
    pub const ALL: [BasicType; 7] = [
        BasicType::Null,
        BasicType::Bool,
        BasicType::Int,
        BasicType::Float,
        BasicType::Str,
        BasicType::List,
        BasicType::Map,
    ];

    pub fn name(self) -> &'static str {
        match self {
            BasicType::Null => "null",
            BasicType::Bool => "bool",
            BasicType::Int => "int",
            BasicType::Float => "float",
            BasicType::Str => "str",
            BasicType::List => "list",
            BasicType::Map => "map",
        }
    }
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
