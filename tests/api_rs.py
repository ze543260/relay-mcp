"""Sobe o api/ (Rust) ao lado do servidor de teste do test_fatos, no mesmo banco, e roteia como o Caddy da VM:
as rotas migradas vão para o Rust, o resto para o Python.

O binário vem de RELAY_API_BIN ou de api/target/{debug,release}/relay-api (`cargo build` em api/).
Sem binário, os testes que dependem dele são pulados (o CI compila antes; veja .github/workflows/ci.yml).
"""
from __future__ import annotations

import atexit
import json
import os
import re
import socket
import subprocess
import time
import unittest
import urllib.error
import urllib.request

from test_fatos import URL, pedir as pedir_py

RAIZ = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TOKEN = "admin-de-teste"
# As mesmas rotas que o Caddy (e o vite.config.ts) mandam para o Rust.
ROTAS_RS = [
    (None, re.compile(r"/chamadas(/.*)?")),
    (None, re.compile(r"/pilha(/.*)?")),
    ("GET", re.compile(r"/arquivos")),
    ("GET", re.compile(r"/arquivos/[\w-]+/info")),
    (None, re.compile(r"/espacos(/.*)?")),
    (None, re.compile(r"/canais(/.*)?")),
    (None, re.compile(r"/agentes/[^/]+/escopos")),
    (None, re.compile(r"/salas")),
    (None, re.compile(r"/mensagens(/.*)?")),
    (None, re.compile(r"/digitando")),
    (None, re.compile(r"/leituras")),
]


def _binario() -> str | None:
    candidatos = [os.environ.get("RELAY_API_BIN", "")] + [
        os.path.join(RAIZ, "api", "target", alvo, "relay-api") for alvo in ("debug", "release")]
    return next((c for c in candidatos if c and os.access(c, os.X_OK)), None)


def _subir() -> str | None:
    binario = _binario()
    if not binario:
        return None
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        porta = s.getsockname()[1]
    env = {**os.environ, "RELAY_DB": os.environ["RELAY_DB"], "RELAY_TOKEN": TOKEN, "RELAY_API_ENDERECO": f"127.0.0.1:{porta}",
           "RELAY_PY_URL": URL, "LIVEKIT_API_KEY": "teste", "LIVEKIT_API_SECRET": "segredo-de-teste-0123456789abcdef",
           "RUST_LOG": "warn", "RELAY_CANAL_PRIVADO": "1"}
    proc = subprocess.Popen([binario], env=env, stdout=subprocess.DEVNULL)
    atexit.register(proc.terminate)
    url = f"http://127.0.0.1:{porta}"
    for _ in range(100):
        try:
            urllib.request.urlopen(url + "/chamadas/saude", timeout=1).close()
            return url
        except OSError:
            time.sleep(0.05)
    proc.terminate()
    raise RuntimeError("relay-api não subiu")


URL_RS = _subir()


def exigir_rust() -> None:
    if URL_RS is None:
        raise unittest.SkipTest("relay-api não compilado (cargo build em api/ ou RELAY_API_BIN)")


def vai_para_o_rust(metodo: str, caminho: str) -> bool:
    so_caminho = caminho.split("?", 1)[0]
    return any((m is None or m == metodo) and r.fullmatch(so_caminho) for m, r in ROTAS_RS)


def pedir(metodo: str, caminho: str, corpo: dict | None = None, token: str = TOKEN) -> tuple[int, object]:
    if not vai_para_o_rust(metodo, caminho):
        return pedir_py(metodo, caminho, corpo, token)
    req = urllib.request.Request(
        URL_RS + caminho, method=metodo, data=json.dumps(corpo).encode() if corpo is not None else None,
        headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(req, timeout=10) as r:
            return r.status, json.loads(r.read() or b"null")
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b"null")
