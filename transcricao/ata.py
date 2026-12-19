"""Ata da chamada: junta as falas de todas as faixas por horário e monta o Markdown (só stdlib, testável no CI)."""
from __future__ import annotations

from dataclasses import dataclass, field
from datetime import datetime

from motores import Fala

ARTEFATO_MAX = 180 * 1024   # o relay aceita 200 KB por artefato; folga para o cabeçalho
JUNTAR_S = 2.0              # falas seguidas da mesma pessoa com até 2 s de pausa viram um parágrafo


@dataclass
class Faixa:
    arquivo: str
    identidade: str
    nome: str
    inicio: float  # epoch do primeiro frame


@dataclass
class Registro:
    """O que fica em disco (sessao.json): se o escriba cair, a ata sai no próximo start."""
    sala: str
    inicio: float
    fim: float | None = None
    ligada_por: str = ""
    faixas: list[Faixa] = field(default_factory=list)


def _hora(ts: float) -> str:
    return datetime.fromtimestamp(ts).strftime("%H:%M:%S")


def montar_ata(reg: Registro, falas: list[Fala], modelo: str) -> list[str]:
    """Markdown da ata; uma lista quando passa do tamanho de um artefato (cada parte vira um artefato)."""
    falas = sorted(falas, key=lambda f: f.inicio)
    juntas: list[Fala] = []
    for f in falas:
        ant = juntas[-1] if juntas else None
        if ant and ant.nome == f.nome and f.inicio - ant.fim <= JUNTAR_S:
            juntas[-1] = Fala(ant.nome, ant.inicio, f.fim, f"{ant.texto} {f.texto}")
        else:
            juntas.append(f)
    dia = datetime.fromtimestamp(reg.inicio).strftime("%d/%m/%Y")
    fim = reg.fim or (falas[-1].fim if falas else reg.inicio)
    pessoas = ", ".join(dict.fromkeys(f.nome for f in falas)) or "ninguém falou"
    cabecalho = (f"# Ata da chamada em #{reg.sala}\n\n"
                 f"{dia}, {_hora(reg.inicio)[:5]}–{_hora(fim)[:5]} · Participantes que falaram: {pessoas}\n\n"
                 f"> Transcrição automática ({modelo}, na VPS), ligada por {reg.ligada_por or 'alguém'}. "
                 f"Pode ter erros; confira o que for importante.\n\n")
    linhas = [f"**{_hora(f.inicio)} · {f.nome}:** {f.texto.strip()}\n" for f in juntas if f.texto.strip()]
    if not linhas:
        return [cabecalho + "_Nenhuma fala reconhecida._\n"]
    partes, atual = [], cabecalho
    for l in linhas:
        if len((atual + l).encode()) > ARTEFATO_MAX:
            partes.append(atual)
            atual = cabecalho.replace("# Ata", f"# Ata (parte {len(partes) + 1})", 1)
        atual += "\n" + l
    partes.append(atual)
    return partes
