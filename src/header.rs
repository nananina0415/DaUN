//! 파일 머리 줄: `#!DaUN s0.5.0`, 패치 파일은 `#!DaUN s0.5.0 patch`.
//!
//! 명세 버전은 1.0 전에는 `s0.x.y`, 1.0 부터는 `sx.y` 다. x 가 바뀌면 이전 파일이 깨질 수 있고(0.x 에서는 둘째 자리),
//! 마지막 자리는 기능 추가다. 구현은 파괴적 변경 자리가 같고 기능 자리가 자기 것 이하인 파일을 읽는다.

use crate::error::Error;

/// 이 구현이 따르는 명세 버전
pub const SPEC_VERSION: &str = "s0.5.0";

/// 머리 줄의 내용
#[derive(Debug, Clone, PartialEq)]
pub struct Header {
    /// `s0.5.0`
    pub spec: String,
    /// 패치 파일인지
    pub patch: bool,
}

const PREFIX: &str = "#!DaUN ";

fn example(patch: bool) -> String {
    let mark = if patch { " patch" } else { "" };
    format!("{PREFIX}{SPEC_VERSION}{mark}")
}

/// 첫 줄의 머리를 읽고, 이 구현이 읽을 수 있는 명세 버전인지 확인한다.
pub fn read_header(src: &str) -> Result<Header, Error> {
    let line = src.split('\n').next().unwrap_or("").trim_end_matches('\r');
    let missing = || {
        Error::at(
            src,
            0,
            format!(
                "첫 줄에 파일 머리 {} 가 있어야 합니다 (패치 파일은 {})",
                example(false),
                example(true)
            ),
        )
    };
    let rest = line.strip_prefix(PREFIX).ok_or_else(missing)?;
    let mut words = rest.split_whitespace();
    let spec = words.next().ok_or_else(missing)?;
    let at = |word: &str| Error::at(src, word.as_ptr() as usize - src.as_ptr() as usize, "");
    let fail = |word: &str, msg: String| Error {
        message: msg,
        ..at(word)
    };
    let parts = version(spec).ok_or_else(|| {
        fail(
            spec,
            format!("명세 버전은 s0.x.y (1.0 부터 sx.y) 로 씁니다: {spec}"),
        )
    })?;
    let mine = version(SPEC_VERSION).expect("이 구현의 명세 버전");
    // (파괴적 변경 자리, 기능 자리)
    let split = |v: &[u64]| -> (Vec<u64>, u64) { (v[..v.len() - 1].to_vec(), v[v.len() - 1]) };
    let ((file_break, file_feature), (my_break, my_feature)) = (split(&parts), split(&mine));
    if file_break != my_break {
        return Err(fail(
            spec,
            format!("DaUN {spec} 형식은 이 구현({SPEC_VERSION})과 호환되지 않습니다"),
        ));
    }
    if file_feature > my_feature {
        return Err(fail(
            spec,
            format!("이 파일은 DaUN {spec} 이 필요합니다 (이 구현: {SPEC_VERSION})"),
        ));
    }
    let mut patch = false;
    for w in words {
        match w {
            "patch" if !patch => patch = true,
            "patch" => return Err(fail(w, "patch 가 두 번 있습니다".into())),
            _ => {
                return Err(fail(
                    w,
                    format!("알 수 없는 머리 정보 '{w}' 입니다 (쓸 수 있는 것: patch)"),
                ))
            }
        }
    }
    Ok(Header {
        spec: spec.to_string(),
        patch,
    })
}

/// 원본 파일인지 패치 파일인지 확인한다
pub(crate) fn expect_kind(src: &str, patch: bool) -> Result<Header, Error> {
    let h = read_header(src)?;
    if h.patch != patch {
        let message = if patch {
            format!("패치 파일은 머리 줄에 patch 를 붙입니다: {}", example(true))
        } else {
            "패치 파일입니다. 원본 위에 겹칠 때는 Context::eval_patched 로 평가합니다".to_string()
        };
        return Err(Error::at(src, 0, message));
    }
    Ok(h)
}

/// `s0.5.0` → [0, 5, 0]. 1.0 전에는 세 자리, 1.0 부터는 두 자리.
fn version(s: &str) -> Option<Vec<u64>> {
    let parts: Vec<u64> = s
        .strip_prefix('s')?
        .split('.')
        .map(|p| {
            let ok = !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit());
            ok.then(|| p.parse().ok()).flatten()
        })
        .collect::<Option<_>>()?;
    let want = if parts.first() == Some(&0) { 3 } else { 2 };
    (parts.len() == want).then_some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(src: &str) -> Header {
        read_header(src).unwrap_or_else(|e| panic!("{e}"))
    }
    fn err(src: &str) -> String {
        read_header(src).unwrap_err().message
    }

    #[test]
    fn 머리_줄을_읽는다() {
        assert!(!ok("#!DaUN s0.5.0\na: 1").patch);
        assert!(ok("#!DaUN s0.5.0 patch\r\na: 1").patch);
        assert_eq!(ok("#!DaUN s0.5.0").spec, "s0.5.0");
    }

    #[test]
    fn 맞지_않는_머리는_오류다() {
        assert!(err("a: 1").contains("첫 줄에 파일 머리"));
        assert!(err("\n#!DaUN s0.5.0").contains("첫 줄에 파일 머리"));
        assert!(err("#!daun s0.5.0").contains("첫 줄에 파일 머리"));
        assert!(err("#!DaUN 0.5.0").contains("s0.x.y"));
        assert!(err("#!DaUN s0.5").contains("s0.x.y"));
        assert!(err("#!DaUN s1.0.0").contains("s0.x.y"));
        assert!(err("#!DaUN s0.5.9").contains("DaUN s0.5.9 이 필요합니다"));
        assert!(err("#!DaUN s0.6.0").contains("호환되지 않습니다"));
        assert!(err("#!DaUN s1.0").contains("호환되지 않습니다"));
        assert!(err("#!DaUN s0.5.0 patch patch").contains("두 번"));
        assert!(err("#!DaUN s0.5.0 strict").contains("'strict'"));
        let e = read_header("#!DaUN s0.5.0 strict").unwrap_err();
        assert_eq!((e.line, e.column), (1, 15));
    }
}
