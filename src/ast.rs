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
    /// 패치가 원본 위에 덮은 값 (패치를 적용한 결과에만 나온다)
    Patched(Box<Patch>),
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
