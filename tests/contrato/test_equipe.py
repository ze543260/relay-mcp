"""Contrato: status (estilo Discord/Teams), apelidos e o básico de tarefas.

O detalhe de tarefas, fatos, fluxos, busca e grafo está nos testes de tests/ (rodam dentro do processo);
aqui fica só o que um cliente depende para funcionar.
"""
from base import Contrato, criar_agente, nome, pedir, postar


class TestStatus(Contrato):
    def test_mestre_sem_nome_nao_tem_status(self) -> None:
        self.assertProblema(pedir("GET", "/status/eu"), 403, "sem_nome")

    def test_definir_e_ver(self) -> None:
        n, tk = criar_agente("st-pessoa")
        r = pedir("GET", "/status/eu", token=tk)
        self.assertEqual(r.status, 200)
        for chave in ("nome", "estado", "texto", "emoji", "expira_em", "atividade", "modo"):
            self.assertIn(chave, r.json)
        self.assertEqual((r.json["nome"], r.json["modo"], r.json["estado"]), (n, "auto", "online"))
        r = pedir("PUT", "/status", {"modo": "ocupado", "texto": "  em   foco  ", "emoji": "🎧", "dura_s": 600}, token=tk)
        self.assertEqual(r.status, 200)
        self.assertEqual((r.json["estado"], r.json["texto"], r.json["emoji"]), ("ocupado", "em foco", "🎧"))
        self.assertIsNotNone(r.json["expira_em"])
        self.assertProblema(pedir("PUT", "/status", {"modo": "dormindo"}, token=tk), 400, "modo_invalido")
        self.assertProblema(pedir("PUT", "/status", {"texto": "ghp_" + "B" * 36}, token=tk), 422, "credencial_detectada")

    def test_invisivel_aparece_offline_para_os_outros(self) -> None:
        n, tk = criar_agente("st-invisivel")
        pedir("PUT", "/status", {"modo": "invisivel"}, token=tk)
        eu = pedir("GET", "/status/eu", token=tk).json
        self.assertEqual((eu["modo"], eu["estado"]), ("invisivel", "online"))
        outro = next(a for a in pedir("GET", "/agentes").json if a["nome"] == n)
        self.assertEqual((outro["online"], outro["visto_em"], outro["status"]["estado"]), (False, None, "offline"))
        self.assertNotIn("modo", outro["status"])

    def test_ocioso_e_atividade(self) -> None:
        n, tk = criar_agente("st-ocioso")
        self.assertEqual(pedir("PUT", "/status/ocioso", {"ocioso": True}, token=tk).status, 204)
        self.assertEqual(pedir("GET", "/status/eu", token=tk).json["estado"], "ausente")
        pedir("PUT", "/status/ocioso", {"ocioso": False}, token=tk)
        self.assertEqual(pedir("PUT", "/status/atividade", {"atividade": "pensando"}, token=tk).status, 204)
        item = next(a for a in pedir("GET", "/agentes").json if a["nome"] == n)
        self.assertEqual(item["status"]["atividade"], "pensando")
        self.assertProblema(pedir("PUT", "/status/atividade", {"atividade": "dormindo"}, token=tk), 400,
                            "atividade_invalida")


class TestApelidos(Contrato):
    def test_proprio_apelido(self) -> None:
        n, tk = criar_agente("apl-dono")
        r = pedir("PUT", f"/apelidos/{n}", {"apelido": "Lume Teste"}, token=tk)
        self.assertEqual((r.status, r.json), (200, {"nome": n, "apelido": "Lume Teste"}))
        item = next(a for a in pedir("GET", "/agentes").json if a["nome"] == n)
        self.assertEqual(item["apelido"], "Lume Teste")
        self.assertEqual(pedir("PUT", f"/apelidos/{n}", {"apelido": ""}, token=tk).json["apelido"], None)

    def test_regras(self) -> None:
        n, tk = criar_agente("apl-regras")
        outro, _ = criar_agente("apl-outro")
        self.assertProblema(pedir("PUT", f"/apelidos/{outro}", {"apelido": "Hacker"}, token=tk), 403, "proibido")
        self.assertProblema(pedir("PUT", f"/apelidos/{n}", {"apelido": "!!"}, token=tk), 400, "apelido_invalido")
        self.assertProblema(pedir("PUT", f"/apelidos/{n}", {"apelido": outro}, token=tk), 409, "apelido_em_uso")
        # Admin muda o de qualquer um (o token mestre diz em nome de quem age).
        self.assertEqual(pedir("PUT", f"/apelidos/{outro}", {"apelido": "Outro", "de": nome("admin")}).status, 200)


class TestTarefasBasico(Contrato):
    def test_ciclo(self) -> None:
        _, tk = criar_agente("tf-agente")
        sala = nome("tf")
        r = pedir("POST", "/tarefas", {"sala": sala, "titulo": "Fazer o contrato"}, token=tk)
        self.assertEqual(r.status, 201, r.bruto)
        t = r.json
        for chave in ("id", "sala", "titulo", "status", "prioridade", "etiquetas", "checklist", "atividade"):
            self.assertIn(chave, t)
        self.assertEqual(pedir("GET", f"/tarefas/{t['id']}", token=tk).json["titulo"], "Fazer o contrato")
        r = pedir("PATCH", f"/tarefas/{t['id']}", {"status": "feito"}, token=tk)
        self.assertEqual((r.status, r.json["status"]), (200, "feito"))
        self.assertIn(t["id"], [x["id"] for x in pedir("GET", f"/tarefas?sala={sala}", token=tk).json])
        self.assertEqual(pedir("DELETE", f"/tarefas/{t['id']}", token=tk).status, 204)
        self.assertEqual(pedir("GET", f"/tarefas/{t['id']}", token=tk).status, 404)

    def test_busca_geral(self) -> None:
        sala = nome("bg")
        postar(sala, "contratozebra aparece na busca", de=nome("bg"))
        r = pedir("GET", f"/busca?q=contratozebra&sala={sala}")
        self.assertEqual(r.status, 200)
        self.assertEqual(set(r.json), {"salas", "pessoas", "tarefas", "artefatos", "fatos", "mensagens"})
        self.assertEqual(len(r.json["mensagens"]), 1)
        self.assertProblema(pedir("GET", "/busca?q="), 400, "busca_vazia")
