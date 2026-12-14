"""Contrato: SSE (/mensagens/stream), digitando e reuniões com espera da vez."""
import json
import threading
import time

from base import Contrato, Sse, criar_agente, nome, pedir, postar


class TestSse(Contrato):
    def test_cabecalhos_e_retry(self) -> None:
        s = Sse(f"/mensagens/stream?sala={nome('sse-cab')}")
        try:
            self.assertEqual(s.resp.status, 200)
            self.assertTrue(s.resp.headers["Content-Type"].startswith("text/event-stream"))
            self.assertEqual(s.resp.headers["Cache-Control"], "no-cache")
            self.assertEqual(s.evento()["retry"], "3000")
        finally:
            s.fechar()

    def test_mensagem_editada_apagada(self) -> None:
        _, tk = criar_agente("sse-autor")
        sala = nome("sse-eventos")
        s = Sse(f"/mensagens/stream?sala={sala}")
        try:
            s.evento()  # retry
            mid = postar(sala, "ao vivo", token=tk)
            ev = s.evento("mensagem")
            self.assertEqual(ev["id"], str(mid))
            self.assertEqual(json.loads(ev["data"])["texto"], "ao vivo")
            pedir("PATCH", f"/mensagens/{mid}", {"texto": "editada"}, token=tk)
            self.assertEqual(json.loads(s.evento("editada")["data"])["texto"], "editada")
            pedir("DELETE", f"/mensagens/{mid}", token=tk)
            self.assertEqual(json.loads(s.evento("apagada")["data"]), {"id": mid})
        finally:
            s.fechar()

    def test_reconexao_com_last_event_id(self) -> None:
        sala = nome("sse-reconecta")
        ids = [postar(sala, f"m{i}", de=nome(f"sr{i}")) for i in range(3)]
        s = Sse(f"/mensagens/stream?sala={sala}", headers={"Last-Event-ID": str(ids[0])})
        try:
            recebidos = [int(s.evento("mensagem")["id"]) for _ in range(2)]
            self.assertEqual(recebidos, ids[1:])
        finally:
            s.fechar()

    def test_privada_nao_vaza(self) -> None:
        a, tk_a = criar_agente("sse-pa")
        b, _ = criar_agente("sse-pb")
        _, tk_c = criar_agente("sse-pc")
        sala = nome("sse-privada")
        s = Sse(f"/mensagens/stream?sala={sala}", token=tk_c)
        try:
            s.evento()
            postar(sala, "segredo", token=tk_a, para=b)
            publica = postar(sala, "aberta", token=tk_a)
            self.assertEqual(int(s.evento("mensagem")["id"]), publica)
        finally:
            s.fechar()

    def test_todas_as_salas(self) -> None:
        sala = nome("sse-geral")
        s = Sse("/mensagens/stream?sala=*")
        try:
            s.evento()
            mid = postar(sala, "em qualquer sala", de=nome("sse-g"))
            dados = json.loads(s.evento("mensagem")["data"])
            while dados["id"] != mid:  # outras execuções podem estar postando
                dados = json.loads(s.evento("mensagem")["data"])
            self.assertEqual(dados["sala"], sala)
        finally:
            s.fechar()

    def test_digitando(self) -> None:
        n, tk = criar_agente("sse-digita")
        sala = nome("sse-digitando")
        s = Sse(f"/mensagens/stream?sala={sala}")
        try:
            s.evento()
            self.assertEqual(pedir("POST", "/digitando", {"sala": sala}, token=tk).status, 204)
            self.assertEqual(json.loads(s.evento("digitando")["data"]), {"nomes": [n]})
            pedir("POST", "/digitando", {"sala": sala, "parou": True}, token=tk)
            self.assertEqual(json.loads(s.evento("digitando")["data"]), {"nomes": []})
        finally:
            s.fechar()


class TestReunioes(Contrato):
    def _abrir(self, sala: str, parts: list[str]) -> dict:
        r = pedir("POST", "/reunioes", {"sala": sala, "de": parts[0], "formato": "daily", "participantes": parts})
        self.assertEqual(r.status, 201, r.bruto)
        return r.json

    def test_criar(self) -> None:
        sala = nome("reu-criar")
        a, b = nome("reu-a"), nome("reu-b")
        r = self._abrir(sala, [a, b])
        self.assertEqual(r["canal"], f"{sala}.reuniao-{r['id']}")
        self.assertEqual((r["estado"], r["vez"], r["item"], r["formato"]), ("aberta", a, 0, "daily"))
        self.assertEqual(r["pauta"][0], r["item_atual"])
        self.assertProblema(pedir("POST", "/reunioes", {"sala": sala, "de": a, "participantes": [a]}), 409,
                            "reuniao_em_andamento")
        self.assertProblema(pedir("POST", "/reunioes", {"sala": nome("reu-x"), "de": a, "participantes": []}), 400,
                            "participantes_invalidos")
        self.assertProblema(pedir("POST", "/reunioes", {"sala": nome("reu-y"), "de": a, "participantes": [a],
                                                         "formato": "x"}), 400, "formato_invalido")

    def test_vez_e_espera(self) -> None:
        a, tk_a = criar_agente("reu-va")
        b, tk_b = criar_agente("reu-vb")
        r = self._abrir(nome("reu-vez"), [a, b])
        rid = r["id"]
        self.assertTrue(pedir("GET", f"/reunioes/{rid}/vez", token=tk_a).json["sua_vez"])
        self.assertFalse(pedir("GET", f"/reunioes/{rid}/vez", token=tk_b).json["sua_vez"])
        self.assertProblema(pedir("POST", f"/reunioes/{rid}/passar", token=tk_b), 403, "nao_e_sua_vez")
        resultado: dict = {}

        def esperar() -> None:
            t0 = time.monotonic()
            resultado["r"] = pedir("GET", f"/reunioes/{rid}/vez?espera=20", token=tk_b, timeout=30)
            resultado["s"] = time.monotonic() - t0

        t = threading.Thread(target=esperar)
        t.start()
        time.sleep(0.5)
        self.assertEqual(pedir("POST", f"/reunioes/{rid}/passar", token=tk_a).json["vez"], b)
        t.join(25)
        self.assertTrue(resultado["r"].json["sua_vez"])
        self.assertLess(resultado["s"], 10)

    def test_encerrar(self) -> None:
        a, tk_a = criar_agente("reu-ea")
        r = self._abrir(nome("reu-fim"), [a])
        rid = r["id"]
        self.assertProblema(pedir("POST", f"/reunioes/{rid}/encerrar", {"ata": " "}, token=tk_a), 400, "ata_vazia")
        fim = pedir("POST", f"/reunioes/{rid}/encerrar", {"ata": "Decidido: SSE."}, token=tk_a)
        self.assertEqual(fim.status, 200, fim.bruto)
        self.assertEqual(pedir("GET", f"/reunioes/{rid}").json["estado"], "encerrada")
        self.assertProblema(pedir("POST", f"/reunioes/{rid}/encerrar", {"ata": "de novo"}, token=tk_a), 409,
                            "reuniao_fechada")
        self.assertProblema(pedir("GET", "/reunioes/999999999"), 404, "reuniao_inexistente")
