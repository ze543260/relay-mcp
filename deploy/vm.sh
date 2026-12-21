#!/usr/bin/env bash
# Deploy do relay na VM, rodado pelo runner self-hosted (.github/workflows/deploy.yml) a partir do checkout.
# Espelha o ~/dev/oracle-vm/deploy.sh, mas local: copia código + web para /srv/vm e sobe o compose.
# Segredos (relay/servidor.env, livekit/livekit.env) e dados (relay/dados) ficam na VM e nunca são tocados.
# Se a checagem de saúde falhar, volta a cópia anterior do código e sobe de novo.
set -euo pipefail
SRC=$(cd "$(dirname "$0")/.." && pwd)
D=${RELAY_VM_DIR:-/srv/vm}
SAUDE=${RELAY_SAUDE_URL:-http://100.112.90.56:8790/}
ANTES=$(mktemp -d)
trap 'rm -rf "$ANTES"' EXIT

for f in "$D/relay/servidor.env" "$D/livekit/livekit.env"; do
  [[ -f $f ]] || { echo "::error::falta $f na VM (crie com o deploy.sh manual uma vez)"; exit 1; }
done

# Cópia de segurança do que está no ar (só código/config, sem dados nem segredos).
mkdir -p "$D/relay/app" "$D/api" "$D/livekit" "$D/transcricao/app" "$D/transcricao/dados" "$D/transcricao/modelos/ggml"
cp -r --preserve=timestamps "$D/compose.yaml" "$D/relay/Dockerfile" "$D/livekit/livekit.yaml" "$ANTES/" 2>/dev/null || true
cp -r --preserve=timestamps "$D/relay/app" "$ANTES/app"
cp -r --preserve=timestamps "$D/transcricao/app" "$ANTES/transcricao"
[[ -d $D/api ]] && cp -r --preserve=timestamps "$D/api" "$ANTES/api"

servicos=(relay)
rsync -rlt "$SRC/deploy/compose.yaml" "$D/"
rsync -rlt "$SRC/deploy/relay/Dockerfile" "$D/relay/"
rsync -rlt "$SRC/deploy/livekit/livekit.yaml" "$D/livekit/"
mkdir -p "$D/relay/app/frontend/web"
rsync -rlt "$SRC/relay_server.py" "$SRC/relay_fluxos.py" "$SRC/relay_jira.py" "$D/relay/app/"
# avatares/ pode ter arquivos postos à mão na VM (fora do repo): o --delete não os apaga (P = protect), mas o build ainda os atualiza.
rsync -rlt --delete --filter "P avatares/" "$SRC/frontend/web/dist" "$D/relay/app/frontend/web/"
# Servido em /relay_mcp.py: é o que o comando de "Meus agentes" baixa.
cp "$SRC/relay_mcp.py" "$D/relay/app/frontend/web/dist/"
if [[ -f $SRC/transcricao/escriba.py ]]; then
  rsync -rlt --delete --exclude __pycache__ --exclude README.md "$SRC/transcricao/" "$D/transcricao/app/"
  [[ -f $D/transcricao/modelos/ggml/ggml-small-q5_1.bin ]] && servicos+=(escriba) \
    || echo "::warning::sem o modelo em $D/transcricao/modelos/ggml: escriba não sobe (ver transcricao/README.md)"
fi
export ESCRIBA_UID=$(id -u) ESCRIBA_GID=$(id -g)
if [[ -d $SRC/api ]]; then
  rsync -rlt --delete --exclude target --exclude dev "$SRC/api/" "$D/api/"
  servicos+=(relay-api livekit)
else
  echo "::warning::sem api/ neste commit: relay-api e LiveKit ficam como estão"
fi

subir() { (cd "$D" && docker compose up -d --build "$@"); }
saudavel() {
  for _ in $(seq 30); do
    curl -fsS -o /dev/null --max-time 3 "$SAUDE" && return 0
    sleep 2
  done
  return 1
}

subir "${servicos[@]}"
if saudavel; then
  (cd "$D" && docker compose ps)
  docker image prune -f >/dev/null
  echo "deploy ok: $(cd "$SRC" && git rev-parse --short HEAD)"
  exit 0
fi

echo "::error::relay não respondeu em $SAUDE; voltando a versão anterior"
rm -rf "$D/relay/app" && cp -r --preserve=timestamps "$ANTES/app" "$D/relay/app"
[[ -d $ANTES/api ]] && { rm -rf "$D/api"; cp -r --preserve=timestamps "$ANTES/api" "$D/api"; }
[[ -d $ANTES/transcricao ]] && { rm -rf "$D/transcricao/app"; cp -r --preserve=timestamps "$ANTES/transcricao" "$D/transcricao/app"; }
[[ -f $ANTES/compose.yaml ]] && cp -r --preserve=timestamps "$ANTES/compose.yaml" "$D/"
[[ -f $ANTES/Dockerfile ]] && cp -r --preserve=timestamps "$ANTES/Dockerfile" "$D/relay/"
[[ -f $ANTES/livekit.yaml ]] && cp -r --preserve=timestamps "$ANTES/livekit.yaml" "$D/livekit/"
subir "${servicos[@]}"
saudavel && echo "rollback ok" || echo "::error::rollback também não respondeu"
exit 1
