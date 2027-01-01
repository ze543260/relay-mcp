# Escriba: transcrição das chamadas

Serviço `escriba` do compose. Entra na chamada do LiveKit quando alguém liga a transcrição, grava a fala de cada
pessoa e, ao fim, publica a ata na sala do relay. Tudo roda na VPS, a menos que se configure uma [GPU](#gpu-opcional).

## Fluxo

1. Na chamada, alguém clica em **Transcrever** e confirma. O front chama `POST /chamadas/<sala>/transcricao`
   (`{"ligar": true, "de": "nome"}`) no relay-api.
2. O relay-api confere se quem pediu está na chamada, grava `{"transcricao": {"por", "desde"}}` nos metadados da
   sala do LiveKit (a faixa "Transcrevendo" aparece para todos), chama `POST /entrar` do escriba e avisa na sala.
   Se o escriba não responde, desfaz e devolve `503 transcricao_indisponivel`.
3. O escriba entra como o participante **Transcrição** (não publica nada e só recebe os microfones) e corta o áudio
   de cada pessoa em trechos de fala (16 kHz mono, pela energia do sinal; uma pausa de 0,8 s fecha o trecho). Cada
   trecho guarda o horário em que começou, então a ata intercala as pessoas na ordem real.
4. Sai quando os metadados perdem a transcrição (alguém clicou em **Parar transcrição**), quando só ele sobra ou
   quando a sala acaba.
5. Na fila (uma chamada por vez), transcreve todos os trechos na GPU, se houver uma, ou com um `whisper-cli`, monta a ata
   (`**HH:MM:SS · Nome:** texto`, falas seguidas da mesma pessoa juntas), publica como artefato markdown da sala
   ("Ata da chamada dd/mm HH:MM", em partes se passar de 180 KB) e **apaga o áudio**. Se falhar, avisa na sala.

Cada chamada tem uma pasta em `ESCRIBA_DADOS`: os trechos em WAV e o `sessao.json`, atualizado a cada trecho. Ao parar,
o serviço grava a fala em andamento e sai da chamada; as pastas que ficaram voltam para a fila quando ele sobe, e a ata
sai com o que foi gravado até ali (ele não volta para a chamada). Numa queda, perde-se só a fala que estava aberta.

## Desempenho (VPS ARM, 3 CPUs para o container)

| modelo (q5_1) | 33 s de áudio | tempo real |
|---------------|---------------|------------|
| small         | 20 s          | 0,62×      |
| base          | 6 s           | 0,18×      |

O padrão é `small` (erra menos em português). Como só os trechos com fala vão para o Whisper, o tempo real costuma
ser menor que o da tabela.

## GPU (opcional)

Com `ESCRIBA_GPU_URL`, os trechos de chamadas com um minuto de fala ou mais vão para uma fila de tarefas na mesma máquina, que
os transcreve numa GPU com um modelo maior e devolve também um resumo (decisões e pendências por pessoa) para o topo da ata. Se
a fila falhar, não responder ou passar de `ESCRIBA_GPU_ESPERA_MIN`, a ata sai do `whisper-cli`, sem resumo. A ata diz qual
modelo foi usado e onde.

Na nossa VM, a fila usa uma T4 do Google Colab. As variáveis ficam em `/srv/vm/transcricao/gpu.env`, lido pelo escriba e pelo
relay-api; sem o arquivo, nada sai da VM:

```bash
ESCRIBA_GPU_URL=http://127.0.0.1:8795
ESCRIBA_GPU_TOKEN=...
ESCRIBA_GLOSSARIO=Relay,LiveKit,pull request
RELAY_TRANSCRICAO_EXTERNA=Google Colab
```

`RELAY_TRANSCRICAO_EXTERNA` é o que avisa as pessoas, antes de ligar e durante a chamada, de que o áudio sai do servidor. Com a URL e
sem ele, o escriba não sobe.

A fila é qualquer serviço que atenda, com `Authorization: Bearer`:

| pedido | |
|--------|-|
| `POST /tarefas` | `{"tipo": "chamada", "parametros": {"idioma", "resumir", "glossario": [], "faixas": [{"arquivo", "nome", "inicio"}]}}` → `{"id"}` |
| `PUT /tarefas/<id>/<arquivo>` | um WAV por faixa |
| `POST /tarefas/<id>/iniciar` | |
| `GET /tarefas/<id>` | `{"estado"}`; em `falhou`, com `erro`; em `pronta`, com `resultado`: `{"modelo", "segmentos": [[{"inicio", "fim", "texto"}]], "resumo", "modelo_resumo", "erro_resumo"}` |
| `DELETE /tarefas/<id>` | sempre no fim, dando certo ou não |

## Instalar o modelo

O serviço só sobe se o modelo existir: `deploy/vm.sh` liga o `escriba` quando acha
`/srv/vm/transcricao/modelos/ggml/ggml-small-q5_1.bin`. O Hugging Face limita downloads vindos da VPS, então baixe
no PC e copie:

```bash
curl -L -o ggml-small-q5_1.bin https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small-q5_1.bin
curl -L -o ggml-silero-v5.1.2.bin https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v5.1.2.bin
rsync -a ggml-*.bin oracle-ts:/srv/vm/transcricao/modelos/ggml/
```

O VAD (silero) é opcional; sem ele o Whisper alucina mais em trechos com ruído.

## Variáveis

| variável | padrão | |
|----------|--------|-|
| `LIVEKIT_URL` | `ws://127.0.0.1:7880` | |
| `LIVEKIT_API_KEY`, `LIVEKIT_API_SECRET` | | de `/srv/vm/livekit/livekit.env` |
| `RELAY_URL` | `http://127.0.0.1:8791` | onde publicar a ata |
| `RELAY_TOKEN` | | token do relay para publicar; também protege `/entrar` |
| `ESCRIBA_ENDERECO` | `127.0.0.1:8794` | só local; o relay-api usa `RELAY_ESCRIBA_URL`. A 8792 da VPS é do túnel `tunel-sala-vps` |
| `ESCRIBA_DADOS` | `/dados` | áudio enquanto a ata não sai |
| `ESCRIBA_MODELOS`, `ESCRIBA_MODELO` | `/modelos`, `ggml-small-q5_1.bin` | |
| `ESCRIBA_VAD` | `ggml-silero-v5.1.2.bin` | ignorado se o arquivo não existir |
| `ESCRIBA_THREADS`, `ESCRIBA_IDIOMA` | `3`, `pt` | |
| `ESCRIBA_LIMIAR` | `300` | energia (RMS int16) que conta como voz |
| `ESCRIBA_WHISPER` | `whisper-cli` | o executável do whisper.cpp |
| `ESCRIBA_GPU_URL`, `ESCRIBA_GPU_TOKEN` | | a fila de GPU; sem a URL, só o `whisper-cli` |
| `ESCRIBA_GPU_ESPERA_MIN` | `45` | quanto esperar pela GPU antes de usar o `whisper-cli` |
| `ESCRIBA_GLOSSARIO` | | nomes e termos do time, separados por vírgula, para a GPU acertar a grafia |
| `ESCRIBA_CONCORRENCIA`, `ESCRIBA_FILA_MAX` | `1`, `8` | concorrência (1–2) e limite da fila do `POST /transcrever` |
| `ESCRIBA_AUDIO_MAX_S`, `ESCRIBA_FFMPEG` | `180`, `ffmpeg` | duração máxima (segundos) e binário de conversão do `POST /transcrever` |
| `RUST_LOG` | `relay_escriba=info,livekit=warn,livekit_signaling=error` | acrescente `libwebrtc=warn` para ver o log do WebRTC (centenas de linhas por chamada) |
| `TZ` | | fuso dos horários da ata |

## Privacidade

- Ligar exige confirmação; a faixa e o participante "Transcrição" ficam visíveis para todos, e qualquer um para.
- O relay registra na sala quem ligou e quem parou.
- Só grava enquanto está ligado. O áudio é apagado depois da ata; a ata fica na sala como qualquer artefato.
- Sem GPU, o áudio não sai da VPS. Com ela, vai para onde `RELAY_TRANSCRICAO_EXTERNA` diz, e a confirmação, a faixa da chamada e o
  aviso na sala contam isso a todos.
- Avise quem é de fora antes de ligar.

## Compilar e testar

É um crate próprio, fora do workspace da raiz, porque o SDK do LiveKit traz o WebRTC inteiro e só a imagem deste serviço
precisa dele. Fora do Docker, instale clang 21 ou mais novo (`CXX=clang++-22`, se o `clang++` do sistema for antigo),
`pkg-config` e os cabeçalhos do GLib; a primeira compilação leva minutos.

```bash
cd transcricao && cargo test
```

Os testes cobrem o corte das falas, a montagem da ata e a leitura da saída do `whisper-cli`. A gravação só se testa numa
chamada: um `livekit-server --dev`, alguém publicando o microfone, um servidor qualquer no lugar do relay e
`ESCRIBA_WHISPER` apontando para um script que grava `<áudio>.wav.json`.
