"""Integração com o Jira (só leitura): GET /jira e GET /jira/tickets/<chave>, com o Jira falso em memória."""
import unittest

import relay_jira
from test_fatos import pedir, rs

ISSUE = {"key": "DEV-12", "fields": {
    "summary": "Tela de login quebra no Android", "updated": "2026-12-18T10:00:00.000-0300",
    "status": {"name": "Em andamento", "statusCategory": {"key": "indeterminate"}},
    "issuetype": {"name": "Bug"}, "priority": {"name": "High"}, "assignee": {"displayName": "João"}}}


class JiraFalso:
    def __init__(self) -> None:
        self.chamadas: list[str] = []
        self.falhar = False

    def __call__(self, chave: str) -> dict | None:
        self.chamadas.append(chave)
        if self.falhar:
            raise relay_jira.JiraIndisponivel("Jira respondeu 503")
        return ISSUE if chave == "DEV-12" else None


class TestJira(unittest.TestCase):
    def setUp(self) -> None:
        self.falso = JiraFalso()
        self.antes = rs.JIRA
        rs.JIRA = relay_jira.Jira("exemplo.atlassian.net", "bot@exemplo.com", "x", ["dev", " OPS"], buscar=self.falso)

    def tearDown(self) -> None:
        rs.JIRA = self.antes

    def test_config(self) -> None:
        status, c = pedir("GET", "/jira")
        self.assertEqual(status, 200)
        self.assertEqual(c, {"ligado": True, "projetos": ["DEV", "OPS"], "site": "https://exemplo.atlassian.net"})

    def test_desligado(self) -> None:
        rs.JIRA = None
        self.assertEqual(pedir("GET", "/jira")[1]["ligado"], False)
        status, r = pedir("GET", "/jira/tickets/DEV-12")
        self.assertEqual((status, r["codigo"]), (503, "jira_desligado"))

    def test_ticket_resumido_e_em_cache(self) -> None:
        status, t = pedir("GET", "/jira/tickets/dev-12")  # minúscula vale (sala dev-12)
        self.assertEqual(status, 200)
        self.assertEqual(t, {"chave": "DEV-12", "titulo": "Tela de login quebra no Android", "status": "Em andamento",
                             "categoria": "indeterminate", "tipo": "Bug", "prioridade": "High", "responsavel": "João",
                             "atualizado": "2026-12-18T10:00:00.000-0300", "url": "https://exemplo.atlassian.net/browse/DEV-12"})
        pedir("GET", "/jira/tickets/DEV-12")
        self.assertEqual(self.falso.chamadas, ["DEV-12"])

    def test_inexistente_cacheia_por_pouco_tempo(self) -> None:
        for _ in range(2):
            status, r = pedir("GET", "/jira/tickets/DEV-99")
            self.assertEqual((status, r["codigo"]), (404, "ticket_nao_encontrado"))
        self.assertEqual(self.falso.chamadas, ["DEV-99"])

    def test_chave_fora_dos_projetos_nem_chega_no_jira(self) -> None:
        for chave in ("ABC-1", "DEV-0", "DEV-1%2F..", "DEV", "D-1"):
            status, r = pedir("GET", f"/jira/tickets/{chave}")
            self.assertEqual((status, r["codigo"]), (400, "chave_invalida"), chave)
        self.assertEqual(self.falso.chamadas, [])

    def test_falha_do_jira_vira_502_e_nao_cacheia(self) -> None:
        self.falso.falhar = True
        status, r = pedir("GET", "/jira/tickets/DEV-12")
        self.assertEqual((status, r["codigo"]), (502, "jira_indisponivel"))
        self.falso.falhar = False
        self.assertEqual(pedir("GET", "/jira/tickets/DEV-12")[0], 200)

    def test_abrir_sala_do_ticket_e_idempotente(self) -> None:
        status, r = pedir("POST", "/jira/tickets/dev-12/sala", {})
        self.assertEqual((status, r["sala"], r["criada"], r["ticket"]["chave"]), (201, "dev-12", True, "DEV-12"))
        status, r = pedir("POST", "/jira/tickets/DEV-12/sala", {})
        self.assertEqual((status, r["criada"]), (200, False))
        _, msgs = pedir("GET", "/mensagens?sala=dev-12&todas=1")
        lista = msgs["mensagens"] if isinstance(msgs, dict) else msgs
        self.assertEqual(len(lista), 1)
        self.assertEqual(lista[0]["de"], "relay")
        self.assertIn("[DEV-12](https://exemplo.atlassian.net/browse/DEV-12)", lista[0]["texto"])

    def test_abrir_sala_de_ticket_inexistente_nao_cria_sala(self) -> None:
        status, r = pedir("POST", "/jira/tickets/DEV-98/sala", {})
        self.assertEqual((status, r["codigo"]), (404, "ticket_nao_encontrado"))
        _, salas = pedir("GET", "/salas")
        self.assertNotIn("dev-98", [s["sala"] for s in salas])

    def test_exige_autenticacao(self) -> None:
        self.assertEqual(pedir("GET", "/jira/tickets/DEV-12", token="errado")[0], 401)
        self.assertEqual(pedir("GET", "/jira", token="errado")[0], 401)


if __name__ == "__main__":
    unittest.main()
