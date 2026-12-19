#!/usr/bin/env python3
"""Escriba: transcreve as chamadas do relay quando alguém liga a transcrição.

Fluxo (plano aprovado pelo José em 19/12/2026):
- O relay-api põe `{"transcricao": {...}}` nos metadados da sala do LiveKit (a faixa "transcrevendo" aparece para
  todos) e chama `POST /entrar` aqui.
- O escriba entra na chamada como o participante visível "Transcrição", corta o microfone de cada pessoa em trechos
  de fala (WAV 16 kHz mono, cada um com o horário de início), e só enquanto os metadados disserem que está ligada.
- Sai quando a transcrição é desligada, quando só ele sobra ou quando a sala acaba. Aí roda o Whisper nos trechos (um
  processo só), ordena as falas por horário, publica a ata como artefato na sala e apaga o áudio.

Tudo roda na VPS (sem GPU). Motor e modelo por ambiente; ver transcricao/README.md.
Serviço HTTP só em 127.0.0.1 (o relay-api chama com o RELAY_TOKEN).
"""
from __future__ import annotations

import asyncio
import hmac
import json
import logging
import os
import re
import shutil
import time
import urllib.request
import uuid
import wave
from dataclasses import asdict
from collections.abc import Callable
from datetime import datetime
from pathlib import Path

import numpy as np
from aiohttp import web
from livekit import api as lkapi
from livekit import rtc

from ata import Faixa, Registro, montar_ata
from motores import Fala, motor_do_ambiente

log = logging.getLogger("escriba")

LIVEKIT_URL = os.environ.get("LIVEKIT_URL", "ws://127.0.0.1:7880")
LIVEKIT_CHAVE = os.environ.get("LIVEKIT_API_KEY", "")
LIVEKIT_SEGREDO = os.environ.get("LIVEKIT_API_SECRET", "")
RELAY_URL = os.environ.get("RELAY_PY_URL", "http://127.0.0.1:8790").rstrip("/")
RELAY_TOKEN = os.environ.get("RELAY_TOKEN", "")
DADOS = Path(os.environ.get("ESCRIBA_DADOS", "/dados"))
ENDERECO = os.environ.get("ESCRIBA_ENDERECO", "127.0.0.1:8792")
IDENTIDADE = "transcricao"
NOME = "Transcrição"
TAXA = 16_000
LIMIAR = float(os.environ.get("ESCRIBA_LIMIAR", "300"))  # RMS (int16) acima disto = voz
PAUSA_S = 0.8        # silêncio que fecha um trecho
PRE_S = 0.3          # áudio antes da voz que entra no trecho (começo da primeira sílaba)
TRECHO_MAX_S = 28.0  # o Whisper trabalha em janelas de 30 s
VOZ_MIN_S = 0.25
SALA_RE = re.compile(r"^[\w.-]{1,64}$")


# --- gravação ---------------------------------------------------------------

class Cortador:
    """Corta o microfone de uma pessoa em trechos de fala (pela energia do sinal), cada um num WAV com o horário
    de início. Assim a ata intercala as falas na ordem real, e um trecho nunca junta frases ditas com outras
    pessoas falando no meio. O navegador já manda o áudio com supressão de ruído, então silêncio é quase zero."""

    def __init__(self, pasta: Path, prefixo: str, ao_fechar: Callable[[str, float], None]) -> None:
        self.pasta, self.prefixo, self.ao_fechar = pasta, prefixo, ao_fechar
        self._wav: wave.Wave_write | None = None
        self._arquivo = ""
        self._inicio = 0.0
        self._dur = self._voz = self._silencio = 0.0
        self._ultimo = 0.0
        self._pre: list[np.ndarray] = []
        self._n = 0

    def escrever(self, pcm: np.ndarray, agora: float) -> None:
        """`agora` = epoch do fim deste pedaço de áudio."""
        dur = len(pcm) / TAXA
        if self._wav and agora - self._ultimo > PAUSA_S + dur:  # microfone fechado no meio: não emenda
            self.fechar()
        self._ultimo = agora
        voz = float(np.sqrt(np.mean(pcm.astype(np.float32) ** 2))) > LIMIAR if len(pcm) else False
        if self._wav is None:
            self._pre.append(pcm)
            while sum(len(x) for x in self._pre) / TAXA > PRE_S:
                self._pre.pop(0)
            if not voz:
                return
            antes = np.concatenate(self._pre)
            self._pre = []
            self._arquivo = f"{self.prefixo}-{self._n:05d}.wav"
            self._n += 1
            self._wav = wave.open(str(self.pasta / self._arquivo), "wb")
            self._wav.setnchannels(1)
            self._wav.setsampwidth(2)
            self._wav.setframerate(TAXA)
            self._inicio = agora - len(antes) / TAXA
            self._dur, self._voz, self._silencio = len(antes) / TAXA, dur, 0.0
            self._wav.writeframes(antes.tobytes())
            return
        self._wav.writeframes(pcm.tobytes())
        self._dur += dur
        if voz:
            self._voz += dur
            self._silencio = 0.0
        else:
            self._silencio += dur
        if self._silencio >= PAUSA_S or self._dur >= TRECHO_MAX_S:
            self.fechar()

    def fechar(self) -> None:
        if self._wav is None:
            return
        self._wav.close()
        self._wav = None
        if self._voz >= VOZ_MIN_S:
            self.ao_fechar(self._arquivo, self._inicio)
        else:  # estalo, tosse, clique: não vale a pena transcrever
            (self.pasta / self._arquivo).unlink(missing_ok=True)


class Sessao:
    def __init__(self, sala: str) -> None:
        self.sala = sala
        self.pasta = DADOS / f"{sala}-{int(time.time())}-{uuid.uuid4().hex[:6]}"
        self.pasta.mkdir(parents=True)
        self.room = rtc.Room()
        self.registro = Registro(sala=sala, inicio=time.time())
        self.cortadores: list[Cortador] = []
        self.tarefas: set[asyncio.Task] = set()
        self.fim = asyncio.Event()

    def _salvar(self) -> None:
        tmp = self.pasta / "sessao.json.tmp"
        tmp.write_text(json.dumps(asdict(self.registro), ensure_ascii=False))
        tmp.replace(self.pasta / "sessao.json")

    @staticmethod
    def _ligada(metadados: str) -> dict | None:
        try:
            return (json.loads(metadados or "{}") or {}).get("transcricao")
        except ValueError:
            return None

    def _so_eu(self) -> bool:
        return not any(p.identity != IDENTIDADE for p in self.room.remote_participants.values())

    async def rodar(self) -> None:
        token = (lkapi.AccessToken(LIVEKIT_CHAVE, LIVEKIT_SEGREDO).with_identity(IDENTIDADE).with_name(NOME)
                 .with_grants(lkapi.VideoGrants(room_join=True, room=self.sala, can_subscribe=True,
                                                can_publish=False, can_publish_data=True))
                 .to_jwt())

        @self.room.on("track_subscribed")
        def _faixa(track: rtc.Track, pub: rtc.RemoteTrackPublication, p: rtc.RemoteParticipant) -> None:
            if track.kind == rtc.TrackKind.KIND_AUDIO and pub.source == rtc.TrackSource.SOURCE_MICROPHONE:
                t = asyncio.create_task(self._gravar(track, p))
                self.tarefas.add(t)
                t.add_done_callback(self.tarefas.discard)

        @self.room.on("room_metadata_changed")
        def _meta(_antes: str, depois: str) -> None:
            if not self._ligada(depois):
                log.info("%s: transcrição desligada", self.sala)
                self.fim.set()

        @self.room.on("participant_disconnected")
        def _saiu(_p: rtc.RemoteParticipant) -> None:
            if self._so_eu():
                log.info("%s: só sobrou o escriba", self.sala)
                self.fim.set()

        @self.room.on("disconnected")
        def _caiu(*_: object) -> None:
            self.fim.set()

        await self.room.connect(LIVEKIT_URL, token, rtc.RoomOptions(auto_subscribe=True))
        ligada = self._ligada(self.room.metadata)
        if not ligada or self._so_eu():
            log.info("%s: entrou mas a transcrição não está ligada (ou a chamada acabou)", self.sala)
            await self.room.disconnect()
            shutil.rmtree(self.pasta, ignore_errors=True)
            return
        self.registro.ligada_por = str(ligada.get("por") or "")
        self._salvar()
        log.info("%s: gravando (ligada por %s)", self.sala, self.registro.ligada_por)
        await self.fim.wait()
        await self.room.disconnect()
        for t in list(self.tarefas):
            t.cancel()
        await asyncio.gather(*self.tarefas, return_exceptions=True)
        for c in self.cortadores:
            c.fechar()
        self.registro.fim = time.time()
        self._salvar()
        FILA.put_nowait(self.pasta)

    async def _gravar(self, track: rtc.Track, p: rtc.RemoteParticipant) -> None:
        nome = p.name or p.identity

        def fechou(arquivo: str, inicio: float) -> None:
            self.registro.faixas.append(Faixa(arquivo=arquivo, identidade=p.identity, nome=nome, inicio=inicio))
            self._salvar()

        prefixo = f"{len(self.cortadores):02d}-{re.sub(r'[^\w.-]', '_', p.identity)}"
        cortador = Cortador(self.pasta, prefixo, fechou)
        self.cortadores.append(cortador)
        stream = rtc.AudioStream(track, sample_rate=TAXA, num_channels=1)
        try:
            async for ev in stream:
                if self.fim.is_set():
                    break
                cortador.escrever(np.frombuffer(ev.frame.data, dtype=np.int16), time.time())
        finally:
            cortador.fechar()
            await stream.aclose()


# --- ata ---------------------------------------------------------------------

def _relay(metodo: str, caminho: str, corpo: dict) -> dict:
    req = urllib.request.Request(RELAY_URL + caminho, method=metodo, data=json.dumps(corpo).encode(),
                                 headers={"Authorization": f"Bearer {RELAY_TOKEN}", "Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=30) as r:
        return json.loads(r.read() or b"{}")


def processar(pasta: Path, motor) -> None:  # noqa: ANN001 — Motor de motores.py
    """Transcreve as faixas da sessão, publica a ata e apaga o áudio. Roda numa thread (CPU)."""
    reg_json = json.loads((pasta / "sessao.json").read_text())
    reg = Registro(**{**reg_json, "faixas": [Faixa(**f) for f in reg_json.get("faixas", [])]})
    t0 = time.time()
    trechos = [(f, pasta / f.arquivo) for f in reg.faixas if (pasta / f.arquivo).exists()]
    resultados = motor.transcrever_varios([c for _, c in trechos])
    falas = [Fala(f.nome, f.inicio + s.inicio, f.inicio + s.fim, s.texto) for f, c in trechos for s in resultados.get(c, [])]
    partes = montar_ata(reg, falas, motor.descricao)
    titulo = f"Ata da chamada {datetime.fromtimestamp(reg.inicio).strftime('%d/%m %H:%M')}"
    for i, conteudo in enumerate(partes):
        _relay("POST", "/artefatos", {"sala": reg.sala, "tipo": "markdown", "conteudo": conteudo, "de": IDENTIDADE,
                                      "titulo": titulo if len(partes) == 1 else f"{titulo} ({i + 1}/{len(partes)})"})
    log.info("%s: ata publicada (%d falas, %d parte(s)) em %.0f s", reg.sala, len(falas), len(partes), time.time() - t0)
    shutil.rmtree(pasta, ignore_errors=True)


FILA: asyncio.Queue[Path] = asyncio.Queue()


async def trabalhar(motor) -> None:  # noqa: ANN001
    """Uma ata por vez: o Whisper usa os núcleos da VM inteiros."""
    while True:
        pasta = await FILA.get()
        try:
            await asyncio.to_thread(processar, pasta, motor)
        except Exception:
            log.exception("falhou ao processar %s; o áudio fica em disco para tentar de novo no próximo start", pasta)
            try:
                sala = json.loads((pasta / "sessao.json").read_text())["sala"]
                _relay("POST", "/mensagens", {"sala": sala, "de": "relay",
                                              "texto": "⚠️ A ata desta chamada falhou ao processar. Vou tentar de novo quando o serviço reiniciar."})
            except Exception:
                log.exception("e também não deu para avisar a sala")


# --- HTTP ----------------------------------------------------------------------

SESSOES: dict[str, asyncio.Task] = {}


async def entrar(req: web.Request) -> web.Response:
    if not hmac.compare_digest(req.headers.get("Authorization", ""), f"Bearer {RELAY_TOKEN}"):
        return web.json_response({"erro": "token"}, status=401)
    sala = str((await req.json()).get("sala", ""))
    if not SALA_RE.match(sala):
        return web.json_response({"erro": "sala"}, status=400)
    if sala in SESSOES and not SESSOES[sala].done():
        return web.json_response({"sala": sala, "ja_estava": True})

    async def rodar() -> None:
        try:
            await Sessao(sala).rodar()
        except Exception:
            log.exception("%s: sessão caiu", sala)
    SESSOES[sala] = asyncio.create_task(rodar())
    return web.json_response({"sala": sala, "ja_estava": False}, status=202)


async def saude(_req: web.Request) -> web.Response:
    return web.json_response({"ok": True, "gravando": sorted(s for s, t in SESSOES.items() if not t.done()),
                              "na_fila": FILA.qsize()})


async def principal() -> None:
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s %(name)s: %(message)s")
    if not (LIVEKIT_CHAVE and LIVEKIT_SEGREDO and RELAY_TOKEN):
        raise SystemExit("defina LIVEKIT_API_KEY, LIVEKIT_API_SECRET e RELAY_TOKEN")
    DADOS.mkdir(parents=True, exist_ok=True)
    motor = motor_do_ambiente()
    log.info("motor: %s", motor.descricao)
    # Sessões que ficaram para trás (o serviço caiu ou reiniciou no meio): fecham e viram ata agora.
    for pasta in sorted(DADOS.iterdir()):
        if (pasta / "sessao.json").exists():
            FILA.put_nowait(pasta)
        elif pasta.is_dir():
            shutil.rmtree(pasta, ignore_errors=True)
    asyncio.create_task(trabalhar(motor))
    app = web.Application(client_max_size=4096)
    app.add_routes([web.post("/entrar", entrar), web.get("/saude", saude)])
    host, porta = ENDERECO.rsplit(":", 1)
    runner = web.AppRunner(app)
    await runner.setup()
    await web.TCPSite(runner, host, int(porta)).start()
    log.info("escriba em http://%s", ENDERECO)
    await asyncio.Event().wait()


if __name__ == "__main__":
    asyncio.run(principal())
