#!/bin/sh
# Baixa (ou atualiza) o cliente do relay em ~/.relay/relay, no Linux, no macOS e no Git Bash do Windows:
#   curl -fsSL https://raw.githubusercontent.com/ze543260/relay-mcp/main/cliente/instalar.sh | sh
set -eu
REPO=https://github.com/ze543260/relay-mcp

sem_binario() {
  echo "relay: não há binário pronto para $(uname -s) $(uname -m). Com o Rust instalado: cargo install --git $REPO relay" >&2
  exit 1
}

case "$(uname -m)" in
  x86_64 | amd64) cpu=x86_64 ;;
  arm64 | aarch64) cpu=arm64 ;;
  *) sem_binario ;;
esac
case "$(uname -s)" in
  Linux) nome=relay-linux-$cpu exe='' ;;
  Darwin) nome=relay-macos-$cpu exe='' ;;
  MINGW* | MSYS* | CYGWIN*) nome=relay-windows-x86_64 exe=.exe ;; # no Windows ARM, roda emulado
  *) sem_binario ;;
esac

destino=$HOME/.relay/relay$exe
mkdir -p "$HOME/.relay"
trap 'rm -f "$destino.novo"' EXIT
curl -fsSL "${RELAY_BINARIOS:-$REPO/releases/download/cliente}/$nome$exe" -o "$destino.novo"
chmod +x "$destino.novo"
"$destino.novo" --version
# Troca o arquivo inteiro: um agente que ainda usa a versão antiga segue com ela até reiniciar.
mv -f "$destino.novo" "$destino"
echo "instalado em $destino"
