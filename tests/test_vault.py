"""Vaults de notas (docs/PLANO-VAULT.md, fase 1) contra um servidor de verdade num banco temporário.

Rodar: python -m unittest discover -s tests
"""
import json
import os
import sqlite3
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request

PASTA = tempfile.mkdtemp(prefix="relay-teste-")
os.environ["RELAY_DB"] = os.path.join(PASTA, "relay.sqlite")
os.environ["RELAY_ARQUIVOS"] = os.path.join(PASTA, "arquivos")
os.environ["RELAY_TOKEN"] = "admin-de-teste"
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

import relay_server as rs  # noqa: E402

rs.migrar()
SERVIDOR = rs.Servidor(("127.0.0.1", 0), rs.Handler)
threading.Thread(target=SERVIDOR.serve_forever, daemon=True).start()
URL = f"http://127.0.0.1:{SERVIDOR.server_address[1]}"


def pedir(metodo: str, caminho: str, corpo: dict | None = None, token: str = "admin-de-teste") -> tuple[int, object]:
    req = urllib.request.Request(
        URL + caminho, method=metodo, data=json.dumps(corpo).encode() if corpo is not None else None,
        headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(req, timeout=10) as r:
            return r.status, json.loads(r.read() or b"null")
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b"null")


def vault(sala: str, nome: str = "Perfil") -> int:
    status, v = pedir("POST", "/vaults", {"sala": sala, "nome": nome, "de": "lume"})
    assert status == 201, v
    return v["id"]


def nota(vid: int, caminho: str, conteudo: str, base: int | None = None) -> tuple[int, dict]:
    corpo = {"caminho": caminho, "conteudo": conteudo, "de": "lume"} | ({"base": base} if base is not None else {})
    return pedir("PUT", f"/vaults/{vid}/nota", corpo)


class TestExtracao(unittest.TestCase):
    def test_links_tags_aliases(self) -> None:
        texto = ("---\ntags: [plano, Front]\naliases:\n  - Tela P\n---\n"
                 "Ver [[Specs/Perfil#Topo|a spec]] e [[glossario]]. ![[img.png]] #decisao\n"
                 "```\n[[dentro-de-codigo]] #nao\n```\n")
        links, tags, aliases = rs.extrair_nota(texto)
        self.assertEqual(links, {"specs/perfil", "glossario"})
        self.assertEqual(tags, {"plano", "front", "decisao"})
        self.assertEqual(aliases, {"tela p"})

    def test_resolucao_como_obsidian(self) -> None:
        notas = [(1, "a/b/perfil.md"), (2, "perfil.md"), (3, "x/glossario.md")]
        self.assertEqual(rs.resolver_link(notas, {}, "perfil"), 2)          # caminho exato
        self.assertEqual(rs.resolver_link(notas, {}, "a/b/perfil"), 1)
        self.assertEqual(rs.resolver_link(notas, {}, "glossario"), 3)       # só o nome, em qualquer pasta
        self.assertEqual(rs.resolver_link(notas, {"tela p": [3]}, "tela p"), 3)
        self.assertIsNone(rs.resolver_link(notas, {}, "nada"))

    def test_caminho_invalido(self) -> None:
        for ruim in ("../x.md", "/abs.md", ".obsidian/a.md", "a//b.md", ".md", 3):
            with self.assertRaises(rs.ErroHttp, msg=ruim):
                rs.validar_caminho(ruim)
        self.assertEqual(rs.validar_caminho(" specs / perfil "), "specs/perfil.md")


class TestVault(unittest.TestCase):
    def setUp(self) -> None:
        rs.ENVIOS.estado.clear()

    def test_cria_escreve_e_resolve_links(self) -> None:
        vid = vault("v1")
        status, a = nota(vid, "index.md", "Começo: [[specs/perfil]] e [[glossario]] #plano")
        self.assertEqual(status, 201, a)
        self.assertEqual((a["tipo"], a["caminho"], a["titulo"]), ("markdown", "index.md", "index"))
        status, q = pedir("GET", f"/vaults/{vid}/quebrados")
        self.assertEqual({x["destino"] for x in q}, {"specs/perfil", "glossario"})
        nota(vid, "specs/Perfil.md", "Spec. Volta para [[index]].")
        nota(vid, "refs/glossario.md", "termos")
        status, q = pedir("GET", f"/vaults/{vid}/quebrados")
        self.assertEqual(q, [])
        status, b = pedir("GET", f"/vaults/{vid}/backlinks?caminho=specs/perfil.md")
        self.assertEqual([x["caminho"] for x in b], ["index.md"])
        status, arv = pedir("GET", f"/vaults/{vid}/arvore")
        self.assertEqual([n["caminho"] for n in arv["arvore"]], ["index.md", "refs/glossario.md", "specs/Perfil.md"])
        self.assertEqual(arv["arvore"][0]["tags"], ["plano"])
        # notas não poluem a lista de artefatos soltos da sala
        status, lista = pedir("GET", "/artefatos?sala=v1")
        self.assertEqual(lista, [])

    def test_versionar_pede_base_e_detecta_conflito(self) -> None:
        vid = vault("v2")
        nota(vid, "a.md", "um")
        status, r = nota(vid, "a.md", "dois")
        self.assertEqual((status, r["codigo"]), (409, "nota_existente"))
        status, r = nota(vid, "A.md", "dois", base=1)          # caixa não importa
        self.assertEqual((status, r["versao"]), (200, 2))
        status, r = nota(vid, "a.md", "três", base=1)
        self.assertEqual((status, r["codigo"]), (409, "conflito"))
        status, r = pedir("GET", f"/vaults/{vid}/nota?caminho=a.md&versao=1")
        self.assertEqual((status, r["conteudo"]), (200, "um"))
        status, r = nota(vid, "nova.md", "x", base=1)
        self.assertEqual(status, 404)

    def test_editar_pela_rota_de_artefato_reindexa(self) -> None:
        vid = vault("v3")
        _, a = nota(vid, "a.md", "sem links")
        nota(vid, "b.md", "b")
        status, r = pedir("PUT", f"/artefatos/{a['id']}", {"conteudo": "agora [[b]]", "base": 1, "de": "lume"})
        self.assertEqual(status, 200, r)
        _, b = pedir("GET", f"/vaults/{vid}/backlinks?caminho=b.md")
        self.assertEqual([x["caminho"] for x in b], ["a.md"])

    def test_mover_quebra_link_e_alias_resolve(self) -> None:
        vid = vault("v4")
        nota(vid, "a.md", "aponta [[velho]] e [[apelido]]")
        nota(vid, "velho.md", "---\naliases: [apelido]\n---\nconteúdo")
        _, q = pedir("GET", f"/vaults/{vid}/quebrados")
        self.assertEqual(q, [])
        status, r = pedir("POST", f"/vaults/{vid}/mover", {"caminho": "velho.md", "para": "pasta/novo.md", "base": 1, "de": "lume"})
        self.assertEqual((status, r["caminho"]), (200, "pasta/novo.md"))
        _, q = pedir("GET", f"/vaults/{vid}/quebrados")
        self.assertEqual([x["destino"] for x in q], ["velho"])     # alias continua resolvendo
        status, r = pedir("POST", f"/vaults/{vid}/mover", {"caminho": "pasta/novo.md", "para": "a.md", "base": 1, "de": "lume"})
        self.assertEqual((status, r["codigo"]), (409, "nota_existente"))

    def test_busca_por_texto_e_tag(self) -> None:
        vid = vault("v5")
        nota(vid, "a.md", "Decidimos usar SSE. #decisao")
        nota(vid, "b.md", "outra coisa #decisao")
        _, r = pedir("GET", f"/vaults/{vid}/busca?q=sse")
        self.assertEqual([x["caminho"] for x in r], ["a.md"])
        self.assertIn("SSE", r[0]["trecho"])
        _, r = pedir("GET", f"/vaults/{vid}/busca?tag=decisao")
        self.assertEqual({x["caminho"] for x in r}, {"a.md", "b.md"})
        _, r = pedir("GET", f"/vaults/{vid}/busca?q=100%25")
        self.assertEqual(r, [])

    def test_regras(self) -> None:
        vid = vault("v6")
        status, r = pedir("POST", "/vaults", {"sala": "v6", "nome": "perfil", "de": "lume"})
        self.assertEqual((status, r["codigo"]), (409, "vault_existente"))
        status, r = nota(vid, "../fora.md", "x")
        self.assertEqual((status, r["codigo"]), (400, "caminho_invalido"))
        status, r = nota(vid, "s.md", "token ghp_" + "a" * 36)
        self.assertEqual(status, 422, r)
        status, r = pedir("GET", "/vaults/999999/arvore")
        self.assertEqual(status, 404)
        status, lista = pedir("GET", "/vaults?sala=v6")
        self.assertEqual([v["nome"] for v in lista], ["Perfil"])


if __name__ == "__main__":
    unittest.main()
