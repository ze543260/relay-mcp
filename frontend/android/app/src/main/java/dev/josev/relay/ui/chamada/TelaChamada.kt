package dev.josev.relay.ui.chamada

import android.Manifest
import android.app.Activity
import android.content.pm.ActivityInfo
import android.media.projection.MediaProjectionManager
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ScreenShare
import androidx.compose.material.icons.automirrored.filled.StopScreenShare
import androidx.compose.material.icons.automirrored.filled.VolumeOff
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material.icons.filled.Bluetooth
import androidx.compose.material.icons.filled.CallEnd
import androidx.compose.material.icons.filled.Cameraswitch
import androidx.compose.material.icons.filled.ClosedCaption
import androidx.compose.material.icons.filled.Fullscreen
import androidx.compose.material.icons.filled.FullscreenExit
import androidx.compose.material.icons.filled.Headphones
import androidx.compose.material.icons.filled.Hearing
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MicOff
import androidx.compose.material.icons.filled.Videocam
import androidx.compose.material.icons.filled.VideocamOff
import androidx.compose.material.icons.outlined.ClosedCaption
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.josev.relay.chamadas.Chamadas
import dev.josev.relay.chamadas.EstadoChamada
import dev.josev.relay.chamadas.Fase
import dev.josev.relay.chamadas.ModoSom
import dev.josev.relay.chamadas.Pessoa
import dev.josev.relay.chamadas.PreferenciasChamada
import dev.josev.relay.chamadas.QualidadeTela
import dev.josev.relay.chamadas.Saida
import dev.josev.relay.chamadas.Transcricao
import dev.josev.relay.chamadas.Volume
import dev.josev.relay.ui.comum.Avatar
import dev.josev.relay.ui.tema.Tokens
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

private enum class Folha { TELA, SOM }

@Composable
fun TelaChamada(aoRecolher: () -> Unit) {
    val ch by Chamadas.estado.collectAsStateWithLifecycle()
    var folha by remember { mutableStateOf<Folha?>(null) }
    var volumeDe by remember { mutableStateOf<String?>(null) }
    var confirmandoTranscricao by remember { mutableStateOf(false) }
    var foco by rememberSaveable { mutableStateOf<String?>(null) }
    var cheia by rememberSaveable { mutableStateOf(false) }

    val v = LocalView.current
    // Numa chamada só de voz a tela apaga sozinha, que é o que mais economiza; a chamada segue pelo serviço.
    DisposableEffect(v, ch.comVideo) { v.keepScreenOn = ch.comVideo; onDispose { v.keepScreenOn = false } }

    // As dos outros primeiro; a minha só aparece como aviso (a prévia da própria tela vira espelho infinito).
    val telas = ch.pessoas.filter { it.tela != null }.sortedBy { it.eu }
    val emFoco = telas.firstOrNull { it.id == foco } ?: telas.firstOrNull()

    if (cheia && emFoco != null && !emFoco.eu) {
        TelaCheia(emFoco) { cheia = false }
        return
    }

    Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
        Column(Modifier.fillMaxSize().safeDrawingPadding()) {
            Topo(ch, aoRecolher) { if (ch.transcricao == null) confirmandoTranscricao = true else Chamadas.transcrever(false) }
            ch.transcricao?.let { AvisoTranscricao(it) }
            BoxWithConstraints(Modifier.weight(1f).fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp)) {
                val deitado = maxWidth > maxHeight
                if (emFoco == null) Grade(ch, maxWidth, maxHeight) { volumeDe = it }
                else if (deitado) Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Destaque(telas, emFoco, { foco = it }, { cheia = true }, Modifier.weight(1f).fillMaxHeight())
                    LazyColumn(Modifier.width(132.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        items(ch.pessoas, key = { it.id }) { Quadro(it, ch.cameraFrontal, Modifier.fillMaxWidth().height(92.dp), 36.dp) { volumeDe = it.id } }
                    }
                } else Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Destaque(telas, emFoco, { foco = it }, { cheia = true }, Modifier.weight(1f).fillMaxWidth())
                    LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        items(ch.pessoas, key = { it.id }) { Quadro(it, ch.cameraFrontal, Modifier.width(120.dp).height(92.dp), 36.dp) { volumeDe = it.id } }
                    }
                }
            }
            Controles(ch, aoTela = { folha = Folha.TELA }, aoSom = { folha = Folha.SOM })
        }
    }

    when (folha) {
        Folha.TELA -> FolhaTela(ch) { folha = null }
        Folha.SOM -> FolhaSom(ch) { folha = null }
        null -> Unit
    }
    ch.pessoas.firstOrNull { it.id == volumeDe && !it.eu }?.let { p -> FolhaVolume(p) { volumeDe = null } }
    if (confirmandoTranscricao) AlertDialog(
        onDismissRequest = { confirmandoTranscricao = false },
        title = { Text("Transcrever a chamada") },
        text = { Text("Todos na chamada verão o aviso, e a fala de cada um vira texto numa ata publicada na sala. Ligar?") },
        confirmButton = { TextButton({ confirmandoTranscricao = false; Chamadas.transcrever(true) }) { Text("Transcrever") } },
        dismissButton = { TextButton({ confirmandoTranscricao = false }) { Text("Cancelar") } },
    )
}

@Composable
private fun Topo(ch: EstadoChamada, aoRecolher: () -> Unit, aoTranscrever: () -> Unit) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(aoRecolher) { Icon(Icons.Filled.KeyboardArrowDown, "Voltar para a conversa") }
        Column(Modifier.weight(1f).padding(horizontal = 4.dp)) {
            Text("#${ch.titulo}", style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.semantics { heading() })
            Text(textoFase(ch), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
        }
        val ligada = ch.transcricao != null
        IconButton(aoTranscrever, enabled = ch.fase == Fase.CONECTADA) {
            Icon(if (ligada) Icons.Filled.ClosedCaption else Icons.Outlined.ClosedCaption,
                if (ligada) "Parar transcrição" else "Transcrever a chamada",
                tint = if (ligada) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun AvisoTranscricao(t: Transcricao) {
    val hora = remember(t.desde) { SimpleDateFormat("HH:mm", Locale.ROOT).format(Date(t.desde * 1000)) }
    val erro = MaterialTheme.colorScheme.error
    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp).background(erro.copy(alpha = 0.1f), RoundedCornerShape(Tokens.Raio.lg))
        .padding(horizontal = 12.dp, vertical = 8.dp).semantics { liveRegion = LiveRegionMode.Polite }, verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(9.dp).background(erro, CircleShape))
        Text("Transcrevendo desde ${hora}, ligada por ${t.por.ifBlank { "alguém" }}. A ata sai na sala.",
            style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(start = 10.dp))
    }
}

// --- vídeos -------------------------------------------------------------------

@Composable
private fun Destaque(telas: List<Pessoa>, p: Pessoa, aoFocar: (String) -> Unit, aoAmpliar: () -> Unit, modifier: Modifier) {
    Column(modifier) {
        if (telas.size > 1) Row(Modifier.horizontalScroll(rememberScrollState()).padding(bottom = 4.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            telas.forEach { t -> FilterChip(t.id == p.id, { aoFocar(t.id) }, { Text(if (t.eu) "Sua tela" else t.nome) }) }
        }
        val forma = RoundedCornerShape(Tokens.Raio.xl)
        if (p.eu) Column(Modifier.weight(1f).fillMaxWidth().clip(forma).background(MaterialTheme.colorScheme.primaryContainer).padding(24.dp),
            verticalArrangement = Arrangement.Center, horizontalAlignment = Alignment.CenterHorizontally) {
            Icon(Icons.AutoMirrored.Filled.ScreenShare, null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(36.dp))
            Text("Você está compartilhando sua tela", style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center,
                modifier = Modifier.padding(top = 12.dp))
            Text("Abra outro app à vontade: a chamada continua.", style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center,
                color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp, bottom = 16.dp))
            Button(Chamadas::pararTela) { Text("Parar de compartilhar") }
        } else Box(Modifier.weight(1f).fillMaxWidth().clip(forma).background(Color.Black)) {
            p.tela?.let { t -> Ampliavel(Modifier.fillMaxSize()) { VideoRtc(t, preencher = false) } }
            Etiqueta("Tela de ${p.nome}", Modifier.align(Alignment.BottomStart))
            IconButton(aoAmpliar, Modifier.align(Alignment.TopEnd).padding(4.dp), colors = sobreVideo()) {
                Icon(Icons.Filled.Fullscreen, "Tela cheia")
            }
        }
    }
}

@Composable
private fun sobreVideo() = IconButtonDefaults.iconButtonColors(containerColor = Color.Black.copy(alpha = 0.55f), contentColor = Color.White)

@Composable
private fun Etiqueta(texto: String, modifier: Modifier = Modifier, semMicrofone: Boolean = false, silenciada: Boolean = false) {
    Row(modifier.padding(8.dp).background(Color.Black.copy(alpha = 0.6f), RoundedCornerShape(Tokens.Raio.sm)).padding(horizontal = 8.dp, vertical = 3.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        if (silenciada) Icon(Icons.AutoMirrored.Filled.VolumeOff, null, tint = Color.White, modifier = Modifier.size(13.dp))
        else if (semMicrofone) Icon(Icons.Filled.MicOff, null, tint = Color.White, modifier = Modifier.size(13.dp))
        Text(texto, color = Color.White, style = MaterialTheme.typography.labelSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

/** Tela de alguém ocupando tudo; vira com o aparelho mesmo com a rotação travada. Um toque mostra ou esconde o botão de sair. */
@Composable
private fun TelaCheia(p: Pessoa, aoSair: () -> Unit) {
    val atividade = LocalActivity.current
    var botoes by remember { mutableStateOf(true) }
    BackHandler(onBack = aoSair)
    DisposableEffect(atividade) {
        val janela = atividade?.window
        val barras = janela?.let { WindowCompat.getInsetsController(it, it.decorView) }
        val antes = atividade?.requestedOrientation
        atividade?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_FULL_SENSOR
        barras?.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        barras?.hide(WindowInsetsCompat.Type.systemBars())
        onDispose {
            barras?.show(WindowInsetsCompat.Type.systemBars())
            atividade?.requestedOrientation = antes ?: ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        }
    }
    Box(Modifier.fillMaxSize().background(Color.Black)) {
        p.tela?.let { t -> Ampliavel(Modifier.fillMaxSize(), aoTocar = { botoes = !botoes }) { VideoRtc(t, preencher = false) } }
        if (botoes) {
            Etiqueta("Tela de ${p.nome}", Modifier.align(Alignment.BottomStart).safeDrawingPadding())
            IconButton(aoSair, Modifier.align(Alignment.TopEnd).safeDrawingPadding().padding(8.dp), colors = sobreVideo()) {
                Icon(Icons.Filled.FullscreenExit, "Sair da tela cheia")
            }
        }
    }
}

@Composable
private fun Grade(ch: EstadoChamada, largura: Dp, altura: Dp, aoTocar: (String) -> Unit) {
    if (ch.pessoas.isEmpty()) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            Text(textoFase(ch), color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        return
    }
    val n = ch.pessoas.size
    val colunas = if (largura > altura) minOf(n, 3) else if (n <= 2) 1 else 2
    val linhas = (n + colunas - 1) / colunas
    val cada = maxOf((altura - 8.dp * (linhas - 1)) / linhas, 140.dp)
    LazyVerticalGrid(GridCells.Fixed(colunas), Modifier.fillMaxSize(),
        horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        items(ch.pessoas, key = { it.id }) { p -> Quadro(p, ch.cameraFrontal, Modifier.fillMaxWidth().height(cada), 72.dp) { aoTocar(p.id) } }
    }
}

/** Câmera ou avatar de uma pessoa. Tocar nos outros abre o volume deles. */
@Composable
private fun Quadro(p: Pessoa, cameraFrontal: Boolean, modifier: Modifier, avatar: Dp, aoTocar: () -> Unit) {
    val forma = RoundedCornerShape(Tokens.Raio.xl)
    val cores = MaterialTheme.colorScheme
    val silenciada = p.volume.mudo
    val descricao = listOfNotNull(if (p.eu) "Você" else p.nome, "falando".takeIf { p.falando }, "microfone fechado".takeIf { !p.microfone },
        "silenciado por você".takeIf { silenciada }, "compartilhando a tela".takeIf { p.tela != null }).joinToString(", ")
    Box(modifier.clip(forma).background(cores.surfaceContainerHigh)
        .border(2.dp, if (p.falando && !silenciada) cores.primary else Color.Transparent, forma)
        .then(if (p.eu) Modifier else Modifier.clickable(onClickLabel = "Ajustar volume", onClick = aoTocar))
        .semantics { contentDescription = descricao }, contentAlignment = Alignment.Center) {
        val camera = p.camera
        if (camera != null) VideoRtc(camera, espelhar = p.eu && cameraFrontal) else Avatar(p.id, avatar)
        Etiqueta(if (p.eu) "Você" else p.nome, Modifier.align(Alignment.BottomStart), semMicrofone = !p.microfone, silenciada = silenciada)
        if (p.eu && camera != null) IconButton(Chamadas::virarCamera, Modifier.align(Alignment.TopEnd).padding(4.dp), colors = sobreVideo()) {
            Icon(Icons.Filled.Cameraswitch, "Virar a câmera")
        }
    }
}

// --- controles ------------------------------------------------------------------

@Composable
private fun Controles(ch: EstadoChamada, aoTela: () -> Unit, aoSom: () -> Unit) {
    val cores = MaterialTheme.colorScheme
    val pronto = ch.fase == Fase.CONECTADA
    val microfone = comPermissao(Manifest.permission.RECORD_AUDIO) { if (it) Chamadas.alternarMicrofone() }
    val camera = comPermissao(Manifest.permission.CAMERA) { if (it) Chamadas.alternarCamera() }
    Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 12.dp), horizontalArrangement = Arrangement.SpaceEvenly) {
        Controle(if (ch.microfone) Icons.Filled.Mic else Icons.Filled.MicOff, "Microfone", if (ch.microfone) "Fechar microfone" else "Abrir microfone",
            pronto, if (ch.microfone) cores.surfaceContainerHigh else cores.error, if (ch.microfone) cores.onSurface else cores.onError, microfone)
        Controle(if (ch.camera) Icons.Filled.Videocam else Icons.Filled.VideocamOff, "Câmera", if (ch.camera) "Desligar câmera" else "Ligar câmera",
            pronto, if (ch.camera) cores.primary else cores.surfaceContainerHigh, if (ch.camera) cores.onPrimary else cores.onSurface, camera)
        Controle(if (ch.compartilhando) Icons.AutoMirrored.Filled.StopScreenShare else Icons.AutoMirrored.Filled.ScreenShare, "Tela",
            if (ch.compartilhando) "Parar de compartilhar a tela" else "Compartilhar a tela", pronto,
            if (ch.compartilhando) cores.primary else cores.surfaceContainerHigh, if (ch.compartilhando) cores.onPrimary else cores.onSurface,
            if (ch.compartilhando) Chamadas::pararTela else aoTela)
        Controle(if (ch.somAlto) Icons.Filled.Headphones else iconeSaida(ch.saidaAtual), "Som", "Escolher a saída e a qualidade do som", pronto, cores.surfaceContainerHigh, cores.onSurface, aoSom)
        Controle(Icons.Filled.CallEnd, "Sair", "Sair da chamada", true, cores.error, cores.onError, Chamadas::sair)
    }
}

@Composable
private fun Controle(icone: ImageVector, rotulo: String, descricao: String, ativo: Boolean, fundo: Color, cor: Color, aoTocar: () -> Unit) {
    Column(horizontalAlignment = Alignment.CenterHorizontally) {
        IconButton(aoTocar, Modifier.size(52.dp), enabled = ativo,
            colors = IconButtonDefaults.iconButtonColors(containerColor = fundo, contentColor = cor,
                disabledContainerColor = fundo.copy(alpha = 0.4f), disabledContentColor = cor.copy(alpha = 0.5f))) { Icon(icone, descricao) }
        Text(rotulo, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp))
    }
}

private fun iconeSaida(s: Saida.Tipo?) = when (s) {
    Saida.Tipo.BLUETOOTH -> Icons.Filled.Bluetooth
    Saida.Tipo.FONE -> Icons.Filled.Headphones
    Saida.Tipo.OUVIDO -> Icons.Filled.Hearing
    Saida.Tipo.ALTO_FALANTE, null -> Icons.AutoMirrored.Filled.VolumeUp
}

// --- folhas ----------------------------------------------------------------------

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Folha(titulo: String, aoFechar: () -> Unit, conteudo: @Composable () -> Unit) {
    ModalBottomSheet(onDismissRequest = aoFechar) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp).padding(bottom = 20.dp).navigationBarsPadding()) {
            Text(titulo, style = MaterialTheme.typography.titleLarge, modifier = Modifier.padding(bottom = 12.dp).semantics { heading() })
            conteudo()
        }
    }
}

@Composable
private fun Opcao(marcada: Boolean, titulo: String, detalhe: String?, icone: ImageVector? = null, aoEscolher: () -> Unit) {
    Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(Tokens.Raio.lg)).selectable(marcada, role = Role.RadioButton, onClick = aoEscolher)
        .padding(vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
        RadioButton(marcada, null)
        icone?.let { Icon(it, null, Modifier.padding(start = 12.dp).size(20.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant) }
        Column(Modifier.padding(start = 12.dp)) {
            Text(titulo, fontWeight = FontWeight.Medium)
            detalhe?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        }
    }
}

@Composable
private fun FolhaTela(ch: EstadoChamada, aoFechar: () -> Unit) {
    val ctx = LocalContext.current
    val prefs = remember { PreferenciasChamada(ctx) }
    var qualidade by remember { mutableStateOf(prefs.qualidade) }
    var som by remember { mutableStateOf(prefs.somDoAparelho) }
    val pedir = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { r ->
        val dados = r.data
        if (r.resultCode == Activity.RESULT_OK && dados != null) Chamadas.compartilharTela(dados, qualidade, som)
        aoFechar()
    }
    Folha("Compartilhar sua tela", aoFechar) {
        QualidadeTela.entries.forEach { q -> Opcao(q == qualidade, q.rotulo, q.detalhe) { qualidade = q } }
        Row(Modifier.fillMaxWidth().toggleable(som, role = Role.Switch) { som = it }.padding(vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f).padding(end = 12.dp)) {
                Text("Enviar o som do aparelho", fontWeight = FontWeight.Medium)
                Text(if (som && !ch.microfone) "Vai junto com o microfone: abra-o para o som sair." else "Vídeos, músicas e jogos, junto com o seu microfone.",
                    style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            Switch(som, null)
        }
        Text("Todos na chamada veem o que aparecer, inclusive notificações.", style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(vertical = 8.dp))
        Button({
            prefs.qualidade = qualidade; prefs.somDoAparelho = som
            pedir.launch(ctx.getSystemService(MediaProjectionManager::class.java).createScreenCaptureIntent())
        }, Modifier.fillMaxWidth().height(50.dp), shape = RoundedCornerShape(12.dp), contentPadding = PaddingValues(horizontal = 16.dp)) {
            Text("Escolher o que mostrar", fontWeight = FontWeight.SemiBold)
        }
    }
}

@Composable
private fun FolhaSom(ch: EstadoChamada, aoFechar: () -> Unit) = Folha("Som da chamada", aoFechar) {
    val ctx = LocalContext.current
    val modo = remember { PreferenciasChamada(ctx).modoSom }
    ModoSom.entries.forEach { m -> Opcao(m == modo, m.rotulo, m.detalhe) { Chamadas.definirModoSom(m); aoFechar() } }
    Text(if (modo == ModoSom.ALTA && !ch.somAlto) "Sem fone, esta chamada está em Voz. Conecte um e toque em Alta qualidade."
        else "Trocar reconecta você por um instante e desliga sua câmera e sua tela.",
        style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(vertical = 8.dp))
    Text("Onde sai o som", style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(top = 12.dp, bottom = 4.dp).semantics { heading() })
    if (ch.somAlto) Text("No fone conectado. Em alta qualidade, quem escolhe é o Android.", color = MaterialTheme.colorScheme.onSurfaceVariant)
    else if (ch.saidas.isEmpty()) Text("Nenhuma saída de som encontrada.", color = MaterialTheme.colorScheme.onSurfaceVariant)
    if (!ch.somAlto) ch.saidas.forEach { s -> Opcao(s.tipo == ch.saidaAtual, s.nome, null, iconeSaida(s.tipo)) { Chamadas.escolherSaida(s); aoFechar() } }
}

@Composable
private fun FolhaVolume(p: Pessoa, aoFechar: () -> Unit) = Folha("Volume de ${p.nome}", aoFechar) {
    val v = p.volume
    Nivel("Voz", v.voz, !v.mudo) { Chamadas.definirVolume(p.id, v.copy(voz = it)) }
    if (p.somTela) Nivel("Áudio da tela", v.tela, true) { Chamadas.definirVolume(p.id, v.copy(tela = it)) }
    Row(Modifier.fillMaxWidth().toggleable(v.mudo, role = Role.Switch) { Chamadas.definirVolume(p.id, v.copy(mudo = it)) }.padding(vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Text("Silenciar", fontWeight = FontWeight.Medium, modifier = Modifier.weight(1f))
        Switch(v.mudo, null)
    }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text("Só muda o que você ouve.", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(1f))
        if (v != Volume()) TextButton({ Chamadas.definirVolume(p.id, Volume()) }) { Text("Restaurar") }
    }
}

@Composable
private fun Nivel(rotulo: String, valor: Float, ativo: Boolean, aoMudar: (Float) -> Unit) {
    Row { Text(rotulo, fontWeight = FontWeight.Medium, modifier = Modifier.weight(1f)); Text("${(valor * 100).toInt()}%", color = MaterialTheme.colorScheme.onSurfaceVariant) }
    Slider(valor, aoMudar, enabled = ativo, modifier = Modifier.semantics { contentDescription = rotulo })
}
