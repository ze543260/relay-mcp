#!/usr/bin/env bash
# Instala (ou atualiza) o Relay com Docker e imprime o link do primeiro admin.
#   ./instalar.sh relay.minhaequipe.com voce@exemplo.com   servidor com domínio (HTTPS automático)
#   ./instalar.sh localhost voce@exemplo.com               teste na própria máquina
#   ./instalar.sh                                          atualiza depois de um git pull
set -euo pipefail
cd "$(dirname "$0")"

command -v docker >/dev/null && docker compose version >/dev/null 2>&1 \
  || { echo "Precisa do Docker com o plugin compose: https://docs.docker.com/engine/install/" >&2; exit 1; }

endereco=${1:-} email=${2:-}
if [[ ! -f .env ]]; then
  [[ -n $endereco && -n $email ]] || { sed -n '3,5s/^# *//p' "$0" >&2; exit 2; }
  endereco=${endereco#http://}; endereco=${endereco#https://}; endereco=${endereco%/}
  porta=${RELAY_PORTA_HTTP:-80}
  if [[ $endereco == localhost ]]; then
    site=:80 url=http://localhost
    [[ $porta == 80 ]] || url=http://localhost:$porta
  else
    site=$endereco url=https://$endereco
  fi
  token=$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')
  umask 077
  sed -e "s|^RELAY_ENDERECO=.*|RELAY_ENDERECO=$site|" \
      -e "s|^RELAY_URL_PUBLICA=.*|RELAY_URL_PUBLICA=$url|" \
      -e "s|^RELAY_TOKEN=.*|RELAY_TOKEN=$token|" .env.exemplo > .env
  [[ -z ${RELAY_PORTA_HTTP:-} ]] || echo "RELAY_PORTA_HTTP=$RELAY_PORTA_HTTP" >> .env
  [[ -z ${RELAY_PORTA_HTTPS:-} ]] || echo "RELAY_PORTA_HTTPS=$RELAY_PORTA_HTTPS" >> .env
  echo "Configuração criada em $(pwd)/.env"
fi

docker compose up -d --build --wait --wait-timeout 180

if [[ -n $email ]]; then
  erros=$(mktemp); trap 'rm -f "$erros"' EXIT
  # O relay-api ainda pode estar migrando o banco na primeira subida.
  for _ in $(seq 15); do
    link=$(docker compose exec -T relay-api relay-api convite-admin "$email" 2>"$erros" | grep '#') && break
    sleep 2
  done
  if [[ -n ${link:-} ]]; then
    printf '\nPronto. Abra este link para criar a conta de admin (vale 7 dias, uma vez só):\n\n  %s\n\n' "$link"
  else
    tail -1 "$erros" >&2; exit 1
  fi
else
  echo "Relay no ar."
fi
