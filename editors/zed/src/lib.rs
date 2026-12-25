//! PATH 에 있는 `daun-lsp` 를 실행한다. 위치는 Zed 설정의 `lsp.daun-lsp.binary` 로 바꿀 수 있다.

use zed_extension_api::{self as zed, settings::LspSettings, LanguageServerId, Result, Worktree};

struct Daun;

impl zed::Extension for Daun {
    fn new() -> Self {
        Daun
    }

    fn language_server_command(
        &mut self,
        id: &LanguageServerId,
        worktree: &Worktree,
    ) -> Result<zed::Command> {
        let binary = LspSettings::for_worktree(id.as_ref(), worktree)
            .ok()
            .and_then(|s| s.binary);
        let (path, args) = binary.map_or((None, None), |b| (b.path, b.arguments));
        let command = path
            .or_else(|| worktree.which("daun-lsp"))
            .ok_or("daun-lsp 를 PATH 에서 찾지 못했습니다")?;
        Ok(zed::Command {
            command,
            args: args.unwrap_or_default(),
            env: worktree.shell_env(),
        })
    }
}

zed::register_extension!(Daun);
