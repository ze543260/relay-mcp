#!/usr/bin/env bash
# Volta um backup: ./restaurar.sh backups/relay-AAAAMMDD-HHMMSS.tar.gz
# Substitui o banco e os anexos atuais; antes disso, guarda uma cópia do que está no ar.
set -euo pipefail
arquivo=$(realpath "${1:?uso: ./restaurar.sh <arquivo.tar.gz>}")
cd "$(dirname "$0")"
tar -tzf "$arquivo" relay.sqlite >/dev/null || { echo "Esse arquivo não é um backup do Relay." >&2; exit 1; }
echo "Cópia do estado atual:"
./backup.sh ./backups/antes-de-restaurar
docker compose stop caddy relay-api
docker compose run --rm -T --no-deps relay-api sh -c '
  set -e
  rm -rf /dados/.novo
  mkdir /dados/.novo && tar -xzf - -C /dados/.novo
  rm -rf /dados/relay.sqlite /dados/relay.sqlite-wal /dados/relay.sqlite-shm /dados/arquivos
  mv /dados/.novo/* /dados/ && rmdir /dados/.novo' < "$arquivo"
docker compose up -d --wait
echo "Restaurado."
