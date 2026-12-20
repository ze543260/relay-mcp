"""Roteador de teste: faz o papel do Caddy da VM, mandando as rotas migradas para o relay-api (Rust) e o resto
para o relay_server.py, os dois no mesmo banco. Usado pela suíte de contrato quando RELAY_API_BIN está definido:

    RELAY_API_BIN=api/target/debug/relay-api python -m unittest discover -s tests/contrato

Respostas sem tamanho (SSE) seguem em tempo real e sem chunked, como o Python serve.
"""
from __future__ import annotations

import http.client
import re
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

# As mesmas rotas do Caddy (README, seção relay-api) e do vite.config.ts.
ROTAS_RS = [
    (None, re.compile(r"/chamadas(/.*)?")),
    (None, re.compile(r"/sessao")),
    (None, re.compile(r"/conta(/.*)?")),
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

SALTO = {"connection", "keep-alive", "transfer-encoding", "te", "trailer", "upgrade", "proxy-connection"}


def vai_para_o_rust(metodo: str, caminho: str) -> bool:
    so = caminho.split("?", 1)[0].rstrip("/") or "/"
    return any((m is None or m == metodo) and r.fullmatch(so) for m, r in ROTAS_RS)


def subir(url_py: str, url_rs: str) -> str:
    py, rs = url_py.split("//", 1)[1], url_rs.split("//", 1)[1]

    class Repasse(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.0"  # fecha ao fim de cada resposta (SSE termina quando o servidor fecha)

        def log_message(self, *_: object) -> None:
            pass

        def _repassar(self) -> None:
            alvo = rs if vai_para_o_rust(self.command, self.path) else py
            host, _, porta = alvo.partition(":")
            tamanho = int(self.headers.get("Content-Length") or 0)
            con = http.client.HTTPConnection(host, int(porta), timeout=600)
            try:
                # Como o Caddy: cabeçalhos primeiro e o corpo em paralelo, para o servidor poder recusar (413)
                # antes de receber tudo.
                con.putrequest(self.command, self.path, skip_host=True, skip_accept_encoding=True)
                con.putheader("Host", alvo)
                for k, v in self.headers.items():
                    if k.lower() not in SALTO | {"host"}:
                        con.putheader(k, v)
                con.endheaders()
                if tamanho:
                    threading.Thread(target=self._copiar_corpo, args=(con, tamanho), daemon=True).start()
                r = con.getresponse()
                self.send_response_only(r.status, r.reason)
                for k, v in r.getheaders():
                    if k.lower() not in SALTO:
                        self.send_header(k, v)
                self.send_header("Connection", "close")
                self.end_headers()
                while True:
                    bloco = r.read1(65536)
                    if not bloco:
                        break
                    self.wfile.write(bloco)
                    self.wfile.flush()
            except (BrokenPipeError, ConnectionResetError, http.client.HTTPException, ValueError, OSError):
                pass
            finally:
                con.close()

        def _copiar_corpo(self, con: http.client.HTTPConnection, tamanho: int) -> None:
            try:
                while tamanho > 0:
                    bloco = self.rfile.read(min(65536, tamanho))
                    if not bloco:
                        return
                    con.sock.sendall(bloco)
                    tamanho -= len(bloco)
            except (OSError, AttributeError):
                pass

        do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = _repassar

    servidor = ThreadingHTTPServer(("127.0.0.1", 0), Repasse)
    servidor.daemon_threads = True
    threading.Thread(target=servidor.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{servidor.server_address[1]}"
