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
# VACUUM INTO dá uma cópia íntegra mesmo com gente escrevendo; copiar o .sqlite direto, não.
docker compose exec -T relay python - > "$destino.parcial" <<'PY'
import os, sqlite3, sys, tarfile, tempfile
with tempfile.TemporaryDirectory(dir="/dados") as d:
    copia = os.path.join(d, "relay.sqlite")
    con = sqlite3.connect("/dados/relay.sqlite")
    con.execute("VACUUM INTO ?", (copia,))
    con.close()
    with tarfile.open(fileobj=sys.stdout.buffer, mode="w|gz") as t:
        t.add(copia, "relay.sqlite")
        if os.path.isdir("/dados/arquivos"):
            t.add("/dados/arquivos", "arquivos")
PY
mv "$destino.parcial" "$destino"
echo "$destino"
ls -1t "$pasta"/relay-*.tar.gz | tail -n +15 | xargs -r rm -f --
