"""Fase 0, PR 4: o SSE do Rust avisa o que o Python escreve (o vigia de PRAGMA data_version).

Sobe o binário via api_rs. Sem binário, pula.
"""
import http.client
import json
import time
import unittest
from urllib.parse import urlsplit

import api_rs
from api_rs import exigir_rust, pedir


class TestVigia(unittest.TestCase):
    def setUp(self) -> None:
        exigir_rust()

    def _sse(self, sala: str) -> http.client.HTTPResponse:
        alvo = urlsplit(api_rs.URL_RS)
        con = http.client.HTTPConnection(alvo.hostname, alvo.port, timeout=10)
        con.request("GET", f"/mensagens/stream?sala={sala}", headers={"Authorization": f"Bearer {api_rs.TOKEN}"})
        r = con.getresponse()
        self.addCleanup(con.close)
        self.assertEqual(r.status, 200)
        return r

    def _proximo(self, r: http.client.HTTPResponse, tipo: str, limite: float = 5) -> dict:
        fim = time.monotonic() + limite
        ev: dict[str, str] = {}
        while time.monotonic() < fim:
            linha = r.readline().decode().rstrip("\r\n")  # http.client já tira o chunked
            if linha == "":
                if ev.get("event") == tipo:
                    return ev
                ev = {}
            elif not linha.startswith(":"):
                k, _, v = linha.partition(":")
                ev[k] = v[1:] if v.startswith(" ") else v
        raise TimeoutError(tipo)

    def test_tarefa_criada_no_python_chega_no_sse_do_rust(self) -> None:
        r = self._sse("tr-vigia")
        inicio = time.monotonic()
        status, t = pedir("POST", "/tarefas", {"sala": "tr-vigia", "de": "ana", "titulo": "do Python"})
        self.assertEqual(status, 201, t)
        ev = self._proximo(r, "tarefa")
        self.assertEqual(json.loads(ev["data"])["id"], t["id"])
        self.assertLess(time.monotonic() - inicio, 2.0)


if __name__ == "__main__":
    unittest.main()
