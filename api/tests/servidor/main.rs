//! O contrato do servidor, visto de fora: cada teste sobe o binário e fala com ele por HTTP. É disto que o web, o app e
//! os agentes dependem; se um teste daqui quebra, um cliente já instalado quebra junto.

mod arquivos;
mod artefatos;
mod audio;
mod autenticacao;
mod base;
mod busca;
mod canais;
mod chamadas;
mod equipe;
mod fluxos;
mod jira;
mod memoria;
mod mensagens;
mod pilha;
mod processo;
mod reunioes;
mod tarefas;
mod tempo_real;
