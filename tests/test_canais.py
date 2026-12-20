"""Fase 0, PR 2: a trava de canais no relay_server.py (docs/PLANO-FASE0.md, seção 5).

O esquema de canais é do Rust (api/src/esquema.rs). Para não depender do binário, aqui ele é criado com o mesmo SQL
das migrações 1–3 no banco do servidor de teste do test_fatos. Rodar: python -m unittest discover -s tests
"""
import json
import sqlite3
import unittest

from test_fatos import pedir, rs, token

ESQUEMA_RS = """
CREATE TABLE IF NOT EXISTS migracao_rust (id INTEGER PRIMARY KEY, nome TEXT NOT NULL, quando REAL NOT NULL);
CREATE TABLE IF NOT EXISTS espaco (id TEXT PRIMARY KEY, nome TEXT NOT NULL, dono TEXT NOT NULL, criado REAL NOT NULL);
CREATE TABLE IF NOT EXISTS espaco_membro (espaco TEXT NOT NULL, nome TEXT NOT NULL,
  papel TEXT NOT NULL CHECK (papel IN ('admin','membro','convidado')), entrou REAL NOT NULL, PRIMARY KEY (espaco, nome));
CREATE TABLE IF NOT EXISTS canal (nome TEXT PRIMARY KEY, espaco TEXT NOT NULL,
  tipo TEXT NOT NULL CHECK (tipo IN ('publico','privado','reuniao')), topico TEXT, dono TEXT NOT NULL, arquivado REAL,
  criado REAL NOT NULL);
CREATE TABLE IF NOT EXISTS canal_membro (canal TEXT NOT NULL, nome TEXT NOT NULL,
  papel TEXT NOT NULL CHECK (papel IN ('dono','membro','leitor')), entrou REAL NOT NULL, PRIMARY KEY (canal, nome));
INSERT OR IGNORE INTO migracao_rust VALUES (1, 'espacos e canais', 0), (2, 'escopos de token', 0), (3, 'via', 0);
INSERT OR IGNORE INTO espaco VALUES ('equipe', 'Equipe', 'relay', 0);
"""


def sql(comando: str, args: tuple = ()) -> list:
    con = sqlite3.connect(rs.DB)
    try:
        with con:
            return con.execute(comando, args).fetchall()
    finally:
        con.close()


def postar(sala: str, tok: str, texto: str = "oi") -> tuple[int, dict]:
    return pedir("POST", "/mensagens", {"sala": sala, "texto": texto}, token=tok)


class TestTravaDeCanais(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        con = sqlite3.connect(rs.DB)
        for coluna in ("escopos", "espacos"):
            try:
                con.execute(f"ALTER TABLE agente ADD COLUMN {coluna} TEXT")
            except sqlite3.OperationalError:
                pass
        con.executescript(ESQUEMA_RS)
        con.close()
        cls.ana = token("tc-ana", "humano")
        cls.bia = token("tc-bia", "ia")
        cls.chefe = token("tc-chefe", "humano")
        sql("UPDATE agente SET admin=1 WHERE nome='tc-chefe'")
        sql("UPDATE espaco_membro SET papel='admin' WHERE nome='tc-chefe'")
        sql("INSERT INTO canal VALUES ('tc-priv', 'equipe', 'privado', NULL, 'tc-ana', NULL, 0)")
        sql("INSERT INTO canal_membro VALUES ('tc-priv', 'tc-ana', 'dono', 0)")
        sql("INSERT INTO canal VALUES ('tc-arq', 'equipe', 'publico', NULL, 'tc-ana', 1, 0)")
        status, m = postar("tc-priv", cls.ana, "segredo tcxyz")
        assert status == 201, m
        cls.msg_priv = m["id"]
        status, t = pedir("POST", "/tarefas", {"sala": "tc-priv", "titulo": "tarefa tcxyz"}, token=cls.ana)
        assert status == 201, t
        cls.tarefa_priv = t["id"]

    def test_agente_criado_entra_no_espaco_padrao(self) -> None:
        papeis = dict(sql("SELECT nome, papel FROM espaco_membro WHERE nome LIKE 'tc-%'"))
        self.assertEqual(papeis["tc-ana"], "membro")
        self.assertEqual(papeis["tc-bia"], "membro")

    def test_membro_le_e_escreve_no_privado(self) -> None:
        status, _ = pedir("GET", "/mensagens?sala=tc-priv", token=self.ana)
        self.assertEqual(status, 200)

    def test_privado_some_para_quem_nao_e_membro(self) -> None:
        for metodo, caminho, corpo in [
            ("GET", "/mensagens?sala=tc-priv", None),
            ("POST", "/mensagens", {"sala": "tc-priv", "texto": "x"}),
            ("GET", f"/mensagens/{self.msg_priv}/contexto", None),
            ("GET", "/tarefas?sala=tc-priv", None),
            ("PATCH", f"/tarefas/{self.tarefa_priv}", {"prioridade": "alta"}),
        ]:
            status, r = pedir(metodo, caminho, corpo, token=self.bia)
            self.assertEqual((status, r["codigo"]), (404, "canal_inexistente"), caminho)

    def test_admin_do_espaco_nao_le_privado(self) -> None:
        status, r = pedir("GET", "/mensagens?sala=tc-priv", token=self.chefe)
        self.assertEqual((status, r["codigo"]), (404, "canal_inexistente"))
        _, salas = pedir("GET", "/salas?todas=1", token=self.chefe)
        self.assertNotIn("tc-priv", [s["sala"] for s in salas])

    def test_mestre_le_tudo(self) -> None:
        status, _ = pedir("GET", "/mensagens?sala=tc-priv")
        self.assertEqual(status, 200)

    def test_listagens_e_busca_nao_vazam(self) -> None:
        _, salas = pedir("GET", "/salas", token=self.bia)
        self.assertNotIn("tc-priv", [s["sala"] for s in salas])
        _, salas_ana = pedir("GET", "/salas", token=self.ana)
        self.assertIn("tc-priv", [s["sala"] for s in salas_ana])
        _, achou = pedir("GET", "/busca?q=tcxyz", token=self.bia)
        self.assertEqual((achou["mensagens"], achou["tarefas"]), ([], []))
        _, achou_ana = pedir("GET", "/busca?q=tcxyz", token=self.ana)
        self.assertTrue(achou_ana["mensagens"] and achou_ana["tarefas"])
        _, busca = pedir("GET", "/mensagens/busca?q=tcxyz", token=self.bia)
        textos = json.dumps(busca)
        self.assertNotIn("segredo", textos)

    def test_arquivado_so_le_mas_marca_leitura(self) -> None:
        status, _ = pedir("GET", "/mensagens?sala=tc-arq", token=self.bia)
        self.assertEqual(status, 200)
        status, r = postar("tc-arq", self.bia)
        self.assertEqual((status, r["codigo"]), (403, "somente_leitura"))
        status, _ = pedir("POST", "/leituras", {"sala": "tc-arq", "ultimo_id": 0}, token=self.bia)
        self.assertNotEqual(status, 403)

    def test_sala_nova_vira_canal_publico(self) -> None:
        status, _ = postar("tc-nova", self.bia)
        self.assertEqual(status, 201)
        self.assertEqual(sql("SELECT tipo, espaco FROM canal WHERE nome='tc-nova'"), [("publico", "equipe")])

    def test_token_restrito_e_recusado_aqui(self) -> None:
        dave = token("tc-dave", "ia")
        for escopos, esperado in [('["canal:ler"]', 403), ("lixo", 403), ('["*"]', 200), (None, 200)]:
            sql("UPDATE agente SET escopos=? WHERE nome='tc-dave'", (escopos,))
            status, r = pedir("GET", "/mensagens?sala=geral", token=dave)
            self.assertEqual(status, esperado, escopos)
            if esperado == 403:
                self.assertEqual(r["codigo"], "escopo_insuficiente")

    def test_token_limitado_a_outro_espaco(self) -> None:
        eva = token("tc-eva", "ia")
        sql("UPDATE agente SET espacos='[\"outro\"]' WHERE nome='tc-eva'")
        status, r = postar("tc-nova2", self.ana)
        self.assertEqual(status, 201, r)
        status, r = pedir("GET", "/mensagens?sala=tc-nova2", token=eva)
        self.assertEqual((status, r["codigo"]), (404, "canal_inexistente"))


if __name__ == "__main__":
    unittest.main()
