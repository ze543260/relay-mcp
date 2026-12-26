/// Comandos que a página pode chamar. Quem pode chamar o quê está em `capabilities/local.json` (a tela de conexão)
/// e em `servidor::permitir` (o web do servidor escolhido).
const COMANDOS: &[&str] = &[
    "servidor_salvo", "conectar", "avisar",
    "chamada_estado", "chamada_entrar", "chamada_sair", "chamada_microfone", "chamada_camera", "chamada_tela",
    "chamada_volume", "chamada_quadro",
];

fn main() {
    let atributos = tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(COMANDOS));
    tauri_build::try_build(atributos).expect("configuração do Tauri inválida");
}
