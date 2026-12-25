{
  description = "DaUN: 파서·평가기, 언어 서버, 에디터 지원";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-25.11";

  outputs = { nixpkgs, ... }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAll = f: nixpkgs.lib.genAttrs systems (s: f nixpkgs.legacyPackages.${s});
    in {
      devShells = forAll (pkgs: {
        default = pkgs.mkShell {
          packages = with pkgs; [
            cargo
            rustc
            rustc.llvmPackages.lld
            clippy
            rustfmt
            tree-sitter
            nodejs
            # Zed 확장: 핵심 모듈을 컴포넌트로 바꾸고, 문법을 wasm 으로 컴파일한다
            wasm-tools
          ];
          WASI_CC = "${pkgs.pkgsCross.wasi32.stdenv.cc}/bin/wasm32-unknown-wasi-clang";
        };
      });
    };
}
