package dev.josev.relay.ui.chamada

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.CallEnd
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MicOff
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.josev.relay.Estado
import dev.josev.relay.RelayViewModel
import dev.josev.relay.chamadas.Chamadas
import dev.josev.relay.chamadas.EstadoChamada
import dev.josev.relay.chamadas.Fase

/** Roda a ação depois de pedir a permissão (se faltar). A ação recebe se ela foi dada. */
@Composable
fun comPermissao(permissao: String, acao: (Boolean) -> Unit): () -> Unit {
    val ctx = LocalContext.current
    val pedir = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission(), acao)
    return { if (ctx.checkSelfPermission(permissao) == PackageManager.PERMISSION_GRANTED) acao(true) else pedir.launch(permissao) }
}

fun textoFase(e: EstadoChamada) = when (e.fase) {
    Fase.OCIOSA -> ""
    Fase.CONECTANDO -> "Conectando…"
    Fase.RECONECTANDO -> "Reconectando…"
    Fase.CONECTADA -> if (e.pessoas.size <= 1) "Só você" else "${e.pessoas.size} pessoas"
}

/** Botão do topo da sala: começa ou entra na chamada. Some onde o servidor não tem chamadas e quando já estou nela. */
@Composable
fun BotaoChamada(vm: RelayViewModel, estado: Estado) {
    val ch by Chamadas.estado.collectAsStateWithLifecycle()
    // Sem permissão entra só ouvindo.
    val entrar = comPermissao(Manifest.permission.RECORD_AUDIO) { vm.entrarNaChamada(estado.sala) }
    val ativas = estado.emChamada ?: return
    if (ch.ativa && ch.sala == estado.sala) return
    val n = ativas[estado.sala] ?: 0
    IconButton(entrar) {
        BadgedBox({ if (n > 0) Badge(containerColor = MaterialTheme.colorScheme.primary, contentColor = MaterialTheme.colorScheme.onPrimary) { Text("$n") } }) {
            Icon(Icons.Filled.Call, when (n) { 0 -> "Começar chamada"; 1 -> "Entrar na chamada, 1 pessoa"; else -> "Entrar na chamada, $n pessoas" },
                tint = if (n > 0) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

/** Chamada em andamento com a tela dela recolhida: tocar reabre. */
@Composable
fun FaixaChamada(vm: RelayViewModel) {
    val ch by Chamadas.estado.collectAsStateWithLifecycle()
    var ultima by remember { mutableStateOf(ch) }
    if (ch.ativa) ultima = ch
    val microfone = comPermissao(Manifest.permission.RECORD_AUDIO) { if (it) Chamadas.alternarMicrofone() }
    AnimatedVisibility(ch.ativa) {
        val e = ultima
        val cores = MaterialTheme.colorScheme
        Row(Modifier.fillMaxWidth().background(cores.primaryContainer).clickable(onClickLabel = "Abrir a chamada", onClick = vm::abrirChamada)
            .padding(start = 16.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Filled.Call, null, tint = cores.primary, modifier = Modifier.size(18.dp))
            Column(Modifier.weight(1f).padding(horizontal = 12.dp, vertical = 8.dp)) {
                Text("Chamada em #${e.titulo}", fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.bodyMedium)
                val quem = e.pessoas.firstOrNull { it.tela != null && !it.eu }
                Text(when { e.compartilhando -> "Compartilhando sua tela"; quem != null -> "${quem.nome} está mostrando a tela"; else -> textoFase(e) },
                    style = MaterialTheme.typography.bodyMedium, color = cores.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            IconButton(microfone, enabled = e.fase == Fase.CONECTADA) {
                Icon(if (e.microfone) Icons.Filled.Mic else Icons.Filled.MicOff, if (e.microfone) "Fechar microfone" else "Abrir microfone",
                    tint = if (e.microfone) cores.onSurface else cores.error)
            }
            IconButton(Chamadas::sair) { Icon(Icons.Filled.CallEnd, "Sair da chamada", tint = cores.error) }
        }
    }
}

/** Link vindo do navegador: confirma antes de abrir o microfone. */
@Composable
fun ConviteChamada(vm: RelayViewModel, estado: Estado, sala: String) {
    val entrar = comPermissao(Manifest.permission.RECORD_AUDIO) { vm.abrirSala(sala); vm.entrarNaChamada(sala) }
    // Só salas que a pessoa vê: um link com nome inventado não cria nada.
    val conhecida = sala == estado.sala || estado.salas.any { it.sala == sala } || estado.canais.any { it.nome == sala && it.legivel }
    if (!conhecida && estado.salas.isEmpty()) return // a lista ainda está chegando
    AlertDialog(
        onDismissRequest = vm::dispensarConvite,
        title = { Text(if (conhecida) "Entrar na chamada de #${estado.tituloDe(sala)}?" else "Sala não encontrada") },
        text = {
            Text(if (conhecida) "Seu microfone abre ao entrar. Se você está nesta chamada pelo navegador, ela passa para o app, e aqui dá para compartilhar a tela."
            else "Você não tem acesso a #$sala com esta conta.")
        },
        confirmButton = { if (conhecida) TextButton(entrar) { Text("Entrar") } },
        dismissButton = { TextButton(vm::dispensarConvite) { Text(if (conhecida) "Agora não" else "Fechar") } },
    )
}
