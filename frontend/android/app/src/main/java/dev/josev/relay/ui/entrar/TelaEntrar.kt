package dev.josev.relay.ui.entrar

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Tag
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material.icons.outlined.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import dev.josev.relay.RelayViewModel
import dev.josev.relay.dados.ErroRelay
import dev.josev.relay.ui.tema.Mono
import kotlinx.coroutines.launch
import java.io.IOException
import java.text.Normalizer

private fun normalizarNome(bruto: String) = Normalizer.normalize(bruto, Normalizer.Form.NFD)
    .replace(Regex("\\p{M}"), "").trim().lowercase().replace(Regex("\\s+"), "-").replace(Regex("[^\\w.-]"), "").take(32)

@Composable
fun TelaEntrar(vm: RelayViewModel, aviso: String?) {
    var url by remember { mutableStateOf("") }
    var nome by remember { mutableStateOf("") }
    var token by remember { mutableStateOf("") }
    /** Conta com senha é o caminho comum; token é para agentes e para quem administra o servidor. */
    var porToken by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf(false) }
    var mostrar by remember { mutableStateOf(false) }
    var enviando by remember { mutableStateOf(false) }
    var erro by remember { mutableStateOf(aviso) }
    var erroCampo by remember { mutableStateOf<String?>(null) }
    val escopo = rememberCoroutineScope()

    LaunchedEffect(Unit) { url = vm.ultimaUrl(); nome = vm.ultimoNome() }

    fun entrar() {
        val n = if (porToken) normalizarNome(nome) else nome.trim()
        if (url.isBlank()) { erroCampo = "url"; erro = "Informe o endereço do relay."; return }
        if (!porToken && n.isEmpty()) { erroCampo = "nome"; erro = "Informe o usuário ou e-mail."; return }
        if (token.isBlank()) { erroCampo = "token"; erro = if (porToken) "Cole o token." else "Informe a senha."; return }
        enviando = true; erro = null; erroCampo = null
        escopo.launch {
            try {
                if (porToken) vm.entrar(url, n, token) else vm.entrarComSenha(url, n, token)
            } catch (e: ErroRelay) {
                erroCampo = if (e.status == 401) "token" else if (e.codigo == "nome_invalido") "nome" else null
                erro = when {
                    e.status != 401 -> e.message
                    porToken -> "Token inválido ou revogado."
                    else -> "Usuário ou senha incorretos."
                }
            } catch (e: IllegalArgumentException) {
                erroCampo = "url"; erro = "Endereço inválido."
            } catch (e: IOException) {
                erroCampo = "url"; erro = "Não consegui falar com o relay. Confira o endereço e a internet."
            } finally {
                enviando = false
            }
        }
    }

    Box(Modifier.fillMaxSize().safeDrawingPadding().imePadding().verticalScroll(rememberScrollState()), contentAlignment = Alignment.Center) {
        Column(Modifier.widthIn(max = 420.dp).fillMaxWidth().padding(24.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
            Box(Modifier.size(52.dp).background(MaterialTheme.colorScheme.primary, RoundedCornerShape(14.dp)), contentAlignment = Alignment.Center) {
                Icon(Icons.Filled.Tag, null, tint = MaterialTheme.colorScheme.onPrimary)
            }
            Text("Relay", style = MaterialTheme.typography.titleLarge)
            Text(if (porToken) "Use um token de agente ou o token do servidor com o seu nome." else "Entre com a mesma conta do Relay no navegador.",
                style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Spacer(Modifier.height(4.dp))
            OutlinedTextField(url, { url = it }, label = { Text("Endereço do relay") }, singleLine = true, isError = erroCampo == "url",
                textStyle = MaterialTheme.typography.bodyLarge.copy(fontFamily = Mono),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Next), modifier = Modifier.fillMaxWidth())
            OutlinedTextField(nome, { nome = it }, label = { Text(if (porToken) "Seu nome" else "Usuário ou e-mail") }, singleLine = true, isError = erroCampo == "nome",
                supportingText = if (porToken) { { Text("Com token de agente, vale o nome do token.") } } else null,
                keyboardOptions = KeyboardOptions(keyboardType = if (porToken) KeyboardType.Text else KeyboardType.Email, imeAction = ImeAction.Next), modifier = Modifier.fillMaxWidth())
            OutlinedTextField(token, { token = it }, label = { Text(if (porToken) "Token" else "Senha") }, singleLine = true, isError = erroCampo == "token",
                textStyle = if (porToken) MaterialTheme.typography.bodyLarge.copy(fontFamily = Mono) else MaterialTheme.typography.bodyLarge,
                visualTransformation = if (mostrar) VisualTransformation.None else PasswordVisualTransformation(),
                trailingIcon = {
                    IconButton({ mostrar = !mostrar }) {
                        Icon(if (mostrar) Icons.Outlined.VisibilityOff else Icons.Outlined.Visibility, if (mostrar) "Esconder" else "Mostrar")
                    }
                },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Go),
                keyboardActions = KeyboardActions(onGo = { entrar() }), modifier = Modifier.fillMaxWidth())
            if (erro != null) Text(erro!!, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium)
            Button(::entrar, enabled = !enviando, modifier = Modifier.fillMaxWidth().height(50.dp), shape = RoundedCornerShape(12.dp)) {
                if (enviando) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onPrimary)
                else Text("Entrar", fontWeight = FontWeight.SemiBold)
            }
            androidx.compose.material3.TextButton({ porToken = !porToken; token = ""; erro = null; erroCampo = null },
                enabled = !enviando, modifier = Modifier.align(Alignment.CenterHorizontally)) {
                Text(if (porToken) "Entrar com usuário e senha" else "Entrar com um token")
            }
        }
    }
}
