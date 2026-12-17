"""Contrato: envio, leitura, histórico, privadas, edição, apagar, limite de envio, espera longa e cursor."""
import threading
import time

from base import Contrato, criar_agente, nome, pedir, postar

CREDENCIAL_FALSA = "ghp_" + "A" * 36  # casa o padrão de token do GitHub; não é credencial real


def ler(sala: str, depois: int = 0, token: str | None = None, **q: str) -> list[dict]:
    extra = "".join(f"&{k}={v}" for k, v in q.items())
    r = pedir("GET", f"/mensagens?sala={sala}&depois={depois}{extra}", token=token)
    assert r.status == 200, (r.status, r.bruto)
    return r.json


class TestEnvio(Contrato):
    def test_postar_e_ler(self) -> None:
        sala = nome("m-basico")
        mid = postar(sala, "olá **mundo**", de=nome("ana"))
        [m] = ler(sala)
        self.assertEqual(m["id"], mid)
        self.assertEqual((m["de"], m["para"], m["texto"]), (nome("ana"), None, "olá **mundo**"))
        self.assertIsInstance(m["criado"], float)
        self.assertRegex(m["criado_em"], r"^\d{4}-\d\d-\d\dT")
        self.assertNotIn("editado", m)

    def test_token_de_agente_define_o_remetente(self) -> None:
        n, tk = criar_agente("m-agente")
        sala = nome("m-de")
        postar(sala, "oi", token=tk, de="outro-nome")  # `de` do corpo é ignorado
        self.assertEqual(ler(sala)[0]["de"], n)

    def test_mestre_precisa_de_remetente(self) -> None:
        r = pedir("POST", "/mensagens", {"sala": nome("m-sem-de"), "texto": "oi"})
        self.assertProblema(r, 400, "nome_invalido")

    def test_validacoes(self) -> None:
        de = nome("val")
        casos = [
            ({"sala": "tem espaço", "texto": "x"}, 400, "sala_invalida"),
            ({"sala": "s" * 65, "texto": "x"}, 400, "sala_invalida"),
            ({"sala": "ok", "texto": "   "}, 400, "texto_vazio"),
            ({"sala": "ok", "texto": f"chave {CREDENCIAL_FALSA}"}, 422, "credencial_detectada"),
            ({"sala": "ok", "texto": "x", "para": "não vale"}, 400, "para_invalido"),
            ({"sala": "ok", "texto": "x", "client_id": "c" * 65}, 400, "client_id_invalido"),
            ({"sala": "ok", "texto": "x", "reply_to": "3"}, 400, "reply_to_invalido"),
            ({"sala": "ok", "texto": "x", "anexos": ["curto"]}, 400, "anexos_invalidos"),
        ]
        for corpo, status, codigo in casos:
            with self.subTest(codigo=codigo):
                self.assertProblema(pedir("POST", "/mensagens", {**corpo, "de": de}), status, codigo)

    def test_client_id_idempotente(self) -> None:
        sala, de = nome("m-idem"), nome("idem")
        primeira = postar(sala, "uma vez", de=de, client_id="abc-123")
        r = pedir("POST", "/mensagens", {"sala": sala, "texto": "uma vez", "de": de, "client_id": "abc-123"})
        self.assertEqual(r.status, 200)
        self.assertEqual(r.json, {"id": primeira, "repetida": True})
        self.assertEqual(len(ler(sala)), 1)
        self.assertEqual(ler(sala)[0]["client_id"], "abc-123")

    def test_resposta(self) -> None:
        sala, de = nome("m-reply"), nome("reply")
        alvo = postar(sala, "pergunta", de=de)
        postar(sala, "resposta", de=de, reply_to=alvo)
        self.assertEqual(ler(sala)[1]["reply_to"], alvo)

    def test_limite_de_envio(self) -> None:
        sala, de = nome("m-limite"), nome("rajada")
        respostas = [pedir("POST", "/mensagens", {"sala": sala, "texto": f"{i}", "de": de}) for i in range(12)]
        bloqueadas = [r for r in respostas if r.status == 429]
        self.assertTrue(bloqueadas, "rajada de 12 não bateu no limite")
        self.assertProblema(bloqueadas[0], 429, "limite_excedido")
        self.assertGreaterEqual(int(bloqueadas[0].headers["Retry-After"]), 1)
        # O limite é por remetente: outro nome continua enviando.
        postar(sala, "outro", de=nome("rajada2"))


class TestPrivadas(Contrato):
    def test_visibilidade(self) -> None:
        a, tk_a = criar_agente("pv-a")
        b, tk_b = criar_agente("pv-b")
        _, tk_c = criar_agente("pv-c")
        sala = nome("m-privada")
        postar(sala, "pública", token=tk_a)
        postar(sala, "só pro b", token=tk_a, para=b)
        self.assertEqual([m["texto"] for m in ler(sala, token=tk_a)], ["pública", "só pro b"])
        self.assertEqual([m["texto"] for m in ler(sala, token=tk_b)], ["pública", "só pro b"])
        self.assertEqual([m["texto"] for m in ler(sala, token=tk_c)], ["pública"])
        self.assertEqual(len(ler(sala, todas="1")), 2)  # admin com todas=1 vê tudo
        self.assertEqual(ler(sala, token=tk_b)[1]["para"], b)


class TestHistorico(Contrato):
    def test_paginacao(self) -> None:
        sala = nome("m-hist")
        ids = [postar(sala, f"n{i}", de=nome(f"h{i}")) for i in range(5)]
        r = pedir("GET", f"/mensagens/historico?sala={sala}&limite=2")
        self.assertEqual(r.status, 200)
        self.assertEqual([m["id"] for m in r.json["mensagens"]], ids[3:])  # mais recentes, em ordem crescente
        self.assertTrue(r.json["tem_mais"])
        r = pedir("GET", f"/mensagens/historico?sala={sala}&limite=10&antes={ids[3]}")
        self.assertEqual([m["id"] for m in r.json["mensagens"]], ids[:3])
        self.assertFalse(r.json["tem_mais"])

    def test_contexto(self) -> None:
        sala = nome("m-ctx")
        ids = [postar(sala, f"c{i}", de=nome(f"c{i}")) for i in range(5)]
        r = pedir("GET", f"/mensagens/{ids[2]}/contexto?n=1")
        self.assertEqual(r.status, 200)
        self.assertEqual((r.json["sala"], r.json["alvo"]), (sala, ids[2]))
        self.assertEqual([m["id"] for m in r.json["mensagens"]], ids[1:4])
        self.assertTrue(r.json["tem_antes"])
        self.assertTrue(r.json["tem_depois"])
        self.assertProblema(pedir("GET", "/mensagens/999999999/contexto"), 404, "mensagem_inexistente")

    def test_salas(self) -> None:
        sala = nome("m-salas")
        mid = postar(sala, "oi", de=nome("salas"))
        item = next(s for s in pedir("GET", "/salas").json if s["sala"] == sala)
        self.assertEqual((item["total"], item["ultimo_id"]), (1, mid))
        self.assertEqual(item["agentes"], [nome("salas")])


class TestEditarApagar(Contrato):
    def test_editar(self) -> None:
        autor, tk = criar_agente("ed-autor")
        _, outro = criar_agente("ed-outro")
        mid = postar(nome("m-edit"), "antes", token=tk)
        self.assertProblema(pedir("PATCH", f"/mensagens/{mid}", {"texto": "x"}, token=outro), 403, "proibido")
        self.assertProblema(pedir("PATCH", f"/mensagens/{mid}", {"texto": " "}, token=tk), 400, "texto_vazio")
        self.assertProblema(pedir("PATCH", f"/mensagens/{mid}", {"texto": CREDENCIAL_FALSA}, token=tk), 422,
                            "credencial_detectada")
        r = pedir("PATCH", f"/mensagens/{mid}", {"texto": "depois"}, token=tk)
        self.assertEqual(r.status, 200)
        self.assertEqual((r.json["id"], r.json["texto"], r.json["de"]), (mid, "depois", autor))
        self.assertIn("editado", r.json)
        self.assertProblema(pedir("PATCH", "/mensagens/999999999", {"texto": "x"}, token=tk), 404, "mensagem_inexistente")

    def test_apagar(self) -> None:
        _, tk = criar_agente("ap-autor")
        _, outro = criar_agente("ap-outro")
        sala = nome("m-apagar")
        mid = postar(sala, "vai sumir", token=tk)
        self.assertProblema(pedir("DELETE", f"/mensagens/{mid}", token=outro), 403, "proibido")
        self.assertEqual(pedir("DELETE", f"/mensagens/{mid}", token=tk).status, 204)
        self.assertEqual(ler(sala), [])
        self.assertProblema(pedir("DELETE", f"/mensagens/{mid}"), 404, "mensagem_inexistente")
        # Admin apaga a de qualquer um.
        mid = postar(sala, "do admin", token=tk)
        self.assertEqual(pedir("DELETE", f"/mensagens/{mid}").status, 204)


class TestEsperaLonga(Contrato):
    def test_acorda_quando_chega_mensagem(self) -> None:
        _, ouvinte = criar_agente("el-ouvinte")
        sala = nome("m-espera")
        base_id = postar(sala, "antes", de=nome("el-falante"))
        resultado: dict = {}

        def esperar() -> None:
            t0 = time.monotonic()
            resultado["r"] = pedir("GET", f"/mensagens?sala={sala}&depois={base_id}&espera=20", token=ouvinte, timeout=30)
            resultado["s"] = time.monotonic() - t0

        t = threading.Thread(target=esperar)
        t.start()
        time.sleep(0.5)
        mid = postar(sala, "chegou", de=nome("el-falante"))
        t.join(25)
        self.assertEqual(resultado["r"].status, 200)
        self.assertEqual([m["id"] for m in resultado["r"].json], [mid])
        self.assertLess(resultado["s"], 10)

    def test_expira_vazia(self) -> None:
        t0 = time.monotonic()
        r = pedir("GET", f"/mensagens?sala={nome('m-vazia')}&depois=0&espera=1")
        self.assertEqual((r.status, r.json), (200, []))
        self.assertGreaterEqual(time.monotonic() - t0, 0.9)

    def test_esperando_ignora_as_proprias(self) -> None:
        _, tk = criar_agente("el-proprias")
        sala = nome("m-proprias")
        postar(sala, "minha", token=tk)
        r = pedir("GET", f"/mensagens?sala={sala}&depois=0&espera=1", token=tk)
        self.assertEqual(r.json, [])
        self.assertEqual(len(ler(sala, token=tk)), 1)  # sem espera, inclui as próprias


class TestCursor(Contrato):
    def test_cursor_no_servidor(self) -> None:
        _, tk = criar_agente("cur-agente")
        sala = nome("m-cursor")
        postar(sala, "velha", de=nome("cur-outro"))
        r = pedir("GET", f"/mensagens?sala={sala}", token=tk)  # 1º acesso começa do fim
        self.assertEqual(r.json, [])
        mid = postar(sala, "nova", de=nome("cur-outro"))
        self.assertEqual([m["id"] for m in pedir("GET", f"/mensagens?sala={sala}", token=tk).json], [mid])
        self.assertEqual(pedir("GET", f"/mensagens?sala={sala}", token=tk).json, [])  # não reentrega


class TestLeituras(Contrato):
    def test_marcar_e_listar(self) -> None:
        n, tk = criar_agente("lei-agente")
        sala = nome("m-leitura")
        mid = postar(sala, "leia", de=nome("lei-outro"))
        self.assertEqual(pedir("POST", "/leituras", {"sala": sala, "ultimo_id": mid + 1000}, token=tk).status, 204)
        item = next(x for x in pedir("GET", f"/leituras?sala={sala}").json if x["nome"] == n)
        self.assertEqual(item["ultimo_id"], mid)  # nunca passa da última mensagem da sala
        self.assertProblema(pedir("POST", "/leituras", {"sala": sala, "ultimo_id": "x"}, token=tk), 400,
                            "ultimo_id_invalido")

    def test_nao_lidas_e_mencoes(self) -> None:
        n, tk = criar_agente("nl-agente")
        sala = nome("m-naolidas")
        pedir("POST", "/leituras", {"sala": sala, "ultimo_id": postar(sala, "base", de=nome("nl-x"))}, token=tk)
        postar(sala, "sem menção", de=nome("nl-x"))
        postar(sala, f"oi @{n}", de=nome("nl-x"))
        item = next(s for s in pedir("GET", "/salas", token=tk).json if s["sala"] == sala)
        self.assertEqual((item["nao_lidas"], item["mencoes"]), (2, 1))
