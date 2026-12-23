#!/usr/bin/env bash
# Cópia do banco e dos anexos com o Relay no ar: ./backup.sh [pasta]   (guarda as 14 mais novas)
# No cron, todo dia às 3h:  0 3 * * * /caminho/deploy/self-host/backup.sh /caminho/backups
set -euo pipefail
cd "$(dirname "$0")"
pasta=${1:-./backups}
umask 077
mkdir -p "$pasta"
destino="$pasta/relay-$(date +%Y%m%d-%H%M%S).tar.gz"
trap 'rm -f "$destino.parcial"' EXIT
docker compose exec -T relay-api relay-api backup > "$destino.parcial"
mv "$destino.parcial" "$destino"
echo "$destino"
ls -1t "$pasta"/relay-*.tar.gz | tail -n +15 | xargs -r rm -f --
