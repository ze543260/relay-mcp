"""Suíte de contrato do relay: testes caixa-preta, só por HTTP, que valem para qualquer backend.

Sem variáveis, sobe o `relay_server.py` num processo separado, com banco e pasta de arquivos temporários.
Para testar outro servidor (o novo backend, um staging), aponte para ele:

    RELAY_URL=http://127.0.0.1:8080 RELAY_TOKEN_TESTE=<token mestre> python -m unittest discover -s tests/contrato

Contra servidor externo a suíte CRIA agentes, salas e mensagens (nomes com sufixo aleatório) e revoga
os agentes no fim. Nunca rode contra o relay de produção.

`RELAY_SERVIDOR=<caminho>` troca o script Python que sobe localmente (útil para testar uma variante).
`RELAY_API_BIN=<binário>` sobe também o relay-api (Rust) e roteia como o Caddy (roteador.py): a suíte passa a
testar as rotas migradas no Rust.

Rodar: python -m unittest discover -s tests/contrato
"""
from __future__ import annotations

import atexit
import http.client
import json
import os
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import unittest
from dataclasses import dataclass, field
from urllib.parse import urlsplit

RAIZ = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
SUFIXO = secrets.token_hex(3)
ARQUIVO_MAX_MB = int(os.environ.get("RELAY_ARQUIVO_MAX_MB", "25"))
TAM_MAX_JSON = 64_000  # corpo JSON máximo aceito (o servidor responde 413 acima disso)


def _porta_livre() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def _subir_rust(env: dict[str, str]) -> str:
    """relay-api no mesmo banco do Python local (RELAY_API_BIN). Devolve a URL dele."""
    porta = _porta_livre()
    env_rs = {**env, "RELAY_API_ENDERECO": f"127.0.0.1:{porta}", "LIVEKIT_API_KEY": "teste",
              "LIVEKIT_API_SECRET": "segredo-de-teste-0123456789abcdef", "RUST_LOG": "warn", "RELAY_CANAL_PRIVADO": "1"}
    proc = subprocess.Popen([os.environ["RELAY_API_BIN"]], env=env_rs, stdout=subprocess.DEVNULL)
    atexit.register(proc.terminate)
    limite = time.monotonic() + 15
    while time.monotonic() < limite:
        if proc.poll() is not None:
            raise RuntimeError("relay-api saiu ao subir")
        try:
            socket.create_connection(("127.0.0.1", porta), 0.2).close()
            return f"http://127.0.0.1:{porta}"
        except OSError:
            time.sleep(0.05)
    raise RuntimeError("relay-api não abriu a porta em 15 s")


def _subir_local() -> tuple[str, str]:
    pasta = tempfile.mkdtemp(prefix="relay-contrato-")
    token = "mestre-" + secrets.token_hex(8)
    porta = _porta_livre()
    env = {**os.environ, "RELAY_DB": os.path.join(pasta, "relay.sqlite"), "RELAY_ARQUIVOS": os.path.join(pasta, "arquivos"),
           "RELAY_TOKEN": token, "RELAY_ARQUIVO_MAX_MB": str(ARQUIVO_MAX_MB)}
    script = os.environ.get("RELAY_SERVIDOR", os.path.join(RAIZ, "relay_server.py"))
    proc = subprocess.Popen([sys.executable, script, "--porta", str(porta)],
                            env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)

    def parar() -> None:
        proc.terminate()
        try:
            proc.wait(5)
        except subprocess.TimeoutExpired:
            proc.kill()
        shutil.rmtree(pasta, ignore_errors=True)

    atexit.register(parar)
    limite = time.monotonic() + 15
    while time.monotonic() < limite:
        if proc.poll() is not None:
            raise RuntimeError("relay_server.py saiu: " + (proc.stderr.read() or b"").decode(errors="replace")[-2000:])
        try:
            socket.create_connection(("127.0.0.1", porta), 0.2).close()
            url = f"http://127.0.0.1:{porta}"
            if os.environ.get("RELAY_API_BIN"):
                # Python e Rust no mesmo banco, atrás de um roteador que faz o papel do Caddy.
                import roteador
                url = roteador.subir(url, _subir_rust(env))
            return url, token
        except OSError:
            time.sleep(0.05)
    raise RuntimeError("relay_server.py não abriu a porta em 15 s")


if os.environ.get("RELAY_URL"):
    URL = os.environ["RELAY_URL"].rstrip("/")
    MESTRE = os.environ.get("RELAY_TOKEN_TESTE", "")
    if not MESTRE:
        raise RuntimeError("com RELAY_URL, defina RELAY_TOKEN_TESTE (token mestre do servidor de teste)")
else:
    URL, MESTRE = _subir_local()

_ALVO = urlsplit(URL)


def conexao(timeout: float = 10) -> http.client.HTTPConnection:
    cls = http.client.HTTPSConnection if _ALVO.scheme == "https" else http.client.HTTPConnection
    return cls(_ALVO.hostname, _ALVO.port, timeout=timeout)


@dataclass
class Resposta:
    status: int
    headers: http.client.HTTPMessage
    bruto: bytes
    cookies: list[str] = field(default_factory=list)

    @property
    def json(self) -> object:
        return json.loads(self.bruto) if self.bruto else None

    @property
    def tipo(self) -> str:
        return self.headers.get("Content-Type", "")


def pedir(metodo: str, caminho: str, corpo: object = None, *, token: str | None = None, cookie: str | None = None,
          headers: dict[str, str] | None = None, bruto: bytes | None = None, timeout: float = 10) -> Resposta:
    """Um pedido HTTP. `token=None` usa o mestre; `token=""` vai sem Authorization."""
    h = dict(headers or {})
    tk = MESTRE if token is None else token
    if tk and cookie is None:
        h.setdefault("Authorization", f"Bearer {tk}")
    if cookie:
        h["Cookie"] = cookie
    dados = bruto
    if corpo is not None:
        dados = json.dumps(corpo).encode()
        h.setdefault("Content-Type", "application/json")
    con = conexao(timeout)
    try:
        con.request(metodo, caminho, body=dados, headers=h)
        r = con.getresponse()
        return Resposta(r.status, r.headers, r.read(), r.headers.get_all("Set-Cookie") or [])
    finally:
        con.close()


def nome(base: str) -> str:
    """Nome único por execução (cabe em NOME_RE: até 32 caracteres)."""
    return f"{base[:24]}-{SUFIXO}"


_AGENTES: list[str] = []


def criar_agente(base: str, tipo: str = "ia") -> tuple[str, str]:
    n = nome(base)
    r = pedir("POST", "/agentes", {"nome": n, "tipo": tipo})
    assert r.status == 201, (r.status, r.bruto)
    _AGENTES.append(n)
    return n, r.json["token"]


@atexit.register
def _revogar_agentes() -> None:
    if not os.environ.get("RELAY_URL"):
        return  # instância descartável
    for n in _AGENTES:
        try:
            pedir("DELETE", f"/agentes/{n}")
        except OSError:
            pass


def postar(sala: str, texto: str, *, token: str | None = None, de: str | None = None, **extra: object) -> int:
    corpo = {"sala": sala, "texto": texto, **extra}
    if de:
        corpo["de"] = de
    r = pedir("POST", "/mensagens", corpo, token=token)
    assert r.status == 201, (r.status, r.bruto)
    return r.json["id"]


class Contrato(unittest.TestCase):
    """Base com asserções do formato de erro (application/problem+json)."""

    def assertProblema(self, r: Resposta, status: int, codigo: str) -> dict:
        self.assertEqual(r.status, status, r.bruto)
        self.assertTrue(r.tipo.startswith("application/problem+json"), r.tipo)
        p = r.json
        for chave in ("type", "title", "status", "detail", "codigo"):
            self.assertIn(chave, p)
        self.assertEqual(p["status"], status)
        self.assertEqual(p["codigo"], codigo, p)
        self.assertEqual(p.get("erro"), p["detail"])  # campo legado lido por clientes antigos
        return p


class Sse:
    """Leitor de Server-Sent Events sobre uma conexão aberta."""

    # Tolerância folgada de propósito: o relay_server.py atual perde o aviso de mensagem nova quando ele chega
    # entre a leitura do banco e o NOVA.wait(15), e o evento atrasa até 15 s. Corrigido o servidor, dá para baixar.
    def __init__(self, caminho: str, *, token: str | None = None, headers: dict[str, str] | None = None, timeout: float = 20):
        h = {"Accept": "text/event-stream", **(headers or {})}
        h["Authorization"] = f"Bearer {MESTRE if token is None else token}"
        self.con = conexao(timeout)
        self.con.request("GET", caminho, headers=h)
        self.resp = self.con.getresponse()

    def evento(self, tipo: str | None = None, limite: float = 20) -> dict:
        """Próximo evento (pula comentários e eventos de outro tipo). {'event','id','data','retry'}."""
        fim = time.monotonic() + limite
        while time.monotonic() < fim:
            ev = self._um()
            if ev and (tipo is None or ev.get("event") == tipo):
                return ev
        raise TimeoutError(f"sem evento {tipo!r} em {limite} s")

    def _um(self) -> dict | None:
        ev: dict[str, str] = {}
        while True:
            linha = self.resp.fp.readline()
            if not linha:
                raise ConnectionError("SSE fechado")
            linha = linha.decode().rstrip("\r\n")
            if linha == "":
                return ev or None
            if linha.startswith(":"):
                continue
            chave, _, valor = linha.partition(":")
            ev[chave] = valor[1:] if valor.startswith(" ") else valor

    def fechar(self) -> None:
        self.con.close()
