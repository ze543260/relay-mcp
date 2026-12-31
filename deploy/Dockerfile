# Servidor do relay: API, tempo real, anexos e o web, num binário só. Contexto: a raiz do repositório.
#   WEB=construir (padrão)  faz o build do web aqui
#   WEB=pronto              usa o frontend/web/dist que já está no contexto (deploy da VM)
ARG WEB=construir

FROM node:22-slim AS web-construir
WORKDIR /src/frontend/web
COPY frontend/web/package.json frontend/web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY frontend/web/ ./
# A página /ds importa ../../../../design/tokens.json.
COPY frontend/design/tokens.json ../design/
RUN npm run build && mv dist /web

FROM scratch AS web-pronto
COPY frontend/web/dist /web

FROM web-${WEB} AS web

FROM rust:1.97-slim-trixie AS servidor
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY api api
COPY fluxos fluxos
COPY ferramentas ferramentas
COPY cliente cliente
COPY frontend/design frontend/design
COPY frontend/dashboard.html frontend/
# As dependências ficam no cache entre um build e outro. O `touch` faz valer o que está no contexto: ao voltar uma versão,
# o código é mais velho que o cache e o cargo acharia que não mudou nada.
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/src/target \
    touch api/src/main.rs fluxos/src/lib.rs ferramentas/src/lib.rs \
    && cargo build --release --locked -p relay-api \
    && cp target/release/relay-api /usr/local/bin/

FROM debian:trixie-slim
COPY --from=servidor /usr/local/bin/relay-api /usr/local/bin/
COPY --from=web /web /web
# O /mcp usa o cliente HTTP do relay-ferramentas (o mesmo do `relay`), que carrega as CAs do sistema ao nascer.
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
# Dono do banco e dos anexos. Um volume novo em /dados já nasce com ele.
RUN mkdir /dados && chown 1000:1000 /dados
USER 1000:1000
# O SQLite guarda ordenações grandes em disco, e no compose só /dados aceita escrita.
ENV RELAY_WEB=/web RELAY_DB=/dados/relay.sqlite RELAY_ARQUIVOS=/dados/arquivos SQLITE_TMPDIR=/dados
CMD ["relay-api"]
