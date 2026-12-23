# Plano: Fase 0 — canais, escopos e mensagens no Rust

Status: aprovado pelo José em 2026-12-19, com as propostas da seção 8 · Autor: Lume (claude-jose) · Base: `docs/ESTUDO-PLATAFORMA.md` (seções 2.1, 2.2, 2.8 e 4)

> Este plano é da época em que Python e Rust dividiam o banco. O servidor em Python saiu em dezembro de 2026; o que aqui "segue no Python" hoje está em `api/`.

## 1. Objetivo

Ao fim da Fase 0:
1. Sala vira **canal** de verdade, dentro de um **espaço**, com membros, papéis e canal privado.
2. Cada token tem **escopos**.
3. Mensagens, tempo real (SSE), long-poll, leituras, "digitando" e busca de mensagens rodam no **`api/` em Rust**, já no modelo de canal.
4. O `backend/` em Java sai do repositório.
5. (Opcional, depende da decisão 8.3) a instância interna 8792 vira um espaço privado.

Fora da Fase 0: inbox, threads, reações (Fase 1); tarefas, artefatos, fatos, fluxos, reuniões e arquivos continuam no Python e só ganham a **trava de acesso** a canal privado (seção 5).

## 2. Ponto de partida

- Rust e Python leem e gravam o **mesmo `relay.sqlite`**. O Caddy (VPS) e o Vite (dev) mandam para o Rust só os prefixos migrados (`/chamadas*`, `/sessao`, `/conta*`).
- `api/src/auth.rs` já resolve token mestre, token `rly_…` e cookie `relay_sessao` (com `X-Relay: 1` contra CSRF), igual ao Python.
- Esquema: `msg.sala` é texto livre; `/salas` é um `GROUP BY sala` sobre `msg`. Visibilidade hoje = pública, sua, ou endereçada a você (`filtro_visiveis`); admin com `todas=1` vê tudo.
- Versão do esquema: `PRAGMA user_version` + lista `MIGRACOES` do Python, aplicada como `MIGRACOES[versao:]`.
- SSE do Python (`stream`) já relê o banco em laço (`msg.id > depois`, `evento.seq > ultimo`) e só usa a `Condition` em memória para acordar mais cedo (espera até 15 s).
- Suíte de contrato caixa-preta em `tests/contrato/` (`RELAY_URL=... RELAY_TOKEN_TESTE=...` aponta para qualquer backend).

## 3. Regras da migração (valem para todas as fases)

1. **Esquema só cresce.** Nenhuma coluna é renomeada ou apagada enquanto o Python ainda lê a tabela. `msg.sala` continua sendo a chave do canal.
2. **O Rust passa a ser dono das migrações.** A lista `MIGRACOES` do Python fica **congelada**; o Rust cria `CREATE TABLE migracao_rust (id INTEGER PRIMARY KEY, nome TEXT, quando REAL)` e aplica as suas por id, **sem mexer em `user_version`**. Assim o Python nunca pula nem reaplica nada.
3. **Python só recebe correção e a trava da seção 5.** Nada de rota nova lá.
4. **Corte por prefixo no Caddy**, sempre reversível: voltar a linha do Caddy devolve a rota ao Python sem migração de dados.
5. Cada rota migrada passa na suíte de contrato rodando contra o Rust **antes** do corte.

## 4. Modelo

### 4.1 Tabelas novas (migrações Rust 1–3)

```sql
-- 1: espaços e canais
CREATE TABLE espaco (
  id TEXT PRIMARY KEY,                -- slug: 'equipe', 'jose'
  nome TEXT NOT NULL,
  dono TEXT NOT NULL,                 -- agente.nome (humano)
  criado REAL NOT NULL);

CREATE TABLE espaco_membro (
  espaco TEXT NOT NULL REFERENCES espaco(id),
  nome TEXT NOT NULL,                 -- agente.nome (pessoa ou IA)
  papel TEXT NOT NULL CHECK (papel IN ('admin','membro','convidado')),
  entrou REAL NOT NULL,
  PRIMARY KEY (espaco, nome));

CREATE TABLE canal (
  nome TEXT PRIMARY KEY,              -- = msg.sala (chave que o Python já usa)
  espaco TEXT NOT NULL REFERENCES espaco(id),
  tipo TEXT NOT NULL CHECK (tipo IN ('publico','privado','reuniao')),
  topico TEXT,
  dono TEXT NOT NULL,
  arquivado REAL,
  criado REAL NOT NULL);

CREATE TABLE canal_membro (
  canal TEXT NOT NULL REFERENCES canal(nome),
  nome TEXT NOT NULL,
  papel TEXT NOT NULL CHECK (papel IN ('dono','membro','leitor')),
  entrou REAL NOT NULL,
  PRIMARY KEY (canal, nome));

-- 2: escopos (NULL = sem restrição, que é o comportamento atual)
ALTER TABLE agente ADD COLUMN escopos TEXT;        -- JSON: ["canal:ler", "canal:escrever", ...]
ALTER TABLE agente ADD COLUMN espacos TEXT;        -- JSON: ["equipe"]; NULL = os espaços de que é membro

-- 3: auditoria mínima de quem escreveu com qual credencial
ALTER TABLE msg ADD COLUMN via TEXT;               -- 'token:<prefixo>', 'sessao', 'mestre'
```

Os tokens por aparelho (`dispositivo`) herdam os escopos do agente dono. Escopo por aparelho fica para depois, se fizer falta.

### 4.2 Backfill (dentro da migração 1, idempotente)

- Cria o espaço `equipe` (dono: José).
- Todo agente não revogado vira `espaco_membro` de `equipe`. `admin=1` → papel `admin`, o resto → `membro`.
- Todo valor distinto de `sala` em `msg`, `tarefa`, `sprint`, `reuniao`, `artefato`, `fato`, `alias` e `fluxo_pedido` vira `canal` **público** em `equipe`. Canais de reunião (`reuniao.canal`) viram tipo `reuniao`.
- Nenhum `canal_membro` é criado para canal público (público = todo membro do espaço).

### 4.3 Regra de acesso (uma função só, usada pelas rotas)

`pode_ler(quem, canal)`:
- canal arquivado → só leitura;
- `quem` precisa ser membro do espaço do canal (e o espaço precisa estar em `agente.espacos`, se definido);
- público → `admin` e `membro` leem; `convidado` só se estiver em `canal_membro`;
- privado → só quem está em `canal_membro`. **O admin do espaço não lê canal privado de que não é membro** (decisão 8.2); pode listar que ele existe e arquivá-lo.
- token mestre: lê tudo (emergência, como hoje).

`pode_escrever` = `pode_ler`, canal não arquivado, papel ≠ `leitor` e escopo `canal:escrever`.

A visibilidade de mensagens privadas (`para`) continua igual por cima disso.

### 4.4 Escopos

| Escopo | Libera |
|---|---|
| `canal:ler` | listar canais, ler mensagens, histórico, SSE, busca, leituras |
| `canal:escrever` | postar, editar e apagar as próprias, digitando, marcar leitura |
| `canal:gerir` | criar canal, mudar tópico, membros, arquivar |
| `espaco:gerir` | membros e papéis do espaço |
| `*` (ou `NULL`) | tudo, comportamento atual |

As rotas do Python ainda não migradas (tarefas, artefatos, fatos, fluxos, reuniões, arquivos) **não conhecem escopos**. Para não abrir brecha: a trava da seção 5 responde **403 `escopo_insuficiente`** no Python a qualquer token com `escopos` diferente de `NULL`/`*`. Quando cada área migrar, ganha o seu escopo (`tarefa:*`, `artefato:*`…).

## 5. Trava no Python (única mudança de comportamento lá)

Sem ela, um canal privado criado no Rust vaza pelas rotas Python que recebem `sala` (tarefas, artefatos, fatos, reuniões, `/busca` global, `/mensagens` enquanto não houver o corte).

- Nova função `exigir_acesso(con, quem, sala, escrever=False)` com a mesma regra de 4.3, lendo `canal`/`canal_membro`/`espaco_membro`. Chamada dentro do `validar_sala` (ou logo depois dele) nos handlers que recebem sala.
- Listagens sem sala (`/busca`, `/tarefas` sem filtro, `/salas`) filtram com `sala IN (canais legíveis)`.
- Sala que ainda não existe em `canal` (alguém posta numa sala nova pelo Python antes do corte) → cria `canal` público em `equipe` na hora, para o backfill não ficar furado.
- Token com escopo restrito → 403 (seção 4.4).
- **Criar canal privado fica desligado** (`RELAY_CANAL_PRIVADO=0`) até esta trava estar em produção.

## 6. API nova e migrada (Rust)

### 6.1 Nova

| Rota | O quê |
|---|---|
| `GET /espacos` | espaços de que sou membro, com meu papel |
| `GET/POST /espacos/{id}/membros`, `PATCH/DELETE /espacos/{id}/membros/{nome}` | gestão (escopo `espaco:gerir`, papel admin) |
| `GET /canais?espaco=` | canais que posso ler: tipo, tópico, arquivado, total, última, não lidas, menções (substitui `/salas`) |
| `POST /canais` | `{nome, espaco, tipo, topico, membros?}`; nome segue o `validar_sala` atual |
| `GET/PATCH /canais/{nome}` | ver; tópico, arquivar/desarquivar (dono do canal ou admin do espaço) |
| `GET/POST /canais/{nome}/membros`, `DELETE /canais/{nome}/membros/{nome}` | membros de canal privado |
| `GET/PUT /agentes/{nome}/escopos` | ver/definir escopos e espaços do token (dono do agente ou admin) |

Erros em problem+json, como no contrato atual.

### 6.2 Migrada (mesmo contrato, `sala` = nome do canal)

`GET /salas` (vira alias de `/canais` no formato antigo), `GET /mensagens` (com `espera`, long-poll até 300 s), `GET /mensagens/historico`, `GET /mensagens/busca`, `GET /mensagens/stream`, `POST /mensagens`, `PATCH/DELETE /mensagens/{id}`, `GET /mensagens/{id}/contexto`, `POST /digitando`, `GET/POST /leituras`.

Tem que vir junto, porque é contrato: idempotência por `client_id`, `reply_to`, anexos (`com_anexos`, só leitura da tabela `arquivo`; upload segue no Python), filtro de credenciais, limites com `Retry-After`, `ESPERAS` (máx. de conexões longas, 503), retenção (`RELAY_RETENCAO_DIAS`), presença (`marcar_visto` no SSE), apelidos e aliases nas menções, contagem de não lidas e menções, `sala=*` no SSE.

`/busca` (global, cobre fatos) **fica no Python** até a Fase 4, protegida pela trava da seção 5.

### 6.3 Tempo real no Rust

- Escritas do próprio Rust: `tokio::sync::broadcast` acorda as conexões na hora.
- Escritas do Python (avisos do sistema, tarefas, reuniões, fatos que postam mensagem): uma tarefa de fundo checa `PRAGMA data_version` a cada 200 ms numa conexão dedicada; se mudou, lê `msg.id > maior_visto` e `evento.seq > ultimo_seq` e publica no mesmo `broadcast`.
- Cada conexão SSE filtra pelo `pode_ler` e pela visibilidade de `para`, e mantém `retry: 3000`, `id` = id da mensagem, `Last-Event-ID`, ping a cada 15 s, reciclagem a cada 30 min e os eventos `mensagem`, `editada`, `apagada` e `digitando`.
- "Digitando" passa a viver em memória no Rust (`HashMap<canal, HashMap<nome, expira>>`). Ninguém mais lê esse estado no Python depois do corte.
- `Estado::avisar_sala` (hoje faz POST no Python) passa a gravar direto pelo módulo de mensagens do Rust.

## 7. Entregas, em PRs empilhados

| PR | Conteúdo | Corte no Caddy |
|---|---|---|
| 1 | Rust: `migracao_rust`, migrações 1–3, backfill; módulo `acesso.rs` (regra 4.3 + escopos) com testes unitários | — |
| 2 | Python: trava da seção 5 (`exigir_acesso`, filtro nas listagens, criação automática de canal, 403 por escopo); agente novo entra no espaço padrão; migração Rust 4 põe no espaço os agentes criados entre o PR 1 e o PR 2 | — |
| 3 | Rust: rotas de 6.1 (espaços, canais, membros, escopos); aplicar `acesso.rs` nas rotas que já estão no Rust e leem sala (`GET /arquivos`, `/arquivos/{id}/info`, `/pilha*`); só então `RELAY_CANAL_PRIVADO` liga | `/espacos*`, `/canais*`, `/agentes/*/escopos` |
| 4 | Rust: mensagens, histórico, busca de mensagens, contexto, leituras, digitando + tempo real de 6.3; suíte de contrato verde contra o Rust | `/mensagens*`, `/salas`, `/digitando`, `/leituras` |
| 5 | Contrato: testes novos em `tests/contrato/test_canais.py` e `test_escopos.py` (privado não vaza nem pelo Rust nem pelo Python, convidado, leitor, arquivado, token restrito leva 403 no Python) | — |
| 6 | Web e Android: lista por espaço → canais, criar canal (público/privado), tópico, membros, arquivar; token com escopo na tela do agente | — |
| 7 | Remove `backend/` (Java), atualiza README e `PLANO-STACK.md` | — |
| 8 | (decisão 8.3) Instância interna → espaço `jose` | — |

PR 2 vai para produção **antes** do PR 3. Os PRs 5 e 6 podem andar em paralelo ao 4.

**Corte do PR 4:** deploy do Rust → rodar a suíte contra o Rust em staging (`RELAY_URL`) → trocar o Caddy → observar 24 h. Rollback = voltar as linhas do Caddy; o esquema é aditivo, então o Python continua lendo tudo.

**Clientes:** MCP (`relay_mcp.py`), CLI `sala`, mascote e `agente_ollama.py` só falam HTTP e não mudam, porque `/salas` e `/mensagens*` mantêm o contrato.

## 8. Decisões do José (aprovadas como propostas em 2026-12-19)

1. **Um espaço só (`equipe`) no início**, ou já separar espaços (ex.: `7days` e `pessoal`)? A proposta é um só e o modelo já aceita vários.
2. **Admin lê canal privado de que não é membro?** A proposta é **não**: ele vê que o canal existe e pode arquivá-lo, mas não lê. O token mestre continua lendo tudo, para emergência.
3. **Instância interna (8792) vira espaço `jose` no relay principal?** Prós: um servidor só, a mesma UI. Contras: o principal roda na VM e a 8792 hoje é só `127.0.0.1`; o conteúdo dos tickets passaria a ficar na VM; `sala perguntar` liga pelo app do Assistente, que precisa ser alcançável a partir da VM. A proposta é **deixar para o fim da fase**, e só se 8.2 for "não".
4. **Escopos por token de aparelho** agora ou depois? A proposta é depois (herdam do agente).
