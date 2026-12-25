//! 바이트 위치 ↔ LSP 위치(줄, UTF-16 칸), 경로 ↔ URI.

use lsp_types::{Position, Range};

/// `offset` 의 LSP 위치
pub fn position(src: &str, offset: usize) -> Position {
    let mut at = offset.min(src.len());
    while !src.is_char_boundary(at) {
        at -= 1;
    }
    let line_start = src[..at].rfind('\n').map_or(0, |i| i + 1);
    Position {
        line: src[..at].matches('\n').count() as u32,
        character: src[line_start..at].encode_utf16().count() as u32,
    }
}

pub fn range(src: &str, start: usize, end: usize) -> Range {
    Range {
        start: position(src, start),
        end: position(src, end),
    }
}

/// `n` 번째 줄(0부터)이 시작하는 자리
fn line_start(src: &str, n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    src.match_indices('\n')
        .nth(n - 1)
        .map_or(src.len(), |(i, _)| i + 1)
}

pub fn offset(src: &str, p: Position) -> usize {
    let start = line_start(src, p.line as usize);
    let mut left = p.character as usize;
    for (i, c) in src[start..].char_indices() {
        if left == 0 || c == '\n' {
            return start + i;
        }
        left = left.saturating_sub(c.len_utf16());
    }
    src.len()
}

/// DaUN 오류의 줄·칸(1부터, 글자 단위)이 가리키는 자리. 위치가 없으면 파일 처음.
pub fn error_offset(src: &str, line: usize, column: usize) -> usize {
    if line == 0 {
        return 0;
    }
    let start = line_start(src, line - 1);
    src[start..]
        .char_indices()
        .nth(column.saturating_sub(1))
        .map_or(src.len(), |(i, _)| start + i)
}

/// `file://` URI 가 가리키는 경로
pub fn uri_path(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let path = &rest[rest.find('/')?..];
    let b = path.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%')
            .then(|| path.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(c) => {
                out.push(c);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

pub fn path_uri(path: &str) -> lsp_types::Uri {
    let mut out = String::from("file://");
    for c in path.bytes() {
        if c.is_ascii_alphanumeric() || b"/-._~".contains(&c) {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out.parse().expect("이스케이프한 경로는 올바른 URI 다")
}

pub fn is_ident(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 위치는_utf16_칸으로_센다() {
        let src = "a: \"가😀b\"\nc";
        let b = src.find('b').unwrap();
        assert_eq!(position(src, b), Position::new(0, 7));
        assert_eq!(offset(src, Position::new(0, 7)), b);
        assert_eq!(offset(src, Position::new(1, 0)), src.len() - 1);
        assert_eq!(offset(src, Position::new(0, 99)), src.find('\n').unwrap());
        assert_eq!(offset(src, Position::new(9, 0)), src.len());
        assert_eq!(error_offset(src, 1, 7), b);
    }

    #[test]
    fn 경로와_uri_를_바꾼다() {
        let p = "/홈/a b/#x.daun";
        assert_eq!(uri_path(path_uri(p).as_str()).as_deref(), Some(p));
        assert_eq!(uri_path("untitled:1"), None);
    }
}
