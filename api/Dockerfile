# relay-api (Rust). Compila na própria VM (aarch64); o binário roda num Debian mínimo.
FROM rust:1.97-slim-trixie AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
# Camada de dependências: só recompila quando o Cargo.lock muda.
RUN mkdir src && echo 'fn main() {}' > src/main.rs && cargo build --release --locked && rm -rf src
COPY src ./src
RUN touch src/main.rs && cargo build --release --locked

FROM debian:trixie-slim
COPY --from=build /src/target/release/relay-api /usr/local/bin/relay-api
ENV RUST_LOG=info
CMD ["relay-api"]
