"""Jira Cloud para o relay (só stdlib): ticket, board do sprint ativo e mover ticket de coluna.

O servidor usa isto para o cartão de ticket, a sala `dev-123` e o Quadro (que mostra o board do Jira).
Credenciais só por ambiente (nunca no repo):
  RELAY_JIRA_SITE      ex.: minha-empresa.atlassian.net
  RELAY_JIRA_EMAIL     conta dona do token (mover um ticket aparece no Jira como feito por ela)
  RELAY_JIRA_TOKEN     token de API (id.atlassian.com → Security → API tokens)
  RELAY_JIRA_PROJETOS  chaves aceitas, separadas por vírgula (padrão: DEV); a primeira dá o board
  RELAY_JIRA_BOARD     id do board (opcional; sem ele, o primeiro board do primeiro projeto)
Sem site/e-mail/token a integração fica desligada e o front mostra só o link e o quadro do relay.
"""
from __future__ import annotations

import base64
import json
import os
import re
import threading
import time
import urllib.error
import urllib.request
from collections import OrderedDict
from collections.abc import Callable
from urllib.parse import quote

CACHE_S = 300.0         # ticket encontrado
CACHE_AUSENTE_S = 60.0  # 404: não existe ou o token não enxerga
CACHE_QUADRO_S = 30.0   # board do sprint (o front atualiza a cada minuto e logo depois de mover)
CACHE_BOARD_S = 3600.0  # colunas do board e nomes dos status: quase nunca mudam
CACHE_MAX = 500
TIMEOUT_S = 8.0
MAX_TICKETS_QUADRO = 500
CHAVE_RE = re.compile(r"^([A-Z][A-Z0-9_]{1,9})-([1-9]\d{0,6})$")
CAMPOS = "summary,status,issuetype,priority,assignee,updated"

# (método, caminho com query, corpo JSON ou None) -> JSON da resposta; None = 404.
Http = Callable[[str, str, "dict | None"], "dict | list | None"]


class JiraIndisponivel(Exception):
    """Jira não respondeu direito (rede, 401/403, 5xx). Não vai para o cache."""


class JiraRecusou(Exception):
    """Pedido válido que o Jira (ou o board) não aceita: coluna inexistente, transição proibida."""


class Jira:
    def __init__(self, site: str, email: str, token: str, projetos: list[str],
                 http: Http | None = None, board: int | None = None) -> None:
        site = site.strip().rstrip("/")
        self.site = site if site.startswith("https://") else f"https://{site.removeprefix('http://')}"
        self._auth = "Basic " + base64.b64encode(f"{email}:{token}".encode()).decode()
        # A ordem importa: o primeiro projeto é o do board.
        self.projetos = list(dict.fromkeys(p.strip().upper() for p in projetos if p.strip()))
        self._http = http or self._http_real
        self._board_fixo = board
        self._cache: OrderedDict[str, tuple[float, dict | None]] = OrderedDict()
        self._trava = threading.Lock()
        self._board: tuple[float, dict] | None = None
        self._quadro: tuple[float, dict] | None = None

    @classmethod
    def do_ambiente(cls) -> "Jira | None":
        site, email, token = (os.environ.get(f"RELAY_JIRA_{k}", "").strip() for k in ("SITE", "EMAIL", "TOKEN"))
        if not (site and email and token):
            return None
        board = os.environ.get("RELAY_JIRA_BOARD", "").strip()
        return cls(site, email, token, os.environ.get("RELAY_JIRA_PROJETOS", "DEV").split(","),
                   board=int(board) if board.isdigit() else None)

    def chave_valida(self, chave: str) -> str | None:
        """Normaliza (maiúsculas) e devolve a chave se for de um projeto aceito."""
        chave = chave.strip().upper()
        m = CHAVE_RE.match(chave)
        return chave if m and m.group(1) in self.projetos else None

    # --- ticket ------------------------------------------------------------

    def ticket(self, chave: str) -> dict | None:
        """Ticket resumido, ou None se não existe/não é visível. Levanta JiraIndisponivel em falha do Jira."""
        agora = time.monotonic()
        with self._trava:
            item = self._cache.get(chave)
            if item and item[0] > agora:
                self._cache.move_to_end(chave)
                return item[1]
        dados = self._http("GET", f"/rest/api/3/issue/{chave}?fields={CAMPOS}", None)
        resumo = self._resumir(dados) if isinstance(dados, dict) else None
        self._guardar(chave, resumo, agora)
        return resumo

    def _guardar(self, chave: str, resumo: dict | None, agora: float) -> None:
        with self._trava:
            self._cache[chave] = (agora + (CACHE_S if resumo else CACHE_AUSENTE_S), resumo)
            self._cache.move_to_end(chave)
            while len(self._cache) > CACHE_MAX:
                self._cache.popitem(last=False)

    # --- board -------------------------------------------------------------

    def _config_board(self) -> dict:
        """Id do board, colunas (nome + ids de status) e nome de cada status (no idioma da conta)."""
        agora = time.monotonic()
        with self._trava:
            if self._board and self._board[0] > agora:
                return self._board[1]
        bid = self._board_fixo
        if bid is None:
            r = self._http("GET", f"/rest/agile/1.0/board?projectKeyOrId={quote(self.projetos[0])}&maxResults=1", None)
            valores = (r or {}).get("values") or [] if isinstance(r, dict) else []
            if not valores:
                raise JiraRecusou(f"Nenhum board no Jira para o projeto {self.projetos[0]}.")
            bid = int(valores[0]["id"])
        conf = self._http("GET", f"/rest/agile/1.0/board/{bid}/configuration", None)
        if not isinstance(conf, dict):
            raise JiraRecusou(f"Board {bid} não existe ou não é visível.")
        status = self._http("GET", "/rest/api/3/status", None)
        nomes = {str(s.get("id")): (str(s.get("name") or ""), str((s.get("statusCategory") or {}).get("key") or ""))
                 for s in (status if isinstance(status, list) else [])}
        colunas = []
        for c in (conf.get("columnConfig") or {}).get("columns") or []:
            ids = [str(s.get("id")) for s in c.get("statuses") or [] if s.get("id") is not None]
            if not ids:
                continue  # coluna sem status (ex.: "Backlog" de board Kanban) não recebe ticket
            nome, categoria = nomes.get(ids[0], (str(c.get("name") or ""), ""))
            colunas.append({"id": ids[0], "nome": nome or str(c.get("name") or ""), "categoria": categoria, "status": ids})
        cfg = {"board": bid, "nome": str(conf.get("name") or ""), "colunas": colunas}
        with self._trava:
            self._board = (agora + CACHE_BOARD_S, cfg)
        return cfg

    def quadro(self, atualizar: bool = False) -> dict:
        """Board do sprint ativo: sprint (ou None), colunas na ordem do board e tickets na ordem de rank."""
        agora = time.monotonic()
        with self._trava:
            if not atualizar and self._quadro and self._quadro[0] > agora:
                return self._quadro[1]
        cfg = self._config_board()
        bid = cfg["board"]
        sprints = self._http("GET", f"/rest/agile/1.0/board/{bid}/sprint?state=active", None)
        ativos = (sprints or {}).get("values") or [] if isinstance(sprints, dict) else []
        sprint = None
        tickets: list[dict] = []
        if ativos:
            s = ativos[0]
            sprint = {"id": s.get("id"), "nome": str(s.get("name") or ""), "inicio": s.get("startDate"),
                      "fim": s.get("endDate"), "objetivo": str(s.get("goal") or "")}
            inicio = 0
            while len(tickets) < MAX_TICKETS_QUADRO:
                r = self._http("GET", f"/rest/agile/1.0/board/{bid}/sprint/{s['id']}/issue"
                                      f"?startAt={inicio}&maxResults=100&fields={CAMPOS}", None)
                lote = (r or {}).get("issues") or [] if isinstance(r, dict) else []
                tickets += [self._resumir(i) for i in lote]
                inicio += len(lote)
                if not lote or inicio >= int((r or {}).get("total") or 0):
                    break
        por_status = {sid: c["id"] for c in cfg["colunas"] for sid in c["status"]}
        colunas = [{"id": c["id"], "nome": c["nome"], "categoria": c["categoria"], "tickets": []} for c in cfg["colunas"]]
        indice = {c["id"]: c for c in colunas}
        for t in tickets:
            col = indice.get(por_status.get(t["status_id"], ""))
            if col is not None:  # status fora das colunas do board: o próprio Jira também não mostra
                col["tickets"].append(t)
            self._guardar(t["chave"], t, agora)
        res = {"board": bid, "nome": cfg["nome"], "site": self.site, "sprint": sprint, "colunas": colunas}
        with self._trava:
            self._quadro = (agora + CACHE_QUADRO_S, res)
        return res

    def mover(self, chave: str, coluna: str) -> dict:
        """Leva o ticket para a coluna (id do 1º status dela) pela transição do fluxo; devolve o ticket novo."""
        cfg = self._config_board()
        alvo = next((c for c in cfg["colunas"] if c["id"] == coluna), None)
        if alvo is None:
            raise JiraRecusou("Coluna inexistente no board.")
        r = self._http("GET", f"/rest/api/3/issue/{chave}/transitions", None)
        if r is None:
            raise JiraRecusou(f"{chave} não existe ou não é visível.")
        trans = r.get("transitions") or [] if isinstance(r, dict) else []
        escolhida = next((x for x in trans if str((x.get("to") or {}).get("id")) in alvo["status"]), None)
        if escolhida is None:
            raise JiraRecusou(f"O fluxo do Jira não deixa levar {chave} para “{alvo['nome']}” agora.")
        self._http("POST", f"/rest/api/3/issue/{chave}/transitions", {"transition": {"id": escolhida["id"]}})
        with self._trava:
            self._quadro = None
            self._cache.pop(chave, None)
        novo = self.ticket(chave)
        if novo is None:
            raise JiraRecusou(f"{chave} sumiu depois de mover.")
        return novo

    # --- http --------------------------------------------------------------

    def _http_real(self, metodo: str, caminho: str, corpo: dict | None) -> dict | list | None:
        req = urllib.request.Request(
            self.site + caminho, method=metodo, data=json.dumps(corpo).encode() if corpo is not None else None,
            headers={"Authorization": self._auth, "Accept": "application/json",
                     **({"Content-Type": "application/json"} if corpo is not None else {})},
        )
        try:
            with urllib.request.urlopen(req, timeout=TIMEOUT_S) as r:
                bruto = r.read()
                return json.loads(bruto) if bruto else {}
        except urllib.error.HTTPError as e:
            if e.code == 404:
                return None
            if e.code in (400, 409, 422):
                try:
                    erros = json.loads(e.read() or b"{}")
                    msg = "; ".join((erros.get("errorMessages") or []) + list((erros.get("errors") or {}).values()))
                except ValueError:
                    msg = ""
                raise JiraRecusou(msg or f"Jira recusou ({e.code}).") from None
            raise JiraIndisponivel(f"Jira respondeu {e.code}") from None
        except (urllib.error.URLError, TimeoutError, ValueError) as e:
            raise JiraIndisponivel(f"Jira inacessível: {getattr(e, 'reason', e)}") from None

    def _resumir(self, dados: dict) -> dict:
        f = dados.get("fields") or {}
        status = f.get("status") or {}
        chave = str(dados.get("key") or "")
        return {
            "chave": chave,
            "titulo": str(f.get("summary") or ""),
            "status": str(status.get("name") or ""),
            "status_id": str(status.get("id") or ""),
            # new | indeterminate | done: dá a cor do selo sem depender do nome do status (que é traduzido)
            "categoria": str((status.get("statusCategory") or {}).get("key") or ""),
            "tipo": str((f.get("issuetype") or {}).get("name") or ""),
            "prioridade": str((f.get("priority") or {}).get("name") or ""),
            "responsavel": str((f.get("assignee") or {}).get("displayName") or ""),
            "atualizado": str(f.get("updated") or ""),
            "url": f"{self.site}/browse/{chave}",
        }
