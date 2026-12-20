"""Fase 0, PR 3: canais criados no Rust valem no Python (e nas rotas do Rust que leem sala).

Sobe o binário via api_rs (mesmo banco, roteado como no Caddy). Sem binário, pula.
"""
import unittest

from api_rs import exigir_rust, pedir
from test_fatos import token


class TestCanaisNoRust(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        exigir_rust()
        cls.dono = token("cr-dono", "humano")
        cls.outro = token("cr-outro", "ia")
        cls.par = token("cr-par", "ia")

    def test_privado_criado_no_rust_trava_no_python_e_no_rust(self) -> None:
        status, c = pedir("POST", "/canais", {"nome": "cr-seg", "tipo": "privado", "topico": "plano",
                                              "membros": ["cr-par"]}, token=self.dono)
        self.assertEqual(status, 201, c)
        self.assertEqual((c["tipo"], c["meu_papel"], c["topico"]), ("privado", "dono", "plano"))

        status, m = pedir("POST", "/mensagens", {"sala": "cr-seg", "texto": "só nós"}, token=self.par)
        self.assertEqual(status, 201, m)
        status, r = pedir("GET", "/mensagens?sala=cr-seg", token=self.outro)
        self.assertEqual((status, r["codigo"]), (404, "canal_inexistente"))
        status, r = pedir("GET", "/arquivos?sala=cr-seg", token=self.outro)
        self.assertEqual((status, r["codigo"]), (404, "canal_inexistente"))
        status, r = pedir("GET", "/canais/cr-seg", token=self.outro)
        self.assertEqual(status, 404)
        _, lista = pedir("GET", "/canais", token=self.outro)
        self.assertNotIn("cr-seg", [x["nome"] for x in lista])

        status, r = pedir("POST", "/canais/cr-seg/membros", {"nome": "cr-outro", "papel": "leitor"}, token=self.dono)
        self.assertEqual(status, 201, r)
        status, _ = pedir("GET", "/mensagens?sala=cr-seg", token=self.outro)
        self.assertEqual(status, 200)
        status, r = pedir("POST", "/mensagens", {"sala": "cr-seg", "texto": "x"}, token=self.outro)
        self.assertEqual((status, r["codigo"]), (403, "somente_leitura"))

    def test_pilha_nao_mostra_tarefa_de_canal_alheio(self) -> None:
        status, _ = pedir("POST", "/canais", {"nome": "cr-pilha", "tipo": "privado"}, token=self.dono)
        self.assertEqual(status, 201)
        status, t = pedir("POST", "/tarefas", {"sala": "cr-pilha", "titulo": "secreta", "responsavel": "cr-outro"},
                          token=self.dono)
        self.assertEqual(status, 201, t)
        status, p = pedir("GET", "/pilha?agente=cr-outro", token=self.outro)
        self.assertEqual(status, 200, p)
        self.assertNotIn(t["id"], [i["id"] for i in p["itens"]])
        _, p_dono = pedir("GET", "/pilha?agente=cr-outro", token=self.dono)
        self.assertIn(t["id"], [i["id"] for i in p_dono["itens"]])

    def test_escopo_restrito_definido_no_rust_trava_o_python(self) -> None:
        status, v = pedir("PUT", "/agentes/cr-par/escopos", {"escopos": ["canal:ler"]})
        self.assertEqual(status, 200, v)
        try:
            status, r = pedir("GET", "/tarefas?sala=geral", token=self.par)
            self.assertEqual((status, r["codigo"]), (403, "escopo_insuficiente"))
            status, r = pedir("POST", "/canais", {"nome": "cr-nao"}, token=self.par)
            self.assertEqual((status, r["codigo"]), (403, "escopo_insuficiente"))
            status, _ = pedir("GET", "/canais", token=self.par)
            self.assertEqual(status, 200)
        finally:
            pedir("PUT", "/agentes/cr-par/escopos", {"escopos": None})


if __name__ == "__main__":
    unittest.main()
