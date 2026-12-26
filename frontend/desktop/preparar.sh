#!/usr/bin/env sh
# Copia do web o que a tela de conexão usa e gera os ícones do app. Rode depois de mudar os tokens ou o ícone.
# Precisa de rsvg-convert (librsvg), magick (ImageMagick) e npx.
set -eu
cd "$(dirname "$0")"
WEB=../web
cp "$WEB/src/styles/tokens.css" "$WEB/public/icone.svg" tela/
rsvg-convert -w 1024 -h 1024 tela/icone.svg -o icons/origem.png
npx --yes @tauri-apps/cli@2 icon icons/origem.png -o icons >/dev/null
rm -rf icons/android icons/ios icons/origem.png icons/Square*.png icons/StoreLogo.png icons/64x64.png
# Bandeja: o mesmo ícone, e com o ponto de mensagem nova.
rsvg-convert -w 64 -h 64 tela/icone.svg -o icons/bandeja.png
magick icons/bandeja.png -fill '#FFFFFF' -draw 'circle 49,15 49,1' -fill '#C03B31' -draw 'circle 49,15 49,4' PNG32:icons/bandeja-novas.png
