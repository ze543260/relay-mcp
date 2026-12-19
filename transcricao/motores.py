"""Motores de transcrição do escriba. Hoje só o whisper.cpp (CPU ARM da VPS, medido em 19/12/2026):

| modelo (q5_1) | 33 s de áudio | tempo real |
|---------------|---------------|------------|
| small         | 20 s          | 0,62×      |
| base          | 6 s           | 0,18×      |

(4 núcleos Ampere, 3,5 CPUs para o container.) O faster-whisper `small` int8 levou 53–61 s: ficou de fora.
"""
from __future__ import annotations

import json
import os
import re
import subprocess
from dataclasses import dataclass
from pathlib import Path


@dataclass
class Segmento:
    inicio: float  # segundos desde o início do arquivo
    fim: float
    texto: str


@dataclass
class Fala:
    nome: str
    inicio: float  # epoch
    fim: float
    texto: str


# Frases que o Whisper "ouve" em ruído/silêncio (vêm das legendas de vídeo do treino). Fala real assim é rara.
ALUCINACOES = re.compile(
    r"^\s*(legendas? (pela comunidade|por) .*|obrigad[oa] por assistir.*|inscreva-se.*|\[?m[úu]sica\]?|"
    r"\(?risos\)?|\.+|tchau\.?|amara\.org.*)\s*$", re.IGNORECASE)


class WhisperCpp:
    def __init__(self, binario: str, modelo: str, vad: str | None, threads: int, idioma: str) -> None:
        self.binario, self.modelo, self.vad, self.threads, self.idioma = binario, modelo, vad, threads, idioma
        nome = Path(modelo).stem.removeprefix("ggml-")
        self.descricao = f"whisper.cpp {nome}"
        if not Path(modelo).exists():
            raise SystemExit(f"modelo não encontrado: {modelo}")

    def transcrever_varios(self, wavs: list[Path], lote: int = 200) -> dict[Path, list[Segmento]]:
        """Um whisper-cli por lote de arquivos (o modelo carrega uma vez); cada um gera `<arquivo>.json` ao lado."""
        saida: dict[Path, list[Segmento]] = {}
        for i in range(0, len(wavs), lote):
            parte = wavs[i:i + lote]
            cmd = [self.binario, "-m", self.modelo, "-l", self.idioma, "-t", str(self.threads), "-oj", "-np",
                   "-mc", "0"]  # -mc 0: sem contexto do trecho anterior (menos repetição e alucinação)
            if self.vad:
                cmd += ["--vad", "-vm", self.vad]
            for w in parte:
                cmd += ["-f", str(w)]
            subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, timeout=6 * 3600)
            for w in parte:
                js = w.with_name(w.name + ".json")
                saida[w] = self._ler(js) if js.exists() else []
        return saida

    @staticmethod
    def _ler(js: Path) -> list[Segmento]:
        dados = json.loads(js.read_text(errors="replace"))
        segs = []
        for s in dados.get("transcription", []):
            texto = " ".join(str(s.get("text", "")).split())
            if not texto or ALUCINACOES.match(texto):
                continue
            o = s.get("offsets") or {}
            segs.append(Segmento(int(o.get("from", 0)) / 1000, int(o.get("to", 0)) / 1000, texto))
        return segs


def motor_do_ambiente() -> WhisperCpp:
    modelos = Path(os.environ.get("ESCRIBA_MODELOS", "/modelos"))
    vad = modelos / os.environ.get("ESCRIBA_VAD", "ggml-silero-v5.1.2.bin")
    return WhisperCpp(
        binario=os.environ.get("ESCRIBA_WHISPER", "whisper-cli"),
        modelo=str(modelos / os.environ.get("ESCRIBA_MODELO", "ggml-small-q5_1.bin")),
        vad=str(vad) if vad.exists() else None,
        threads=int(os.environ.get("ESCRIBA_THREADS", "3")),
        idioma=os.environ.get("ESCRIBA_IDIOMA", "pt"),
    )
