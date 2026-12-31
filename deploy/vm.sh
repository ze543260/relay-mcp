#!/usr/bin/env bash
# Deploy do relay na VM, rodado pelo runner self-hosted (.github/workflows/deploy.yml) a partir do checkout, com o web
# já construído. Copia o código para /srv/vm, sobe o compose e confere; se algo falhar, volta a versão anterior.
# Segredos (relay/servidor.env, relay/smtp.env, livekit/livekit.env) e dados (relay/dados) ficam na VM: daqui, só o dono
# dos arquivos de dados é acertado.
set -euo pipefail
SRC=$(cd "$(dirname "$0")/.." && pwd)
D=${RELAY_VM_DIR:-/srv/vm}
SAUDE=${RELAY_SAUDE_URL:-http://100.112.90.56:8790/}
MODELO=$D/transcricao/modelos/ggml/ggml-small-q5_1.bin
ESCRIBA_UID=$(id -u) ESCRIBA_GID=$(id -g)
export ESCRIBA_UID ESCRIBA_GID

for f in relay/servidor.env livekit/livekit.env; do
  [[ -f $D/$f ]] || { echo "::error::falta $D/$f na VM (ver README, Deploy na VM)"; exit 1; }
done

# ---------- cópia do que está no ar ----------
# relay/Dockerfile e api são de quando o servidor era em Python: saem no primeiro deploy sem ele.
TROCA=(compose.yaml livekit/livekit.yaml relay/app relay/Dockerfile api transcricao/app)
ANTES=$(mktemp -d)
trap 'rm -rf "$ANTES"' EXIT
for p in "${TROCA[@]}"; do
  [[ -e $D/$p ]] || continue
  mkdir -p "$ANTES/$(dirname "$p")"
  cp -r --preserve=timestamps "$D/$p" "$ANTES/$p"
done
era_python() { grep -q '^  relay:' "$ANTES/compose.yaml" 2>/dev/null; }

compose() { docker compose --project-directory "$D" -f "${ARQUIVO:-$D/compose.yaml}" "$@"; }

saudavel() {
  for _ in $(seq 30); do
    curl -fsS -o /dev/null --max-time 3 "$SAUDE" && return 0
    sleep 2
  done
  return 1
}

restaurar_arquivos() {
  for p in "${TROCA[@]}"; do
    rm -rf "${D:?}/$p"
    [[ ! -e $ANTES/$p ]] || cp -r --preserve=timestamps "$ANTES/$p" "$D/$p"
  done
}

# Antes da troca: a versão anterior continua no ar, só os arquivos voltam.
desistir() {
  echo "::error::$1; a versão anterior segue no ar"
  restaurar_arquivos
  exit 1
}

# Depois da troca: o servidor novo sai antes de o anterior subir, porque os dois usam a mesma porta.
voltar() {
  # O log do servidor fica na VM (`docker compose logs`): o do Actions é público.
  echo "::error::$1; voltando a versão anterior"
  compose rm -sf relay-api || true
  restaurar_arquivos
  ! era_python || servicos+=(relay)
  compose up -d --build "${servicos[@]}" || true
  saudavel && echo "a versão anterior voltou" || echo "::error::a versão anterior também não respondeu"
  exit 1
}

# ---------- arquivos da versão nova ----------
mkdir -p "$D"/relay/app/{deploy,frontend/web} "$D"/relay/dados "$D"/livekit "$D"/transcricao/{app,dados,modelos/ggml}
rsync -rlt "$SRC/deploy/compose.yaml" "$D/"
rsync -rlt "$SRC/deploy/livekit/livekit.yaml" "$D/livekit/"
rsync -rlt "$SRC"/{Cargo.toml,Cargo.lock} "$D/relay/app/"
rsync -rlt "$SRC"/deploy/Dockerfile{,.dockerignore} "$D/relay/app/deploy/"
rsync -rlt --delete "$SRC"/{api,fluxos,ferramentas,cliente} "$D/relay/app/"
rsync -rlt --delete "$SRC"/frontend/{design,dashboard.html} "$D/relay/app/frontend/"
# avatares/ pode ter arquivos postos à mão na VM (fora do repo): o --delete não os apaga (P = protect), mas o build ainda os atualiza.
rsync -rlt --delete --filter "P avatares/***" "$SRC/frontend/web/dist" "$D/relay/app/frontend/web/"
rsync -rlt --delete --exclude target --exclude README.md "$SRC/transcricao/" "$D/transcricao/app/"
rm -rf "$D/api" "$D/relay/Dockerfile" "$D"/relay/app/*.py

servicos=(relay-api livekit)
if [[ -f $MODELO ]]; then servicos+=(escriba); else
  echo "::warning::sem $MODELO: o escriba não sobe (ver transcricao/README.md)"
fi

# ---------- troca ----------
if era_python; then
  # Esta primeira vez baixa e compila tudo, e disco cheio derrubaria o banco que está no ar.
  livre=$(df --output=avail -BG / "$D" | sed 1d | tr -dc '0-9\n' | sort -n | head -1)
  ((livre >= 10)) || desistir "só há $livre GB livres no disco; o primeiro build precisa de 10"
fi
compose build "${servicos[@]}" || desistir "o build falhou"
if era_python; then
  ARQUIVO=$ANTES/compose.yaml compose rm -sf relay relay-api || voltar "os servidores anteriores não pararam"
  # Com os dois parados, a cópia do banco sai inteira.
  docker run --rm -v "$D/relay:/relay" -w /relay debian:trixie-slim \
    sh -c 'rm -rf antes-do-rust && mkdir antes-do-rust && cp -p dados/relay.sqlite* antes-do-rust/' \
    || voltar "a cópia do banco falhou"
fi
# O servidor em Python gravava como root; este roda como 1000 e não conseguiria mexer no que é de outro dono.
docker run --rm -v "$D/relay/dados:/dados" debian:trixie-slim find /dados ! -user 1000 -exec chown -h 1000:1000 {} + \
  || voltar "não deu para acertar o dono dos dados"
compose up -d "${servicos[@]}" || voltar "o compose falhou"
saudavel || voltar "o relay não respondeu em $SAUDE"

compose ps
docker image prune -f >/dev/null
echo "deploy ok: $(git -C "$SRC" rev-parse --short HEAD)"
