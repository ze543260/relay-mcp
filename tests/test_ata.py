"""Ata da transcrição (transcricao/ata.py e o filtro de alucinações do motores.py): só stdlib."""
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "transcricao"))
os.environ["TZ"] = "America/Sao_Paulo"
import time  # noqa: E402

time.tzset()

import ata  # noqa: E402
from motores import ALUCINACOES, Fala  # noqa: E402

T0 = __import__("datetime").datetime(2026, 12, 19, 10, 0).timestamp()  # hora local (TZ acima)


class TestAta(unittest.TestCase):
    def reg(self) -> ata.Registro:
        return ata.Registro(sala="geral", inicio=T0, fim=T0 + 600, ligada_por="José")

    def test_ordena_por_horario_e_junta_falas_seguidas(self) -> None:
        falas = [Fala("João", T0 + 10, T0 + 12, "Bom dia."), Fala("José", T0 + 5, T0 + 8, "Começando."),
                 Fala("João", T0 + 13, T0 + 15, "Tudo certo?"), Fala("João", T0 + 40, T0 + 42, "Outra coisa.")]
        [md] = ata.montar_ata(self.reg(), falas, "whisper.cpp small-q5_1")
        corpo = md.split("\n\n", 3)[3]
        self.assertEqual([l for l in corpo.splitlines() if l], [
            "**10:00:05 · José:** Começando.",
            "**10:00:10 · João:** Bom dia. Tudo certo?",
            "**10:00:40 · João:** Outra coisa.",
        ])
        self.assertIn("# Ata da chamada em #geral", md)
        self.assertIn("19/12/2026, 10:00–10:10", md)
        self.assertIn("Participantes que falaram: José, João", md)
        self.assertIn("whisper.cpp small-q5_1", md)
        self.assertIn("ligada por José", md)

    def test_sem_falas(self) -> None:
        [md] = ata.montar_ata(self.reg(), [], "m")
        self.assertIn("Nenhuma fala reconhecida", md)
        self.assertIn("ninguém falou", md)

    def test_divide_em_partes_quando_passa_do_limite(self) -> None:
        texto = "palavra " * 200
        falas = [Fala("A" if i % 2 else "B", T0 + i * 10, T0 + i * 10 + 5, texto) for i in range(300)]
        partes = ata.montar_ata(self.reg(), falas, "m")
        self.assertGreater(len(partes), 1)
        self.assertTrue(all(len(p.encode()) <= ata.ARTEFATO_MAX + 4096 for p in partes))
        self.assertIn("# Ata (parte 2)", partes[1])
        self.assertEqual(sum(p.count("· A:**") + p.count("· B:**") for p in partes), 300)

    def test_filtro_de_alucinacoes(self) -> None:
        for lixo in ("Legendas pela comunidade Amara.org", "Obrigado por assistir!", "[Música]", "...", "Inscreva-se no canal"):
            self.assertTrue(ALUCINACOES.match(lixo), lixo)
        for fala in ("Obrigado, João, era isso.", "A música do app quebrou", "Tchau pessoal, até amanhã"):
            self.assertFalse(ALUCINACOES.match(fala), fala)


if __name__ == "__main__":
    unittest.main()
