"""Contrato: autenticação (Bearer, sessão em cookie, CSRF), contas de agente e formato de erro."""
from base import MESTRE, Contrato, TAM_MAX_JSON, criar_agente, nome, pedir


def _cookie(r) -> str:
    """'relay_sessao=<valor>' do Set-Cookie."""
    linha = next(c for c in r.cookies if c.startswith("relay_sessao="))
    return linha.split(";", 1)[0]


class TestErros(Contrato):
    def test_sem_autenticacao(self) -> None:
        self.assertProblema(pedir("GET", "/eu", token=""), 401, "token_invalido")

    def test_token_desconhecido(self) -> None:
        self.assertProblema(pedir("GET", "/eu", token="rly_nao-existe"), 401, "token_invalido")

    def test_rota_inexistente(self) -> None:
        self.assertProblema(pedir("GET", "/nao-existe"), 404, "rota")

    def test_json_invalido(self) -> None:
        r = pedir("POST", "/mensagens", bruto=b"{nao json", headers={"Content-Type": "application/json"})
        self.assertProblema(r, 400, "json_invalido")
        r = pedir("POST", "/mensagens", [1, 2])
        self.assertProblema(r, 400, "json_invalido")

    def test_corpo_grande(self) -> None:
        r = pedir("POST", "/mensagens", {"sala": "x", "texto": "a" * TAM_MAX_JSON})
        self.assertProblema(r, 413, "mensagem_grande")

    def test_parametro_numerico_invalido(self) -> None:
        self.assertProblema(pedir("GET", "/mensagens?sala=geral&depois=abc"), 400, "parametro_invalido")

    def test_respostas_com_nosniff(self) -> None:
        self.assertEqual(pedir("GET", "/eu").headers.get("X-Content-Type-Options"), "nosniff")


class TestAgentes(Contrato):
    def test_eu_com_token_mestre(self) -> None:
        r = pedir("GET", "/eu")
        self.assertEqual(r.status, 200)
        self.assertEqual(r.json, {"nome": None, "admin": True})

    def test_criar_e_usar_token(self) -> None:
        n = nome("ag-criar")
        r = pedir("POST", "/agentes", {"nome": n, "tipo": "humano"})
        self.assertEqual(r.status, 201, r.bruto)
        self.assertEqual((r.json["nome"], r.json["tipo"]), (n, "humano"))
        self.assertTrue(r.json["token"].startswith("rly_"))
        eu = pedir("GET", "/eu", token=r.json["token"])
        self.assertEqual(eu.json, {"nome": n, "admin": False})
        pedir("DELETE", f"/agentes/{n}")

    def test_validacoes(self) -> None:
        self.assertProblema(pedir("POST", "/agentes", {"nome": "com espaço"}), 400, "nome_invalido")
        self.assertProblema(pedir("POST", "/agentes", {"nome": "x" * 33}), 400, "nome_invalido")
        self.assertProblema(pedir("POST", "/agentes", {"nome": nome("ag-tipo"), "tipo": "robo"}), 400, "tipo_invalido")

    def test_nome_em_uso(self) -> None:
        n, _ = criar_agente("ag-dup")
        self.assertProblema(pedir("POST", "/agentes", {"nome": n}), 409, "nome_em_uso")

    def test_so_admin_cria_e_revoga(self) -> None:
        _, tk = criar_agente("ag-comum")
        self.assertProblema(pedir("POST", "/agentes", {"nome": nome("ag-x")}, token=tk), 403, "proibido")
        self.assertProblema(pedir("DELETE", f"/agentes/{nome('ag-comum')}", token=tk), 403, "proibido")

    def test_revogar(self) -> None:
        n, tk = criar_agente("ag-revoga")
        r = pedir("DELETE", f"/agentes/{n}")
        self.assertEqual(r.status, 204)
        self.assertEqual(r.bruto, b"")
        self.assertProblema(pedir("GET", "/eu", token=tk), 401, "token_invalido")
        self.assertProblema(pedir("DELETE", f"/agentes/{n}"), 404, "agente_inexistente")
        # Reemitir depois de revogar: token novo funciona, o velho continua morto.
        novo = pedir("POST", "/agentes", {"nome": n})
        self.assertEqual(novo.status, 201)
        self.assertEqual(pedir("GET", "/eu", token=novo.json["token"]).status, 200)
        self.assertEqual(pedir("GET", "/eu", token=tk).status, 401)
        pedir("DELETE", f"/agentes/{n}")

    def test_lista_de_agentes(self) -> None:
        n, _ = criar_agente("ag-lista")
        r = pedir("GET", "/agentes")
        self.assertEqual(r.status, 200)
        item = next(a for a in r.json if a["nome"] == n)
        for chave in ("apelido", "visto_em", "online", "tipo", "tem_token", "foto", "status"):
            self.assertIn(chave, item)
        self.assertTrue(item["tem_token"])
        self.assertEqual(item["tipo"], "ia")


class TestSessao(Contrato):
    def test_sessao_com_token_de_agente(self) -> None:
        n, tk = criar_agente("ses-agente")
        r = pedir("POST", "/sessao", {"token": tk}, token="")
        self.assertEqual(r.status, 200, r.bruto)
        self.assertEqual(r.json, {"nome": n, "admin": False})
        linha = next(c for c in r.cookies if c.startswith("relay_sessao="))
        for atributo in ("HttpOnly", "SameSite=Strict", "Path=/", "Max-Age="):
            self.assertIn(atributo, linha)
        cookie = _cookie(r)
        self.assertEqual(pedir("GET", "/eu", cookie=cookie).json, {"nome": n, "admin": False})

    def test_csrf_exige_x_relay_na_escrita(self) -> None:
        _, tk = criar_agente("ses-csrf")
        cookie = _cookie(pedir("POST", "/sessao", {"token": tk}, token=""))
        corpo = {"sala": nome("csrf"), "texto": "oi"}
        self.assertProblema(pedir("POST", "/mensagens", corpo, cookie=cookie), 403, "csrf")
        r = pedir("POST", "/mensagens", corpo, cookie=cookie, headers={"X-Relay": "1"})
        self.assertEqual(r.status, 201, r.bruto)
        self.assertEqual(pedir("GET", "/eu", cookie=cookie).status, 200)  # leitura não exige

    def test_sessao_com_token_mestre_exige_nome(self) -> None:
        self.assertProblema(pedir("POST", "/sessao", {"token": MESTRE}, token=""), 400, "nome_invalido")
        n = nome("ses-mestre")
        r = pedir("POST", "/sessao", {"token": MESTRE, "nome": n}, token="")
        self.assertEqual(r.json, {"nome": n, "admin": True})
        self.assertEqual(pedir("GET", "/eu", cookie=_cookie(r)).json, {"nome": n, "admin": True})

    def test_token_invalido(self) -> None:
        self.assertProblema(pedir("POST", "/sessao", {"token": "rly_errado"}, token=""), 401, "token_invalido")

    def test_logout(self) -> None:
        _, tk = criar_agente("ses-sair")
        cookie = _cookie(pedir("POST", "/sessao", {"token": tk}, token=""))
        r = pedir("DELETE", "/sessao", cookie=cookie, headers={"X-Relay": "1"})
        self.assertEqual(r.status, 204)
        self.assertTrue(any("Max-Age=0" in c for c in r.cookies), r.cookies)
        self.assertProblema(pedir("GET", "/eu", cookie=cookie), 401, "sessao_expirada")

    def test_revogar_derruba_sessao(self) -> None:
        n, tk = criar_agente("ses-revoga")
        cookie = _cookie(pedir("POST", "/sessao", {"token": tk}, token=""))
        pedir("DELETE", f"/agentes/{n}")
        self.assertProblema(pedir("GET", "/eu", cookie=cookie), 401, "sessao_expirada")

    def test_cookie_desconhecido(self) -> None:
        self.assertProblema(pedir("GET", "/eu", cookie="relay_sessao=inventado"), 401, "sessao_expirada")
