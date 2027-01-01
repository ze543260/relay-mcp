# Escriba (transcrição das chamadas). Roda na VPS ARM, sem GPU: whisper.cpp compilado aqui, modelos num volume.
FROM debian:bookworm-slim AS whisper
ARG WHISPER_CPP=v1.9.5
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends git cmake g++ make ca-certificates >/dev/null \
 && git clone -q --depth 1 --branch "$WHISPER_CPP" https://github.com/ggml-org/whisper.cpp /w \
 && cmake -S /w -B /w/build -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF -DWHISPER_BUILD_TESTS=OFF >/dev/null \
 && cmake --build /w/build -j"$(nproc)" --target whisper-cli >/dev/null \
 && strip /w/build/bin/whisper-cli

# O SDK do LiveKit baixa o WebRTC já compilado, que só aceita clang 21 ou mais novo e usa os cabeçalhos do GLib.
FROM rust:1.97-slim-trixie AS escriba
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends clang-22 libglib2.0-dev pkg-config >/dev/null \
 && rm -rf /var/lib/apt/lists/*
ENV CXX=clang++-22
WORKDIR /escriba
# As dependências demoram; nesta camada, só recompilam quando o Cargo.toml ou o Cargo.lock mudam.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && cargo build --release --locked
COPY src src
RUN touch src/main.rs && cargo build --release --locked

FROM debian:trixie-slim
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends ca-certificates ffmpeg libgomp1 libstdc++6 tzdata >/dev/null \
 && rm -rf /var/lib/apt/lists/*
COPY --from=whisper /w/build/bin/whisper-cli /usr/local/bin/
COPY --from=escriba /escriba/target/release/relay-escriba /usr/local/bin/
RUN useradd -u 10001 -M escriba
USER escriba
CMD ["relay-escriba"]
