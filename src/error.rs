use std::fmt;

/// 파싱·평가 오류. `line`/`column` 은 1부터 (위치가 없는 오류는 0).
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub message: String,
    pub file: Option<String>,
    pub line: usize,
    pub column: usize,
    /// 참조를 따라온 경로 (순환 참조 등). 예: `["a", "b", "a"]`
    pub chain: Vec<String>,
    /// 앱이 넣는 값을 몰라서 계산하지 못했다 (`Context::check` 안에서만 쓴다)
    pub(crate) unknown: bool,
}

impl Error {
    pub(crate) fn at(src: &str, pos: usize, message: impl Into<String>) -> Self {
        let pos = pos.min(src.len());
        let before = &src[..pos];
        let line = before.matches('\n').count() + 1;
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        let column = src[line_start..pos].chars().count() + 1;
        Error {
            message: message.into(),
            file: None,
            line,
            column,
            chain: Vec::new(),
            unknown: false,
        }
    }

    pub(crate) fn new(message: impl Into<String>) -> Self {
        Error {
            message: message.into(),
            file: None,
            line: 0,
            column: 0,
            chain: Vec::new(),
            unknown: false,
        }
    }

    pub(crate) fn with_chain(mut self, chain: Vec<String>) -> Self {
        self.chain = chain;
        self
    }

    /// 오류 메시지에 파일 이름을 붙인다. 이미 붙어 있으면(임포트한 파일의 오류 등) 그대로 둔다.
    pub fn with_file(mut self, file: impl Into<String>) -> Self {
        if self.file.is_none() {
            self.file = Some(file.into());
        }
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(file) = &self.file {
            write!(f, "{file}:")?;
        }
        if self.line > 0 {
            write!(f, "{}:{}: ", self.line, self.column)?;
        } else if self.file.is_some() {
            write!(f, " ")?;
        }
        write!(f, "{}", self.message)?;
        if !self.chain.is_empty() {
            write!(f, "\n  참조 경로: {}", self.chain.join(" → "))?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}
