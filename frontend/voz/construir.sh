#!/bin/sh
# Compila a cadeia de voz e deixa o resultado onde o web o usa. Rode depois de mexer em src/ e faça commit do .bin.
# Precisa do Rust com o alvo wasm: rustup target add wasm32-unknown-unknown
set -eu
cd "$(dirname "$0")"
destino=../web/src/features/chamadas/voz
cargo build --release --locked --target wasm32-unknown-unknown
# Vai comprimido (11 MB viram 3) e com nome neutro: em .gz, há servidor que descomprime sozinho no caminho.
gzip -9nc "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/voz.wasm" > "$destino/voz.bin"
ls -l "$destino/voz.bin"
