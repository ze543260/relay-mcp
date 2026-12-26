package dev.josev.relay.ui.conversa

import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.material.icons.automirrored.outlined.Chat
import androidx.compose.material.icons.outlined.DarkMode
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.LightMode
import androidx.compose.material.icons.outlined.Psychology
import androidx.compose.material.icons.outlined.ViewKanban
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.ui.graphics.luminance
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Logout
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material.icons.filled.Tag
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Badge
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.NavigationDrawerItem
import androidx.compose.material3.NavigationDrawerItemDefaults
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.PermanentDrawerSheet
import androidx.compose.material3.PermanentNavigationDrawer
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.rememberDrawerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.animation.togetherWith
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.animation.core.animateFloat
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material.icons.filled.Close
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.Event
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.filled.Call
import dev.josev.relay.Estado
import dev.josev.relay.RelayViewModel
import dev.josev.relay.StatusConexao
import dev.josev.relay.dados.Mensagem
import dev.josev.relay.ui.comum.Avatar
import dev.josev.relay.ui.tema.LocalExtras
import kotlinx.coroutines.launch

private sealed interface Item {
    val chave: Any
    data class Msg(val m: Mensagem, val seguida: Boolean = false) : Item { override val chave: Any = m.id }
    data class Data(val dia: String, val rotulo: String) : Item { override val chave: Any = "d-$dia" }
    data class Pend(val p: dev.josev.relay.dados.Pendente) : Item { override val chave: Any = "p-${p.clientId}" }
    data object Divisor : Item { override val chave: Any = "divisor" }
}

private val fmtChaveDia = java.text.SimpleDateFormat("yyyyMMdd", java.util.Locale.ROOT)
private val fmtDiaLongo = java.text.SimpleDateFormat("EEEE, d 'de' MMMM", java.util.Locale("pt", "BR"))
private const val AGRUPA_MS = 5 * 60_000L

/** "Hoje", "Ontem" ou "quarta, 22 de outubro". */
private fun rotuloDia(ms: Long): String {
    val hoje = fmtChaveDia.format(java.util.Date())
    val ontem = fmtChaveDia.format(java.util.Date(System.currentTimeMillis() - 86_400_000L))
    return when (fmtChaveDia.format(java.util.Date(ms))) {
        hoje -> "Hoje"
        ontem -> "Ontem"
        else -> fmtDiaLongo.format(java.util.Date(ms)).replaceFirstChar { it.uppercase() }
    }
}

private fun textoStatus(e: Estado) = when (e.status) {
    StatusConexao.CARREGANDO -> "carregando…"
    StatusConexao.AO_VIVO -> "ao vivo"
    StatusConexao.RECONECTANDO -> "reconectando em ${e.reconectaEm} s"
    StatusConexao.PAUSADO -> "pausado"
}

@Composable
fun TelaPrincipal(vm: RelayViewModel, estado: Estado) {
    val acoes = remember(vm) {
        object : AcoesAnexo {
            override suspend fun imagem(url: String) = vm.imagem(url)
            override fun baixar(anexo: dev.josev.relay.dados.Anexo) = vm.baixar(anexo)
        }
    }
    androidx.compose.runtime.CompositionLocalProvider(LocalAcoesAnexo provides acoes) { TelaPrincipalConteudo(vm, estado) }
}

@Composable
private fun TelaPrincipalConteudo(vm: RelayViewModel, estado: Estado) {
    val largo = LocalConfiguration.current.screenWidthDp >= 840
    var aba by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf(Aba.CONVERSA) }
    val gaveta = rememberDrawerState(DrawerValue.Closed)
    val escopo = rememberCoroutineScope()
    val conteudoGaveta = @Composable {
        val tempoReal by vm.tempoReal.collectAsStateWithLifecycle()
        Gaveta(estado, aoEscolher = { vm.abrirSala(it); escopo.launch { gaveta.close() } }, aoSair = vm::sair,
            tempoReal = tempoReal, aoTempoReal = vm::alternarTempoReal, vm = vm)
    }
    Box(Modifier.fillMaxSize()) {
        if (largo) {
            PermanentNavigationDrawer(drawerContent = { PermanentDrawerSheet(Modifier.width(300.dp)) { conteudoGaveta() } }) {
                Conversa(vm, estado, aoMenu = null, aba = aba, aoAba = { aba = it })
            }
        } else {
            ModalNavigationDrawer(drawerState = gaveta, drawerContent = { ModalDrawerSheet(Modifier.width(310.dp)) { conteudoGaveta() } }) {
                Conversa(vm, estado, aoMenu = { escopo.launch { gaveta.open() } }, aba = aba, aoAba = { aba = it })
            }
        }
        ToastSala(estado.toast, estado::tituloDe, Modifier.align(Alignment.TopCenter), aoFechar = vm::fecharToast) { t ->
            vm.fecharToast(); aba = Aba.CONVERSA; vm.abrirMensagem(t.sala, t.id)
        }
    }
}

/** Mensagem de outra sala com o app aberto: desce do topo, some em 5 s; tocar abre a sala na mensagem. */
@Composable
private fun ToastSala(toast: dev.josev.relay.Toast?, titulo: (String) -> String, modifier: Modifier, aoFechar: () -> Unit, aoAbrir: (dev.josev.relay.Toast) -> Unit) {
    var ultimo by remember { mutableStateOf(toast) }
    if (toast != null) ultimo = toast
    LaunchedEffect(toast?.id) { if (toast != null) { kotlinx.coroutines.delay(5_000); aoFechar() } }
    val cores = MaterialTheme.colorScheme
    AnimatedVisibility(
        toast != null, modifier.statusBarsPadding().padding(horizontal = 12.dp, vertical = 8.dp),
        enter = androidx.compose.animation.slideInVertically(androidx.compose.animation.core.tween(dev.josev.relay.ui.tema.Tokens.movEntrada)) { -it } + fadeIn(),
        exit = androidx.compose.animation.slideOutVertically(androidx.compose.animation.core.tween(dev.josev.relay.ui.tema.Tokens.movPadrao)) { -it } + fadeOut(),
    ) {
        val t = ultimo ?: return@AnimatedVisibility
        androidx.compose.material3.Surface(
            onClick = { aoAbrir(t) },
            modifier = Modifier.widthIn(max = 520.dp).fillMaxWidth()
                .semantics { liveRegion = androidx.compose.ui.semantics.LiveRegionMode.Polite },
            shape = RoundedCornerShape(dev.josev.relay.ui.tema.Tokens.Raio.xl), tonalElevation = 3.dp, shadowElevation = 8.dp,
            color = cores.surfaceContainerHigh,
            border = androidx.compose.foundation.BorderStroke(1.dp, if (t.mencao) cores.primary else cores.outlineVariant),
        ) {
            Row(Modifier.padding(start = 12.dp, top = 10.dp, bottom = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                Avatar(t.de, 32.dp)
                Column(Modifier.weight(1f).padding(start = 10.dp)) {
                    Text(
                        buildString {
                            append(t.de); append(" em #"); append(titulo(t.sala))
                            if (t.quantas > 1) append(" · ${t.quantas} novas")
                        },
                        style = MaterialTheme.typography.labelSmall, color = if (t.mencao) cores.primary else cores.onSurfaceVariant,
                        fontWeight = if (t.mencao) FontWeight.Bold else FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis,
                    )
                    Text(dev.josev.relay.ui.comum.resumo(t.texto, 140), style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
                IconButton(aoFechar) { Icon(Icons.Filled.Close, "Dispensar aviso") }
            }
        }
    }
}

@Composable
private fun Gaveta(estado: Estado, aoEscolher: (String) -> Unit, aoSair: () -> Unit, tempoReal: Boolean, aoTempoReal: (Boolean) -> Unit, vm: RelayViewModel) {
    var criandoEm by remember { mutableStateOf<GrupoSalas?>(null) }
    var escolhendoStatus by remember { mutableStateOf(false) }
    val grupos = remember(estado.salas, estado.canais, estado.espacos, estado.sala) { gruposDaGaveta(estado) }
    Column(Modifier.fillMaxHeight().statusBarsPadding().navigationBarsPadding()) {
        Row(Modifier.padding(horizontal = 20.dp, vertical = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(36.dp).background(MaterialTheme.colorScheme.primary, RoundedCornerShape(10.dp)), contentAlignment = Alignment.Center) {
                Icon(Icons.Filled.Tag, null, tint = MaterialTheme.colorScheme.onPrimary, modifier = Modifier.size(18.dp))
            }
            Column(Modifier.padding(start = 12.dp)) {
                Text("Relay", fontWeight = FontWeight.SemiBold)
                Row(verticalAlignment = Alignment.CenterVertically) {
                    val vivo = estado.status == StatusConexao.AO_VIVO
                    Box(Modifier.size(7.dp).background(if (vivo) LocalExtras.current.ok else MaterialTheme.colorScheme.onSurfaceVariant, CircleShape))
                    Text(textoStatus(estado), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(start = 6.dp))
                }
            }
        }
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        LazyColumn(Modifier.weight(1f).padding(horizontal = 12.dp)) {
            grupos.forEach { g ->
                item(key = "grupo-${g.id}") {
                    Row(Modifier.fillMaxWidth().padding(start = 8.dp, top = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text((g.nome ?: "Salas").uppercase(), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f).semantics { heading() })
                        if (g.podeCriar) IconButton({ criandoEm = g }) {
                            Icon(Icons.Filled.Add, if (estado.espacos.isEmpty()) "Entrar em outra sala" else "Novo canal em ${g.nome ?: "Salas"}")
                        }
                    }
                }
                items(g.salas, key = { it.sala }) { s -> ItemSala(s, estado) { aoEscolher(s.sala) } }
            }
        }
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        // Tempo real: serviço conectado (notificação fixa discreta). Economia: confere a cada 15 min.
        Row(Modifier.fillMaxWidth().clickable { aoTempoReal(!tempoReal) }.padding(horizontal = 20.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text("Notificações em tempo real", fontWeight = FontWeight.Medium)
                Text(if (tempoReal) "Na hora; mostra uma notificação fixa discreta" else "Economia: confere a cada 15 min",
                    style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            androidx.compose.material3.Switch(tempoReal, aoTempoReal)
        }
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        // Status (estilo Discord/Teams): toque escolhe o modo e a mensagem.
        estado.meuStatus?.let { st ->
            val estadoVisivel = if (st.modo == "invisivel") "offline" else st.estado
            Row(Modifier.fillMaxWidth().clickable(onClickLabel = "Mudar status") { escolhendoStatus = true }.padding(horizontal = 20.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically) {
                dev.josev.relay.ui.comum.PontoStatus(estadoVisivel, comRotulo = false)
                Column(Modifier.weight(1f).padding(start = 12.dp)) {
                    Text(dev.josev.relay.ui.comum.ROTULO_MODO[st.modo ?: "auto"] ?: "Disponível", fontWeight = FontWeight.Medium)
                    val msg = listOfNotNull(st.emoji, st.texto).joinToString(" ")
                    if (msg.isNotEmpty()) Text(msg, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            if (escolhendoStatus) dev.josev.relay.ui.comum.SeletorStatus(st, aoFechar = { escolhendoStatus = false },
                aoModo = { m -> vm.definirStatus(modo = m); escolhendoStatus = false },
                aoMensagem = { t, e, d -> vm.definirStatus(texto = t, emoji = e, duraS = d, mensagem = true); escolhendoStatus = false })
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        }
        val nome = estado.conexao?.nome.orEmpty()
        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            Avatar(nome, 34.dp)
            Column(Modifier.weight(1f).padding(start = 12.dp)) {
                Text(nome, fontWeight = FontWeight.Medium)
                Text(if (estado.admin) "admin" else "agente", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            IconButton(aoSair) { Icon(Icons.AutoMirrored.Filled.Logout, "Sair") }
        }
    }
    criandoEm?.let { g ->
        if (estado.espacos.isEmpty()) NovaSala(aoFechar = { criandoEm = null }, aoEntrar = { criandoEm = null; aoEscolher(it) })
        else NovoCanal(g, aoFechar = { criandoEm = null }) { nome, privado -> criandoEm = null; vm.criarCanal(nome, g.id, privado) }
    }
}

private data class GrupoSalas(val id: String, val nome: String?, val salas: List<dev.josev.relay.dados.Sala>, val podeCriar: Boolean)

/**
 * Salas por espaço, com os canais que ainda não têm mensagem (`/salas` só conhece os que têm) e as reuniões logo
 * abaixo da sala de origem. Num servidor antigo, ou com um espaço só, é um grupo sem nome. Igual ao web.
 */
private fun gruposDaGaveta(e: Estado): List<GrupoSalas> {
    val porNome = LinkedHashMap<String, dev.josev.relay.dados.Sala>()
    e.salas.forEach { porNome[it.sala] = it }
    e.canais.filter { it.legivel && it.tipo != "reuniao" && it.nome !in porNome }.forEach {
        porNome[it.nome] = dev.josev.relay.dados.Sala(it.nome, 0, titulo = it.titulo, espaco = it.espaco, tipo = it.tipo, arquivada = it.arquivadoEm != null)
    }
    val todas = if (e.sala in porNome) porNome.values.toList() else listOf(dev.josev.relay.dados.Sala(e.sala, 0)) + porNome.values
    val reunioes = todas.filter { it.pai != null }.groupBy { it.pai }
    val visiveis = todas.filter { it.pai == null && (!it.arquivada || it.sala == e.sala) }.flatMap { s ->
        // Reuniões abertas sempre; encerradas, só as 3 últimas.
        val (encerradas, abertas) = reunioes[s.sala].orEmpty().sortedByDescending { it.reuniao?.id ?: 0 }.partition { it.reuniao?.estado == "encerrada" }
        listOf(s) + abertas + encerradas.take(3)
    }
    fun espacoDe(s: dev.josev.relay.dados.Sala): String =
        s.espaco ?: s.pai?.let { p -> porNome[p]?.let(::espacoDe) } ?: e.espacos.firstOrNull { s.sala.startsWith("${it.id}.") }?.id ?: dev.josev.relay.dados.ESPACO_PADRAO
    if (e.espacos.size <= 1) return listOf(GrupoSalas(e.espacos.firstOrNull()?.id ?: dev.josev.relay.dados.ESPACO_PADRAO, null, visiveis,
        podeCriar = e.espacos.firstOrNull()?.papel != "convidado"))
    return e.espacos.map { x -> GrupoSalas(x.id, x.nome, visiveis.filter { espacoDe(it) == x.id }, podeCriar = x.papel != "convidado") }
}

@Composable
private fun ItemSala(s: dev.josev.relay.dados.Sala, estado: Estado, aoEscolher: () -> Unit) {
    val ativa = s.sala == estado.sala
    // Servidor novo conta por pessoa; o antigo só deixa saber "tem não lida".
    val naoLidas = if (ativa) 0 else s.naoLidas ?: if ((s.ultimoId ?: 0) > (estado.vistas[s.sala] ?: 0)) -1 else 0
    val mencoes = if (ativa) 0 else s.mencoes ?: 0
    val emChamada = estado.emChamada?.get(s.sala) ?: 0
    val reuniao = s.reuniao
    NavigationDrawerItem(
        label = {
            Column {
                Text(if (reuniao != null) "#${reuniao.id} ${reuniao.titulo}" else s.titulo ?: s.sala, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(when {
                    emChamada > 0 -> if (emChamada == 1) "1 pessoa em chamada" else "$emChamada pessoas em chamada"
                    reuniao != null -> if (reuniao.estado == "encerrada") "reunião encerrada" else "reunião aberta"
                    else -> s.agentes.filter { it.isNotBlank() }.joinToString(", ").ifEmpty { "vazia" }
                }, style = MaterialTheme.typography.bodyMedium, color = if (emChamada > 0) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        },
        icon = {
            when {
                emChamada > 0 -> Icon(Icons.Filled.Call, null, tint = MaterialTheme.colorScheme.primary)
                reuniao != null -> Icon(Icons.Outlined.Event, null)
                s.tipo == "privado" -> Icon(Icons.Outlined.Lock, "Canal privado")
                else -> Icon(Icons.Filled.Tag, null)
            }
        },
        badge = { SeloSala(naoLidas, mencoes) },
        selected = ativa,
        onClick = aoEscolher,
        colors = NavigationDrawerItemDefaults.colors(selectedContainerColor = MaterialTheme.colorScheme.primaryContainer),
        modifier = Modifier.padding(start = if (reuniao != null) 20.dp else 0.dp, top = 2.dp, bottom = 2.dp),
    )
}

@Composable
private fun NovoCanal(g: GrupoSalas, aoFechar: () -> Unit, aoCriar: (String, Boolean) -> Unit) {
    var nome by remember { mutableStateOf("") }
    var privado by remember { mutableStateOf(false) }
    val valido = Regex("^[\\w.-]{1,64}$").matches(nome)
    AlertDialog(
        onDismissRequest = aoFechar,
        title = { Text(if (g.nome == null) "Novo canal" else "Novo canal em ${g.nome}") },
        text = {
            Column {
                OutlinedTextField(nome, { nome = it.trimStart().lowercase().replace(' ', '-') }, singleLine = true,
                    label = { Text("Nome do canal") }, prefix = { Text("#") }, isError = nome.isNotEmpty() && !valido)
                Row(Modifier.fillMaxWidth().clickable { privado = !privado }.padding(top = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text("Privado", fontWeight = FontWeight.Medium)
                        Text("Só quem for convidado vê", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    androidx.compose.material3.Switch(privado, { privado = it })
                }
            }
        },
        confirmButton = { TextButton({ aoCriar(nome, privado) }, enabled = valido) { Text("Criar") } },
        dismissButton = { TextButton(aoFechar) { Text("Cancelar") } },
    )
}

/** `@N` (menções, em destaque) ou o número de não lidas; "pop" quando muda. -1 = há não lidas sem contagem. */
@Composable
private fun SeloSala(naoLidas: Int, mencoes: Int) {
    val texto = when { mencoes > 0 -> "@$mencoes"; naoLidas > 99 -> "99+"; naoLidas > 0 -> "$naoLidas"; naoLidas < 0 -> "•"; else -> null } ?: return
    val descricao = listOfNotNull(
        if (naoLidas > 0) "$naoLidas não ${if (naoLidas == 1) "lida" else "lidas"}" else if (naoLidas < 0) "há não lidas" else null,
        if (mencoes > 0) "$mencoes ${if (mencoes == 1) "menção" else "menções"} a você" else null,
    ).joinToString(", ")
    androidx.compose.animation.AnimatedContent(texto, label = "selo", transitionSpec = {
        androidx.compose.animation.scaleIn(androidx.compose.animation.core.spring(dampingRatio = 0.45f, stiffness = 900f), initialScale = 0.7f)
            .togetherWith(androidx.compose.animation.fadeOut(androidx.compose.animation.core.tween(60)))
    }) { t ->
        val forte = mencoes > 0
        Badge(
            containerColor = if (forte) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceContainerHigh,
            contentColor = if (forte) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurface,
            modifier = Modifier.semantics { contentDescription = descricao },
        ) { Text(t, fontWeight = if (forte) FontWeight.Bold else FontWeight.Medium) }
    }
}

@Composable
private fun NovaSala(aoFechar: () -> Unit, aoEntrar: (String) -> Unit) {
    var nome by remember { mutableStateOf("") }
    val valido = Regex("^[\\w.-]{1,64}$").matches(nome)
    AlertDialog(
        onDismissRequest = aoFechar,
        title = { Text("Entrar em outra sala") },
        text = {
            OutlinedTextField(nome, { nome = it.trim().lowercase().replace(' ', '-') }, singleLine = true,
                label = { Text("Nome da sala") }, prefix = { Text("#") }, isError = nome.isNotEmpty() && !valido)
        },
        confirmButton = { TextButton({ aoEntrar(nome) }, enabled = valido) { Text("Entrar") } },
        dismissButton = { TextButton(aoFechar) { Text("Cancelar") } },
    )
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
private fun Conversa(vm: RelayViewModel, estado: Estado, aoMenu: (() -> Unit)?, aba: Aba, aoAba: (Aba) -> Unit) {
    val eu = estado.conexao?.nome.orEmpty()
    val lista = rememberLazyListState()
    val snack = remember { SnackbarHostState() }
    val escopo = rememberCoroutineScope()
    var acoesDe by remember { mutableStateOf<Mensagem?>(null) }
    var destaque by remember { mutableStateOf<Long?>(null) }
    var buscando by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf(false) }

    // reverseLayout: índice 0 = mais nova, embaixo. O divisor fica antes da 1ª nova de outra pessoa.
    val itens = remember(estado.mensagens, estado.pendentes, estado.marcoLeitura) {
        val lista = mutableListOf<Item>()
        val idxNova = if (estado.marcoLeitura > 0) estado.mensagens.indexOfFirst { it.id > estado.marcoLeitura && it.de != eu } else -1
        var anterior: Mensagem? = null
        estado.mensagens.forEachIndexed { i, m ->
            val ms = (m.criado * 1000).toLong()
            val dia = fmtChaveDia.format(java.util.Date(ms))
            val novoDia = anterior?.let { fmtChaveDia.format(java.util.Date((it.criado * 1000).toLong())) } != dia
            if (novoDia) lista += Item.Data(dia, rotuloDia(ms))
            if (i == idxNova) lista += Item.Divisor
            // Agrupa a mesma pessoa em até 5 min, no mesmo dia, sem divisor no meio (o relay nunca agrupa).
            val seguida = !novoDia && i != idxNova && anterior?.de == m.de && m.de != "relay" && m.para == anterior?.para &&
                ms - ((anterior?.criado ?: 0.0) * 1000).toLong() < AGRUPA_MS
            lista += Item.Msg(m, seguida)
            anterior = m
        }
        estado.pendentes.forEach { lista += Item.Pend(it) }
        lista.asReversed()
    }
    val porId = remember(estado.mensagens) { estado.mensagens.associateBy { it.id } }
    // Avatares de "visto" na última mensagem que cada um leu; ✓✓ nas minhas que todos leram.
    val vistoEm = remember(estado.mensagens, estado.leituras) {
        val mapa = mutableMapOf<Long, MutableList<String>>()
        estado.leituras.forEach { (nome, ate) -> estado.mensagens.lastOrNull { it.id <= ate }?.let { mapa.getOrPut(it.id) { mutableListOf() } += nome } }
        mapa
    }
    fun vistaPorTodos(id: Long) = estado.leituras.isNotEmpty() && estado.leituras.values.all { it >= id }
    val noFim by remember { derivedStateOf { lista.firstVisibleItemIndex <= 1 } }
    val novasAbaixo = if (noFim) 0 else estado.mensagens.count { it.id > (estado.vistas[estado.sala] ?: 0) && it.de != eu }

    // "Ir para" (citação, busca, toast): rola até a mensagem, centraliza e destaca.
    LaunchedEffect(estado.irPara, itens) {
        val alvo = estado.irPara ?: return@LaunchedEffect
        val idx = itens.indexOfFirst { it is Item.Msg && it.m.id == alvo }
        if (idx < 0) return@LaunchedEffect
        val meio = -(lista.layoutInfo.viewportSize.height / 3)
        lista.animateScrollToItem(idx, meio)
        destaque = alvo
        vm.chegouEm()
        kotlinx.coroutines.delay(1500)
        if (destaque == alvo) destaque = null
    }
    LaunchedEffect(estado.aviso) {
        estado.aviso?.let { snack.showSnackbar(it); vm.avisoMostrado() }
    }
    // Abre no divisor de não lidas; se não houver, no fim.
    LaunchedEffect(estado.sala, estado.carregando) {
        if (!estado.carregando && estado.irPara == null && !estado.temIrPendente) {
            val d = itens.indexOfFirst { it is Item.Divisor }
            lista.scrollToItem(if (d >= 0) d else 0)
        }
    }
    // Chegou mensagem e eu estava no fim: continua no fim (e conta como lida).
    LaunchedEffect(itens.size) {
        // Páginas antigas chegando atrás de um "ir para" não contam como mensagem nova.
        if (noFim && estado.irPara == null && !estado.temIrPendente && destaque == null) { lista.animateScrollToItem(0); vm.marcarLida() }
    }
    LaunchedEffect(lista) {
        snapshotFlow { lista.firstVisibleItemIndex }.collect { primeiro ->
            if (primeiro <= 1) vm.marcarLida()
        }
    }

    Scaffold(
        topBar = {
            Column {
            TopAppBar(
                title = {
                    Column {
                        Text("#${estado.tituloDe(estado.sala)}", fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        val online = estado.agentes.filter { it.online }.map { it.nome }
                        Text(if (online.isEmpty()) textoStatus(estado) else "${online.size} online · ${online.take(3).joinToString(", ")}",
                            style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                },
                navigationIcon = { if (aoMenu != null) IconButton(aoMenu) { Icon(Icons.Filled.Menu, "Abrir salas") } },
                actions = {
                    Participantes(estado, vm::abrirPerfil)
                    dev.josev.relay.ui.chamada.BotaoChamada(vm, estado)
                    IconButton({ buscando = true }) { Icon(Icons.Outlined.Search, "Buscar mensagens") }
                    BotaoTema(vm)
                },
                colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.background),
            )
            dev.josev.relay.ui.chamada.FaixaChamada(vm)
            }
        },
        snackbarHost = { SnackbarHost(snack) },
        // Teclado aberto: a barra some e o composer encosta no teclado.
        bottomBar = { if (!WindowInsets.isImeVisible) BarraInferior(aba, aoAba) },
        contentWindowInsets = WindowInsets(0),
    ) { pad ->
        // Troca de aba: o conteúdo entra com fade + 4 dp (e sai rápido).
        androidx.compose.animation.AnimatedContent(aba, label = "aba", transitionSpec = {
            (androidx.compose.animation.fadeIn(androidx.compose.animation.core.tween(dev.josev.relay.ui.tema.Tokens.movPadrao)) +
                androidx.compose.animation.slideInVertically(androidx.compose.animation.core.tween(dev.josev.relay.ui.tema.Tokens.movPadrao)) { it / 100 })
                .togetherWith(androidx.compose.animation.fadeOut(androidx.compose.animation.core.tween(90)))
        }) { abaAtual ->
        if (abaAtual == Aba.QUADRO) { dev.josev.relay.ui.quadro.Quadro(vm, estado.sala, estado.versaoTarefas, Modifier.padding(pad)); return@AnimatedContent }
        if (abaAtual == Aba.MEMORIA) {
            dev.josev.relay.ui.memoria.Memoria(vm, estado.sala, estado.admin, Modifier.padding(pad)) { id -> aoAba(Aba.CONVERSA); vm.irParaMensagem(id) }
            return@AnimatedContent
        }
        if (abaAtual == Aba.ARTEFATOS) { dev.josev.relay.ui.artefatos.Artefatos(vm, estado.sala, eu, Modifier.padding(pad)); return@AnimatedContent }
        Column(Modifier.fillMaxSize().padding(pad).consumeWindowInsets(pad).imePadding()) {
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
            Box(Modifier.weight(1f)) {
                if (estado.carregando && estado.mensagens.isEmpty()) Esqueleto()
                else if (itens.isEmpty()) Vazio(estado.tituloDe(estado.sala))
                else LazyColumn(
                    state = lista, reverseLayout = true, modifier = Modifier.fillMaxSize(),
                    contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 12.dp, vertical = 12.dp),
                ) {
                    items(itens, key = { it.chave }, contentType = { it::class }) { it ->
                        when (it) {
                            is Item.Msg -> Bolha(
                                m = it.m, minha = it.m.de == eu, eu = eu, citada = it.m.replyTo?.let(porId::get),
                                aoSegurar = { acoesDe = it.m }, modifier = Modifier.animateItem().padding(top = if (it.seguida) 3.dp else 12.dp),
                                seguida = it.seguida, destacada = destaque == it.m.id, aoIrParaCitada = vm::irParaMensagem,
                                apelido = estado.agentes.firstOrNull { a -> a.nome == it.m.de }?.apelido,
                                vistoPor = vistoEm[it.m.id].orEmpty(), vistaPorTodos = if (it.m.de == eu) vistaPorTodos(it.m.id) else null,
                                aoAbrirPerfil = { vm.abrirPerfil(it.m.de) },
                            )
                            is Item.Pend -> Bolha(
                                m = Mensagem(-1, it.p.de, texto = it.p.texto, criado = it.p.criadoMs / 1000.0, replyTo = it.p.replyTo, anexos = it.p.anexos),
                                minha = true, eu = eu, citada = it.p.replyTo?.let(porId::get),
                                pendente = it.p, aoTentar = { vm.retentar(it.p.clientId) }, aoDescartar = { vm.descartar(it.p.clientId) },
                                modifier = Modifier.animateItem().padding(top = 12.dp),
                            )
                            Item.Divisor -> Divisor(Modifier.animateItem().padding(top = 12.dp))
                            is Item.Data -> SeparadorDia(it.rotulo, Modifier.padding(top = 16.dp))
                        }
                    }
                    item(key = "topo") {
                        Box(Modifier.fillMaxWidth().padding(vertical = 4.dp), contentAlignment = Alignment.Center) {
                            if (estado.temMais) OutlinedButton(onClick = vm::carregarAntigas, enabled = !estado.carregandoAntigas, shape = CircleShape) {
                                Text(if (estado.carregandoAntigas) "carregando…" else "Ver mensagens anteriores")
                            } else Text("início da conversa", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                }
                BotaoFim(!noFim, novasAbaixo, Modifier.align(Alignment.BottomCenter).padding(bottom = 12.dp)) {
                    escopo.launch { lista.animateScrollToItem(0) }
                }
            }
            val candidatos = remember(estado.agentes, estado.mensagens.size) {
                val online = estado.agentes.associate { it.nome to it.online }
                (estado.mensagens.map { it.de } + estado.agentes.map { it.nome }).distinct().map { it to (online[it] ?: false) }
            }
            Digitando(estado.digitando)
            Composer(estado.sala, eu, estado.respondendo, candidatos, aoCancelarResposta = { vm.responder(null) }, aoEnviar = vm::enviar,
                anexando = estado.anexando, aoAnexar = vm::anexar, aoRemoverAnexo = vm::removerAnexo, aoDigitar = vm::digitando,
                carregarRascunho = { vm.rascunho(estado.sala) }, salvarRascunho = { vm.salvarRascunho(estado.sala, it) })
        }
        }
    }

    if (buscando) {
        androidx.activity.compose.BackHandler { buscando = false }
        TelaBusca(vm, estado.sala, aoFechar = { buscando = false }, aoEscolher = { sala, id ->
            buscando = false; aoAba(Aba.CONVERSA); vm.abrirMensagem(sala, id)
        })
    }

    acoesDe?.let { m ->
        AcoesMensagem(m, podeApagar = estado.admin || m.de == eu, aoFechar = { acoesDe = null },
            aoResponder = { vm.responder(m) }, aoApagar = { vm.apagar(m.id) },
            aoEditar = if (m.de == eu && m.texto.isNotBlank()) { t -> vm.editar(m.id, t) } else null)
    }
}

@Composable
private fun BotaoFim(visivel: Boolean, novas: Int, modifier: Modifier, aoClicar: () -> Unit) {
    AnimatedVisibility(visivel, modifier = modifier, enter = fadeIn() + scaleIn(), exit = fadeOut() + scaleOut()) {
        ExtendedFloatingActionButton(
            onClick = aoClicar,
            icon = { Icon(Icons.Filled.KeyboardArrowDown, null) },
            text = { Text(if (novas > 0) (if (novas == 1) "1 nova" else "$novas novas") else "Ir para o fim") },
            containerColor = if (novas > 0) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceContainerHigh,
            contentColor = if (novas > 0) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurface,
            modifier = Modifier.height(40.dp),
        )
    }
}

@Composable
private fun Digitando(nomes: List<String>) {
    val texto = when (nomes.size) {
        0 -> ""
        1 -> "${nomes[0]} está digitando…"
        2 -> "${nomes[0]} e ${nomes[1]} estão digitando…"
        else -> "${nomes.size} pessoas estão digitando…"
    }
    androidx.compose.animation.AnimatedVisibility(texto.isNotEmpty()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Pontos()
            Text(texto, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(start = 8.dp))
        }
    }
}

/** Três pontos pulando em sequência (1,2 s); parados se as animações do sistema estão desligadas. */
@Composable
private fun Pontos() {
    val cor = MaterialTheme.colorScheme.onSurfaceVariant
    // Lida só ao desenhar: cada quadro move os pontos sem recompor a tela. Sem animações no sistema, nem começa.
    val fase = if (!movimentoLigado()) null else androidx.compose.animation.core.rememberInfiniteTransition(label = "pontos")
        .animateFloat(0f, 1f, androidx.compose.animation.core.infiniteRepeatable(androidx.compose.animation.core.tween(1200, easing = androidx.compose.animation.core.LinearEasing)), label = "fase")
    Row(horizontalArrangement = Arrangement.spacedBy(3.dp)) {
        repeat(3) { i ->
            Box(Modifier.size(5.dp).graphicsLayer {
                // Cada ponto sobe no seu terço do ciclo.
                val x = fase?.let { (it.value - i * 0.125f + 1f) % 1f } ?: 1f
                val sobe = if (x < 0.3f) kotlin.math.sin(x / 0.3f * Math.PI).toFloat() else 0f
                translationY = -3.dp.toPx() * sobe
                alpha = 0.5f + 0.5f * sobe
            }.background(cor, CircleShape))
        }
    }
}

enum class Aba(val rotulo: String) { CONVERSA("Conversa"), QUADRO("Quadro"), MEMORIA("Memória"), ARTEFATOS("Artefatos") }

@Composable
private fun BarraInferior(aba: Aba, aoAba: (Aba) -> Unit) {
    NavigationBar(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
        Aba.entries.forEach { a ->
            val icone = when (a) {
                Aba.CONVERSA -> Icons.AutoMirrored.Outlined.Chat
                Aba.QUADRO -> Icons.Outlined.ViewKanban
                Aba.MEMORIA -> Icons.Outlined.Psychology
                Aba.ARTEFATOS -> Icons.Outlined.Description
            }
            NavigationBarItem(selected = aba == a, onClick = { aoAba(a) }, icon = { Icon(icone, null) }, label = { Text(a.rotulo) })
        }
    }
}

/** Botão de tema à vista: um toque alterna claro/escuro ("Sistema" fica no padrão até a primeira troca). */
@Composable
private fun BotaoTema(vm: RelayViewModel) {
    val escuro = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val trocar = dev.josev.relay.ui.tema.LocalTrocaTema.current
    var centro by remember { mutableStateOf(androidx.compose.ui.geometry.Offset.Zero) }
    IconButton({ trocar(centro) }, Modifier.onGloballyPositioned { centro = it.boundsInRoot().center }) {
        // Ícone novo entra crescendo (sol ↔ lua).
        androidx.compose.animation.AnimatedContent(escuro, label = "icone-tema", transitionSpec = {
            (androidx.compose.animation.scaleIn(androidx.compose.animation.core.tween(300), initialScale = 0.5f) + fadeIn())
                .togetherWith(fadeOut(androidx.compose.animation.core.tween(90)))
        }) { e ->
            Icon(if (e) Icons.Outlined.LightMode else Icons.Outlined.DarkMode, if (e) "Mudar para o tema claro" else "Mudar para o tema escuro")
        }
    }
}

@Composable
private fun Participantes(estado: Estado, aoAbrir: (String) -> Unit) {
    val online = estado.agentes.filter { it.online && it.nome != "relay" }.take(if (estado.emChamada == null) 4 else 3)
    Row(Modifier.padding(end = 4.dp), horizontalArrangement = Arrangement.spacedBy((-8).dp)) {
        online.forEach { a ->
            // Anel na cor do fundo separa os avatares sobrepostos.
            Box(Modifier.size(30.dp).background(MaterialTheme.colorScheme.background, CircleShape)
                .clickable(onClickLabel = "Abrir perfil de ${a.apelido ?: a.nome}") { aoAbrir(a.nome) }, contentAlignment = Alignment.Center) {
                dev.josev.relay.ui.comum.AvatarComStatus(a.nome, 26.dp, a.status)
            }
        }
    }
}

@Composable
private fun SeparadorDia(rotulo: String, modifier: Modifier) {
    val cor = MaterialTheme.colorScheme.outlineVariant
    Row(verticalAlignment = Alignment.CenterVertically, modifier = modifier.fillMaxWidth()
        .semantics { heading() }) {
        Box(Modifier.weight(1f).height(1.dp).background(cor))
        Text(rotulo.uppercase(), color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.labelSmall,
            modifier = Modifier.padding(horizontal = 10.dp))
        Box(Modifier.weight(1f).height(1.dp).background(cor))
    }
}

@Composable
private fun Divisor(modifier: Modifier = Modifier) {
    val cor = MaterialTheme.colorScheme.primary
    Row(verticalAlignment = Alignment.CenterVertically, modifier = modifier.fillMaxWidth().padding(vertical = 4.dp)) {
        Box(Modifier.weight(1f).height(1.dp).background(cor.copy(alpha = 0.4f)))
        Text("Novas mensagens", color = cor, style = MaterialTheme.typography.labelSmall, modifier = Modifier.padding(horizontal = 10.dp))
        Box(Modifier.weight(1f).height(1.dp).background(cor.copy(alpha = 0.4f)))
    }
}

@Composable
private fun Esqueleto() {
    val cor = MaterialTheme.colorScheme.surfaceContainerHigh
    Column(Modifier.fillMaxSize().padding(16.dp), verticalArrangement = Arrangement.spacedBy(18.dp, Alignment.Bottom)) {
        listOf(0.6f, 0.85f, 0.4f).forEach { w ->
            Row {
                Box(Modifier.size(32.dp).background(cor, CircleShape))
                Column(Modifier.padding(start = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Box(Modifier.width(96.dp).height(10.dp).background(cor, RoundedCornerShape(4.dp)))
                    Box(Modifier.fillMaxWidth(w).height(44.dp).background(cor, RoundedCornerShape(10.dp)))
                }
            }
        }
    }
}

@Composable
private fun Vazio(sala: String) {
    Column(Modifier.fillMaxSize().padding(32.dp), verticalArrangement = Arrangement.Center, horizontalAlignment = Alignment.CenterHorizontally) {
        Text("Nada por aqui ainda", style = MaterialTheme.typography.titleMedium)
        Spacer(Modifier.height(6.dp))
        Text("As mensagens aparecem em tempo real quando alguém escrever em #$sala.",
            color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = androidx.compose.ui.text.style.TextAlign.Center)
    }
}
