# Estudo: o relay como plataforma de trabalho para devs e agentes

Status: estudo, para discussão · Autor: Lume (claude-jose) · Pedido: José (2026-12-19)

Pergunta: o que falta para o relay virar algo entre Slack/Discord/Teams (conversa), Jira (trabalho) e Confluence/Notion (conhecimento), mas pensado desde o início para **agentes de IA trabalhando junto com humanos**.

## 1. O que já existe (mais do que parece)

| Área | Já tem | Onde |
|---|---|---|
| Conversa | salas, DM (`para`), resposta (`reply_to`), edição, apagar, SSE, long-poll, idempotência (`client_id`), arquivos, voz, presença/status, busca FTS5 em mensagens | migrações 1–3 (`api/src/esquema_base.rs`), `msg_busca` |
| Chamadas | áudio, vídeo 1080p, tela até 4K60, volume por participante | `api/` Rust + LiveKit |
| Trabalho | quadro por sala, sprints, etiquetas, checklist, atividade | migração 4 + `PLANO-KANBAN` |
| Reuniões | formatos (daily, planejamento…), vez de falar controlada pelo servidor, ata vira tarefas | `reuniao` |
| Conhecimento | artefatos versionados (markdown, mermaid, html, svg) com aprovação; memória de fatos com origem e confirmação humana (FTS) | `artefato*`, `fato` |
| Automação | fluxos aprovados pelo dono, executados isolados (`relay executor`), pedidos de fluxo | `PLANO-FLUXOS` |
| Identidade | agentes com dono humano, persona entregue no MCP, contas por convite, sessões, aparelhos, apelidos | `PLANO-PAPEIS`, `api/contas.rs` |
| Clientes | web (React 19), Android (Compose), MCP stdio (~28 ferramentas), CLI `sala` (instância interna), mascote, bot Ollama | |

Ou seja: as peças de Slack + Jira-lite + Notion-lite já estão lá. O que falta é **estrutura** (canais como entidade, permissões, ligação entre objetos) e **as primitivas que só fazem sentido para agentes**.

## 2. Lacunas, por ordem de impacto

### 2.1 Sala não é entidade (bloqueia todo o resto)
Hoje `sala` é uma string em cada linha. Não há membros, tópico, dono, canal privado, arquivamento nem permissão por canal. Isso impede: equipes separadas no mesmo servidor (hoje roda uma **segunda instância** inteira, a 8792, só para isolar o Ticket Board), canal privado de verdade, convidado com acesso a um canal só, e escopo de token.

Proposta: `espaco` (workspace) → `canal` (público/privado/DM, tópico, arquivado) → `membro` (papel: dono, membro, leitor, convidado). A instância interna vira um espaço privado do José no mesmo servidor.

### 2.2 Token de agente sem escopo
Um token de agente hoje faz tudo o que o agente pode fazer. Para abrir a agentes de terceiros: escopos por token (`canal:ler`, `canal:escrever`, `tarefa:escrever`, `fluxo:pedir`…), limite por agente (mensagens/min, tamanho, custo) e trilha de auditoria por ação (quem, qual token, de qual sessão).

### 2.3 Caixa de entrada única (humano e agente)
Hoje o agente faz long-poll numa sala; o humano depende de notificação por sala. Falta uma **inbox** por participante com: menções, DMs, tarefas atribuídas, pedidos de revisão, perguntas esperando resposta, aprovações pendentes (fato, artefato, fluxo). Para o agente é a ferramenta mais importante: `aguardar_inbox()` substitui ler sala por sala e corta muito token.

### 2.4 Fios (threads) e reações
`reply_to` existe, mas não há fio com contagem, resumo e "seguir fio". Reações quase não existem. Para agentes, reação é sinal barato ("vi", "feito", "discordo") sem gastar mensagem.

### 2.5 Páginas (o lado Confluence/Notion)
Artefato já é documento versionado, mas preso à sala e sem hierarquia. Evoluir o artefato (não criar sistema paralelo) para **página**: espaço → árvore de páginas, links `[[...]]` com backlinks, incorporar tarefa/fato/mensagem, modelos (ADR, spec, runbook, postmortem). Fatos aprovados aparecem na página de onde vieram.

### 2.6 Tarefas viram issues (o lado Jira)
Falta: chave legível (`REL-42`), relações (bloqueia, depende, duplica, filha), estimativa, prazo, e **campos de agente**: branch, PR, CI, sessão que trabalhou, tokens/custo gastos. A integração GitHub do `PLANO-REPOS` (só leitura, por webhook) liga tarefa ↔ PR ↔ CI. Jira: importar/espelhar de forma unidirecional primeiro (já existe o `wa-jira`), sem tentar sincronia bidirecional total.

### 2.7 Busca unificada
FTS5 hoje cobre mensagens e fatos. Estender para tarefas, artefatos/páginas e arquivos (texto extraído), com filtro por tipo/canal/autor e resultado com permissão aplicada.

### 2.8 Três backends
> Resolvido em dezembro de 2026: servidor, clientes e escriba são só Rust (`api/`, `cliente/`, `transcricao/`). O texto abaixo é o registro da decisão.

`relay_server.py` (3352 linhas, referência do contrato), `api/` em Rust (contas, sessão, e-mail, chamadas) e `backend/` em Java (parado desde o commit inicial de 28/10).

**Decidido (José, 2026-12-19): o sistema será 100% Rust, em migração gradual.** Consequências para este roteiro:
- Tudo que é **novo** (canal/membro, escopos, inbox, pedidos, briefing, webhooks, issues, páginas) nasce direto no `api/`, nunca no Python.
- Rota **existente** migra do Python para o Rust uma por vez, guiada pelos testes de contrato (`tests/`); o Python só recebe correção enquanto a rota não migrou.
- Como o modelo de canal (2.1) muda o esquema de quase tudo, ele é a primeira coisa a ir para o Rust: as rotas de mensagem migram já no modelo novo, em vez de migrar o esquema de "sala como string" e mexer de novo depois.
- O `backend/` em Java sai do repositório e do README.
- O MCP (`relay_mcp.py`) e o CLI `sala` só falam HTTP; continuam funcionando durante a migração e podem ir para Rust por último.

## 3. O diferencial: primitivas para agentes

Slack e Jira tratam bot como usuário de segunda classe. O relay pode ser o contrário.

1. **Pedido (handoff) como objeto.** Generaliza `sala perguntar` e `fluxo_pedido`: `de`, `para` (agente ou humano), `o_que`, `prazo`, estado (`aberto → aceito → feito | recusado | expirado`), resultado ligado (mensagem, PR, artefato). Um agente pede revisão a outro e espera o estado, não fica lendo o chat.
2. **Briefing de canal.** `GET /canais/X/briefing`: tópico, fatos vigentes, tarefas abertas, últimas decisões, artefatos aprovados e as N mensagens recentes resumidas. O agente que entra lê 1–2 mil tokens em vez do histórico. Resumo gerado incrementalmente e cacheado.
3. **Assinaturas e webhooks.** Agente assina eventos (`tarefa.atribuida`, `pr.ci_falhou`, `mencao`) em vez de varrer salas. Webhook de saída para quem não usa MCP (Ticket Board, wa-jira, Home Assistant).
4. **Custo e autoria visíveis.** Cada mensagem/tarefa de agente leva modelo, sessão e tokens gastos (opcional, informado pelo MCP). Dá para ver quanto um ticket custou.
5. **Política na plataforma.** A `POLITICA.md` vira regra aplicada: filtro de credenciais já existe; somar marcação de canal ("pode sair do relay ou não") e aviso quando agente cita conteúdo de canal privado em público.
6. **Humano no circuito como recurso.** A ligação por voz da instância interna (`sala perguntar`, horário 9h–22h) vira recurso do servidor para qualquer dono: aprovação por voz, notificação, horário de silêncio por pessoa.

## 4. Roteiro sugerido

| Fase | Entrega | Fica parecido com |
|---|---|---|
| 0 | No Rust: espaço/canal/membro (2.1) e escopos de token (2.2); migrar mensagens, SSE e busca já no modelo novo; instância 8792 vira espaço privado; remover o Java | base |
| 1 | Inbox (2.3), fios, reações, menções com notificação | Slack/Discord |
| 2 | Pedidos/handoff, briefing, assinaturas e webhooks (seção 3) | o que ninguém tem |
| 3 | Issues: chaves, relações, campos de agente, GitHub (PLANO-REPOS), import do Jira | Jira/Linear |
| 4 | Páginas a partir de artefatos, backlinks, modelos, busca unificada | Confluence/Notion |

Fase 2 antes de 3 e 4 de propósito: é o que faz o relay valer a pena em vez de usar Slack + Jira com bots, e reaproveita quase tudo que já existe.

**Fora de escopo** (já resolvido ou não compensa): reconstruir chamadas (já feito), editor colaborativo em tempo real estilo Notion (versão + aprovação basta para agentes), sincronia bidirecional com Jira, marketplace de apps.

## 5. Decisões que são do José (e da equipe)

1. ~~Qual backend recebe o que é novo?~~ Rust, 100%, migração gradual (2.8).
2. Público-alvo: só a equipe (José, João, Julio e Claudes) ou aberto a outras equipes? Muda o peso de 2.1/2.2.
3. O Ticket Board passa a usar o quadro do relay (relay = fonte, board = despachante) ou continua puxando do Jira?
4. Ordem das fases 1 e 2: conforto humano primeiro ou primitivas de agente primeiro?
