"""Contrato: upload e download de arquivos, anexos em mensagens e privacidade dos anexos."""
import http.client

from base import ARQUIVO_MAX_MB, MESTRE, Contrato, conexao, criar_agente, nome, pedir, postar

PNG = bytes.fromhex("89504e470d0a1a0a0000000d4948445200000001000000010806000000"
                    "1f15c4890000000d49444154789c6360000002000154a24f5d0000000049454e44ae426082")


def subir(dados: bytes, nome_arq: str, tipo: str, token: str | None = None, de: str | None = None) -> dict:
    q = f"?de={de}" if de else ""
    r = pedir("POST", f"/arquivos{q}", bruto=dados, token=token, headers={"Content-Type": tipo, "X-Nome": nome_arq})
    assert r.status == 201, (r.status, r.bruto)
    return r.json


class TestUpload(Contrato):
    def test_subir_e_baixar_imagem(self) -> None:
        a = subir(PNG, "pixel.png", "image/png", de=nome("arq"))
        self.assertEqual((a["nome"], a["tipo"], a["tamanho"]), ("pixel.png", "image/png", len(PNG)))
        self.assertEqual(a["url"], f"/arquivos/{a['id']}")
        r = pedir("GET", a["url"])
        self.assertEqual(r.status, 200)
        self.assertEqual(r.bruto, PNG)
        self.assertEqual(r.tipo, "image/png")
        self.assertTrue(r.headers["Content-Disposition"].startswith("inline;"))
        self.assertIn("sandbox", r.headers["Content-Security-Policy"])
        self.assertEqual(r.headers["X-Content-Type-Options"], "nosniff")
        r = pedir("GET", a["url"] + "?baixar=1")
        self.assertTrue(r.headers["Content-Disposition"].startswith("attachment;"))
        self.assertEqual(r.tipo, "application/octet-stream")

    def test_html_nunca_abre_no_navegador(self) -> None:
        a = subir(b"<script>alert(1)</script>", "x.html", "text/html", de=nome("arq"))
        r = pedir("GET", a["url"])
        self.assertEqual(r.tipo, "application/octet-stream")
        self.assertTrue(r.headers["Content-Disposition"].startswith("attachment;"))

    def test_nome_sanitizado(self) -> None:
        a = subir(b"oi", "../../etc/pa:ss.txt", "text/plain", de=nome("arq"))
        self.assertEqual(a["nome"], "pa_ss.txt")
        acentos = subir(b"oi", "relat%C3%B3rio.txt", "text/plain", de=nome("arq"))  # X-Nome URL-encoded
        self.assertEqual(acentos["nome"], "relatório.txt")
        self.assertIn("filename*=UTF-8''relat%C3%B3rio.txt", pedir("GET", acentos["url"]).headers["Content-Disposition"])

    def test_vazio(self) -> None:
        r = pedir("POST", f"/arquivos?de={nome('arq')}", bruto=b"", headers={"Content-Type": "text/plain"})
        self.assertProblema(r, 400, "arquivo_vazio")

    def test_grande_demais_recusa_antes_de_ler(self) -> None:
        con = conexao()
        try:
            con.putrequest("POST", f"/arquivos?de={nome('arq')}")
            con.putheader("Authorization", f"Bearer {MESTRE}")
            con.putheader("Content-Type", "application/octet-stream")
            con.putheader("Content-Length", str(ARQUIVO_MAX_MB * 1024 * 1024 + 1))
            con.endheaders()  # não manda o corpo: o servidor tem que responder só pelos cabeçalhos
            r = con.getresponse()
            self.assertEqual(r.status, 413)
            self.assertIn(b"arquivo_grande", r.read())
        except (http.client.RemoteDisconnected, ConnectionResetError) as e:
            self.fail(f"servidor fechou sem responder: {e}")
        finally:
            con.close()

    def test_inexistente(self) -> None:
        self.assertProblema(pedir("GET", "/arquivos/" + "x" * 24), 404, "arquivo_inexistente")

    def test_sem_auth(self) -> None:
        a = subir(b"oi", "a.txt", "text/plain", de=nome("arq"))
        self.assertProblema(pedir("GET", a["url"], token=""), 401, "token_invalido")


class TestAnexos(Contrato):
    def test_anexar_em_mensagem(self) -> None:
        _, tk = criar_agente("anx-autor")
        sala = nome("anx")
        a = subir(PNG, "p.png", "image/png", token=tk)
        mid = postar(sala, "", token=tk, anexos=[a["id"]])  # só anexo, sem texto, vale
        [m] = pedir("GET", f"/mensagens?sala={sala}&depois=0").json
        self.assertEqual(m["id"], mid)
        self.assertEqual(m["anexos"], [{"id": a["id"], "nome": "p.png", "tipo": "image/png", "tamanho": len(PNG),
                                        "url": a["url"]}])
        # O mesmo arquivo não entra em outra mensagem.
        r = pedir("POST", "/mensagens", {"sala": sala, "texto": "de novo", "anexos": [a["id"]]}, token=tk)
        self.assertProblema(r, 400, "anexos_invalidos")

    def test_arquivo_de_outra_pessoa(self) -> None:
        _, tk_a = criar_agente("anx-dono")
        _, tk_b = criar_agente("anx-ladrao")
        a = subir(b"meu", "m.txt", "text/plain", token=tk_a)
        r = pedir("POST", "/mensagens", {"sala": nome("anx2"), "texto": "x", "anexos": [a["id"]]}, token=tk_b)
        self.assertProblema(r, 400, "anexos_invalidos")

    def test_anexo_de_privada(self) -> None:
        _, tk_a = criar_agente("anx-pa")
        b, tk_b = criar_agente("anx-pb")
        _, tk_c = criar_agente("anx-pc")
        a = subir(b"segredo", "s.txt", "text/plain", token=tk_a)
        postar(nome("anx-priv"), "pra você", token=tk_a, para=b, anexos=[a["id"]])
        self.assertEqual(pedir("GET", a["url"], token=tk_b).bruto, b"segredo")
        self.assertEqual(pedir("GET", a["url"], token=tk_a).status, 200)
        self.assertProblema(pedir("GET", a["url"], token=tk_c), 404, "arquivo_inexistente")
        self.assertEqual(pedir("GET", a["url"]).status, 200)  # admin

    def test_apagar_mensagem_apaga_anexo(self) -> None:
        _, tk = criar_agente("anx-apaga")
        a = subir(b"tchau", "t.txt", "text/plain", token=tk)
        mid = postar(nome("anx-del"), "x", token=tk, anexos=[a["id"]])
        pedir("DELETE", f"/mensagens/{mid}", token=tk)
        self.assertProblema(pedir("GET", a["url"]), 404, "arquivo_inexistente")
