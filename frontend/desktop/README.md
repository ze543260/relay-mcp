# Relay no computador

App em [Tauri](https://tauri.app): o web do seu servidor numa janela própria, com bandeja, avisos do sistema e links `relay://`. Sem Chromium embutido: usa o webview do sistema.

Na primeira abertura ele pede o endereço do servidor e confere que é um relay. A tela vem sempre do servidor, então o app não precisa ser atualizado a cada mudança do web. **Trocar de servidor** fica no menu da bandeja.

## Instalar no Linux

```bash
frontend/desktop/instalar.sh             # compila e instala em ~/.local, sem sudo
frontend/desktop/instalar.sh --remover
```

Para compilar: Rust, `webkit2gtk-4.1`, `libayatana-appindicator`, `libpulse`, `libjpeg-turbo` (com o TurboJPEG) e `clang`. Em Debian e Ubuntu, os pacotes estão no workflow `desktop.yml`.

Pacotes (`.deb`, `.rpm`, AppImage): `npx @tauri-apps/cli@2 build` nesta pasta. Windows e macOS saem do workflow **Desktop**, que roda à mão.

## Chamadas

| Sistema | Quem faz a chamada |
|---|---|
| Linux | O próprio app, em Rust (`src/chamada/`), com o SDK do LiveKit. O WebKitGTK das distribuições vem sem WebRTC. |
| Windows e macOS | O webview, com o mesmo código do web. |

No Linux:

- **Microfone e som** pelo PulseAudio ou PipeWire. O eco fica com o WebRTC; a supressão de ruído e o nivelamento são os mesmos do web (`frontend/voz`).
- **Tela** pelo portal do sistema: no Wayland é ele que abre o seletor de tela ou janela. No X11 vai a tela principal.
- **Som do computador**, na setinha do botão de tela: manda o que os outros programas tocam, sem a voz de quem está na chamada.
- **Câmera** pelo V4L2.
- Os vídeos chegam à página quadro a quadro, no tamanho em que aparecem.

O servidor precisa ser desta versão ou mais novo: é o web dele que sabe conversar com o app, e o CSP dele que permite.

## Atalhos de teclado

No Wayland um app não registra atalho global; quem faz isso é o ambiente. O app aberto obedece a:

```bash
relay-desktop --microfone          # abre e fecha o microfone
relay-desktop --sair-da-chamada
```

No Hyprland: `bind = SUPER, M, exec, relay-desktop --microfone` (ou, na configuração em Lua, `hl.bind("SUPER + M", hl.dsp.exec_cmd("relay-desktop --microfone"))`).

## Como é por dentro

- `tela/`: a tela de conexão, a única que mora no app. `preparar.sh` copia os tokens e o ícone do web.
- `src/ponte.js`: roda antes de cada página e cria `window.relayDesktop`, por onde o web descobre o app (`frontend/web/src/shared/lib/desktop.ts`).
- `src/servidor.rs`: só a origem do servidor escolhido pode chamar o app, e só os comandos da lista. Links para fora abrem no navegador.
- `src/chamada/`: a chamada no Linux. O estado vai para o web no evento `chamada`; os comandos estão em `comandos.rs`.

Fechar a janela esconde na bandeja, e a chamada continua. Se a janela abrir em branco (acontece com algumas placas NVIDIA), rode com `WEBKIT_DISABLE_DMABUF_RENDERER=1`.
