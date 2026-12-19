"""Integração com o Jira: GET /jira, tickets, sala do ticket, Quadro (board do sprint) e mover, com Jira falso."""
import re
import unittest

import relay_jira
from test_fatos import pedir, rs

STATUS = {"10135": ("Tarefas pendentes", "new"), "3": ("Em andamento", "indeterminate"),
          "10136": ("Em análise", "indeterminate"), "10134": ("Concluído", "done")}


def issue(chave: str, titulo: str, status: str, responsavel: str | None = None) -> dict:
    nome, cat = STATUS[status]
    return {"key": chave, "fields": {
        "summary": titulo, "updated": "2026-12-18T10:00:00.000-0300",
        "status": {"id": status, "name": nome, "statusCategory": {"key": cat}},
        "issuetype": {"name": "Bug"}, "priority": {"name": "High"},
        "assignee": {"displayName": responsavel} if responsavel else None}}


class JiraFalso:
    """Responde como o Jira Cloud nas rotas que o relay usa. `issues` guarda o status atual de cada ticket."""

    def __init__(self) -> None:
        self.chamadas: list[str] = []
        self.falhar = False
        self.sprint_ativo = True
        self.proibir: set[str] = set()  # status de destino sem transição
        self.issues = {"DEV-12": issue("DEV-12", "Tela de login quebra no Android", "3", "João"),
                       "DEV-13": issue("DEV-13", "Cadastro de fornecedor", "10135"),
                       "DEV-14": issue("DEV-14", "Relatório em PDF", "10134", "Julio")}

    def __call__(self, metodo: str, caminho: str, corpo: dict | None) -> dict | list | None:
        self.chamadas.append(f"{metodo} {caminho.split('?')[0]}")
        if self.falhar:
            raise relay_jira.JiraIndisponivel("Jira respondeu 503")
        if m := re.fullmatch(r"/rest/api/3/issue/([A-Z]+-\d+)\?.*", caminho):
            return self.issues.get(m.group(1))
        if caminho.startswith("/rest/agile/1.0/board?"):
            return {"values": [{"id": 104}]}
        if caminho == "/rest/agile/1.0/board/104/configuration":
            return {"name": "DEV board", "columnConfig": {"columns": [
                {"name": "Backlog", "statuses": []},
                *({"name": n, "statuses": [{"id": i}]} for i, n in
                  (("10135", "To Do"), ("3", "In Progress"), ("10136", "In Review"), ("10134", "Done")))]}}
        if caminho == "/rest/api/3/status":
            return [{"id": i, "name": n, "statusCategory": {"key": c}} for i, (n, c) in STATUS.items()]
        if caminho.startswith("/rest/agile/1.0/board/104/sprint?"):
            return {"values": [{"id": 533, "name": "DEV Sprint 1", "startDate": "2026-12-03T15:15:08.152Z",
                                "endDate": "2026-12-17T15:15:49.000Z"}] if self.sprint_ativo else []}
        if caminho.startswith("/rest/agile/1.0/board/104/sprint/533/issue?"):
            inicio = int(re.search(r"startAt=(\d+)", caminho).group(1))
            todas = list(self.issues.values())
            return {"total": len(todas), "issues": todas[inicio:inicio + 2]}  # páginas de 2: testa a paginação
        if m := re.fullmatch(r"/rest/api/3/issue/([A-Z]+-\d+)/transitions", caminho):
            atual = self.issues.get(m.group(1))
            if atual is None:
                return None
            if metodo == "GET":
                return {"transitions": [{"id": f"t{i}", "to": {"id": i}} for i in STATUS if i not in self.proibir]}
            destino = corpo["transition"]["id"][1:]
            self.issues[m.group(1)] = issue(m.group(1), atual["fields"]["summary"], destino)
            return {}
        raise AssertionError(f"rota inesperada: {metodo} {caminho}")


class TestJira(unittest.TestCase):
    def setUp(self) -> None:
        self.falso = JiraFalso()
        self.antes = rs.JIRA
        rs.JIRA = relay_jira.Jira("exemplo.atlassian.net", "bot@exemplo.com", "x", ["dev", " OPS"], http=self.falso)

    def tearDown(self) -> None:
        rs.JIRA = self.antes

    def test_config(self) -> None:
        status, c = pedir("GET", "/jira")
        self.assertEqual(status, 200)
        self.assertEqual(c, {"ligado": True, "projetos": ["DEV", "OPS"], "site": "https://exemplo.atlassian.net"})

    def test_desligado(self) -> None:
        rs.JIRA = None
        self.assertEqual(pedir("GET", "/jira")[1]["ligado"], False)
        for metodo, caminho in (("GET", "/jira/tickets/DEV-12"), ("GET", "/jira/quadro"), ("POST", "/jira/tickets/DEV-12/mover")):
            status, r = pedir(metodo, caminho, {} if metodo == "POST" else None)
            self.assertEqual((status, r["codigo"]), (503, "jira_desligado"), caminho)

    def test_ticket_resumido_e_em_cache(self) -> None:
        status, t = pedir("GET", "/jira/tickets/dev-12")  # minúscula vale (sala dev-12)
        self.assertEqual(status, 200)
        self.assertEqual(t, {"chave": "DEV-12", "titulo": "Tela de login quebra no Android", "status": "Em andamento",
                             "status_id": "3", "categoria": "indeterminate", "tipo": "Bug", "prioridade": "High",
                             "responsavel": "João", "atualizado": "2026-12-18T10:00:00.000-0300",
                             "url": "https://exemplo.atlassian.net/browse/DEV-12"})
        pedir("GET", "/jira/tickets/DEV-12")
        self.assertEqual(self.falso.chamadas, ["GET /rest/api/3/issue/DEV-12"])

    def test_inexistente_cacheia_por_pouco_tempo(self) -> None:
        for _ in range(2):
            status, r = pedir("GET", "/jira/tickets/DEV-99")
            self.assertEqual((status, r["codigo"]), (404, "ticket_nao_encontrado"))
        self.assertEqual(len(self.falso.chamadas), 1)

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
        lista = self._mensagens("dev-12")
        self.assertEqual(len(lista), 1)
        self.assertEqual(lista[0]["de"], "relay")
        self.assertIn("[DEV-12](https://exemplo.atlassian.net/browse/DEV-12)", lista[0]["texto"])

    def test_abrir_sala_de_ticket_inexistente_nao_cria_sala(self) -> None:
        status, r = pedir("POST", "/jira/tickets/DEV-98/sala", {})
        self.assertEqual((status, r["codigo"]), (404, "ticket_nao_encontrado"))
        _, salas = pedir("GET", "/salas")
        self.assertNotIn("dev-98", [s["sala"] for s in salas])

    def test_quadro_tem_colunas_do_board_e_tickets_paginados(self) -> None:
        status, q = pedir("GET", "/jira/quadro")
        self.assertEqual(status, 200)
        self.assertEqual((q["board"], q["sprint"]["nome"], q["site"]), (104, "DEV Sprint 1", "https://exemplo.atlassian.net"))
        # Coluna sem status (Backlog) fica de fora; o nome vem do status (no idioma da conta), não da coluna.
        self.assertEqual([(c["id"], c["nome"], c["categoria"]) for c in q["colunas"]],
                         [("10135", "Tarefas pendentes", "new"), ("3", "Em andamento", "indeterminate"),
                          ("10136", "Em análise", "indeterminate"), ("10134", "Concluído", "done")])
        self.assertEqual([[t["chave"] for t in c["tickets"]] for c in q["colunas"]], [["DEV-13"], ["DEV-12"], [], ["DEV-14"]])
        antes = len(self.falso.chamadas)
        pedir("GET", "/jira/quadro")  # cache
        self.assertEqual(len(self.falso.chamadas), antes)
        pedir("GET", "/jira/quadro?atualizar=1")  # força, mas o board (colunas) continua em cache
        self.assertNotIn("GET /rest/agile/1.0/board/104/configuration", self.falso.chamadas[antes:])
        self.assertIn("GET /rest/agile/1.0/board/104/sprint", self.falso.chamadas[antes:])

    def test_quadro_sem_sprint_ativo(self) -> None:
        self.falso.sprint_ativo = False
        _, q = pedir("GET", "/jira/quadro")
        self.assertIsNone(q["sprint"])
        self.assertEqual(sum(len(c["tickets"]) for c in q["colunas"]), 0)

    def test_mover_muda_no_jira_avisa_na_sala_e_atualiza_quadro(self) -> None:
        pedir("POST", "/jira/tickets/DEV-13/sala", {})
        pedir("GET", "/jira/quadro")
        status, t = pedir("POST", "/jira/tickets/dev-13/mover", {"coluna": "10136"})
        self.assertEqual((status, t["status"], t["categoria"]), (200, "Em análise", "indeterminate"))
        self.assertIn("POST /rest/api/3/issue/DEV-13/transitions", self.falso.chamadas)
        _, q = pedir("GET", "/jira/quadro")  # cache do quadro foi descartado ao mover
        self.assertEqual([t["chave"] for t in q["colunas"][2]["tickets"]], ["DEV-13"])
        ultima = self._mensagens("dev-13")[-1]
        self.assertEqual(ultima["de"], "relay")
        self.assertIn("Tarefas pendentes → **Em análise**", ultima["texto"])

    def test_mover_recusado(self) -> None:
        status, r = pedir("POST", "/jira/tickets/DEV-12/mover", {"coluna": "999"})
        self.assertEqual((status, r["codigo"]), (409, "jira_recusou"))
        self.falso.proibir.add("10134")
        status, r = pedir("POST", "/jira/tickets/DEV-12/mover", {"coluna": "10134"})
        self.assertEqual((status, r["codigo"]), (409, "jira_recusou"))
        self.assertNotIn("POST /rest/api/3/issue/DEV-12/transitions", self.falso.chamadas)
        status, r = pedir("POST", "/jira/tickets/DEV-12/mover", {})
        self.assertEqual((status, r["codigo"]), (400, "coluna_invalida"))

    def test_exige_autenticacao(self) -> None:
        for metodo, caminho in (("GET", "/jira/tickets/DEV-12"), ("GET", "/jira"), ("GET", "/jira/quadro"),
                                ("POST", "/jira/tickets/DEV-12/mover")):
            self.assertEqual(pedir(metodo, caminho, {"coluna": "3"} if metodo == "POST" else None, token="errado")[0], 401, caminho)
        self.assertNotIn("POST /rest/api/3/issue/DEV-12/transitions", self.falso.chamadas)

    @staticmethod
    def _mensagens(sala: str) -> list[dict]:
        _, msgs = pedir("GET", f"/mensagens?sala={sala}&todas=1")
        return msgs["mensagens"] if isinstance(msgs, dict) else msgs


if __name__ == "__main__":
    unittest.main()
