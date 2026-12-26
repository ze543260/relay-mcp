#!/usr/bin/env sh
# Compila o app e instala para o seu usuário, em qualquer distribuição Linux (sem sudo). Rode de novo para atualizar.
# `./instalar.sh --remover` desfaz; a configuração e o login ficam.
set -eu
cd "$(dirname "$0")"
DADOS="${XDG_DATA_HOME:-$HOME/.local/share}"
BIN="$HOME/.local/bin/relay-desktop"
# O nome do .desktop é o que os avisos do sistema usam para achar o ícone e o app.
ATALHO="$DADOS/applications/Relay.desktop"
icone() { echo "$DADOS/icons/hicolor/$1/apps/relay-desktop.png"; }

atualizar_menus() {
  update-desktop-database "$DADOS/applications" 2>/dev/null || true
  gtk-update-icon-cache -qtf "$DADOS/icons/hicolor" 2>/dev/null || true
}

if [ "${1:-}" = "--remover" ]; then
  rm -f "$BIN" "$ATALHO" "$(icone 32x32)" "$(icone 128x128)" "$(icone 256x256)"
  atualizar_menus
  echo "Removido."
  exit
fi

# O mesmo que o CLI do Tauri faz; sem isso o app compila em modo de desenvolvimento.
cargo build --release --locked --features tauri/custom-protocol
install -Dm755 "${CARGO_TARGET_DIR:-target}/release/relay-desktop" "$BIN"
install -Dm644 icons/32x32.png "$(icone 32x32)"
install -Dm644 icons/128x128.png "$(icone 128x128)"
install -Dm644 icons/128x128@2x.png "$(icone 256x256)"
mkdir -p "$DADOS/applications"
cat > "$ATALHO" <<FIM
[Desktop Entry]
Type=Application
Name=Relay
Comment=Conversas e chamadas do relay
Exec=$BIN %u
Icon=relay-desktop
StartupWMClass=relay-desktop
Categories=Network;InstantMessaging;
MimeType=x-scheme-handler/relay;
Terminal=false
FIM
atualizar_menus
echo "Pronto: abra o Relay pelo menu de aplicativos."
