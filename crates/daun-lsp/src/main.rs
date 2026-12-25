fn main() {
    match std::env::args().nth(1).as_deref() {
        None | Some("--stdio") => {}
        Some("--version") => return println!("daun-lsp {}", env!("CARGO_PKG_VERSION")),
        Some(_) => {
            eprintln!(
                "사용법: daun-lsp [--version]\n에디터가 표준 입출력으로 실행하는 언어 서버입니다."
            );
            std::process::exit(2);
        }
    }
    // 괄호가 깊게 겹친 파일도 읽을 수 있게 스택을 넉넉히 준다
    let server = std::thread::Builder::new().stack_size(256 << 20).spawn(|| {
        let (conn, io) = lsp_server::Connection::stdio();
        daun_lsp::run(conn).map_err(|e| e.to_string())?;
        io.join().map_err(|e| e.to_string())
    });
    let result = server.expect("스레드를 만들 수 없습니다").join();
    if let Ok(Err(e)) = &result {
        eprintln!("daun-lsp: {e}");
    }
    std::process::exit(if matches!(result, Ok(Ok(()))) { 0 } else { 1 });
}
