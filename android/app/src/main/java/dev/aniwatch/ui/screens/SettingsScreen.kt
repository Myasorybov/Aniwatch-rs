package dev.aniwatch.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import dev.aniwatch.core.AniwatchUiState
import dev.aniwatch.ui.components.AniChip
import dev.aniwatch.ui.components.AppCard
import dev.aniwatch.ui.components.HairlineDivider
import dev.aniwatch.ui.components.IconAction
import dev.aniwatch.ui.components.PrimaryButton
import dev.aniwatch.ui.components.ScreenHeader
import dev.aniwatch.ui.components.SecondaryButton
import dev.aniwatch.ui.components.SegmentedControl
import dev.aniwatch.ui.components.SettingRow
import dev.aniwatch.ui.player.AndroidUpscaleModes
import dev.aniwatch.ui.player.normalizeAndroidUpscaleMode
import dev.aniwatch.ui.player.upscaleModeDescription
import dev.aniwatch.ui.player.upscaleModeLabel
import dev.aniwatch.ui.theme.AniType
import dev.aniwatch.ui.theme.LocalPalette
import dev.aniwatch.ui.theme.Radius
import dev.aniwatch.ui.theme.Space
import dev.aniwatch.ui.util.formatBytes
import uniffi.aniwatch_ffi.FfiAppSettings
import uniffi.aniwatch_ffi.FfiCatalogSource
import uniffi.aniwatch_ffi.FfiOAuthProvider
import uniffi.aniwatch_ffi.FfiProxyMode
import uniffi.aniwatch_ffi.FfiThemeSkin

private val SkinOptions = listOf(
    FfiThemeSkin.AMOLED to "AMOLED",
    FfiThemeSkin.DARK to "Тёмная",
    FfiThemeSkin.LIGHT to "Светлая",
)

private val QualityDefaults = listOf(1080.toUShort() to "1080p", 720.toUShort() to "720p", 480.toUShort() to "480p")

private val SourceOptions = listOf(
    FfiCatalogSource.AUTO to "Авто",
    FfiCatalogSource.SHIKIMORI to "Shikimori",
    FfiCatalogSource.ANI_LIST to "AniList",
)

private val ProxyModes = listOf(
    FfiProxyMode.NONE to "Выкл",
    FfiProxyMode.SYSTEM to "Система",
    FfiProxyMode.HTTP to "HTTP",
    FfiProxyMode.SOCKS5 to "SOCKS5",
)

private val CacheBudgets = listOf(
    128.toUShort() to "128 МБ",
    256.toUShort() to "256 МБ",
    512.toUShort() to "512 МБ",
    1024.toUShort() to "1 ГБ",
)

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SettingsScreen(
    state: AniwatchUiState,
    onUpdateSettings: (FfiAppSettings) -> Unit,
    onClearCache: () -> Unit,
    onSyncDataset: () -> Unit,
    onUpdateProxy: (FfiProxyMode, String) -> Unit,
    onTestProxy: () -> Unit,
    onResetBreaker: () -> Unit,
    onConnectAniList: (String) -> Unit,
    onConnectShikimori: (String) -> Unit,
    onSyncAccount: (FfiOAuthProvider) -> Unit,
    onDisconnectAccount: (FfiOAuthProvider) -> Unit,
    onToggleAutoSkipEnding: (Boolean) -> Unit = {},
    onToggleAutoNextOnEnding: (Boolean) -> Unit = {},
    onSetSourcePriority: (Int) -> Unit = {},
    onToggleAutoFallback: (Boolean) -> Unit = {},
    onToggleAiringNotifications: (Boolean) -> Unit = {},
    onToggleHideFillers: (Boolean) -> Unit = {},
    onFlushPendingSync: () -> Unit = {},
    modifier: Modifier = Modifier,
) {
    val pal = LocalPalette.current
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current

    var proxyMode by remember(state.proxyConfig.mode) { mutableStateOf(state.proxyConfig.mode) }
    var proxyUrl by remember(state.proxyConfig.url) { mutableStateOf(state.proxyConfig.url) }
    var alToken by remember { mutableStateOf("") }
    var alVisible by remember { mutableStateOf(false) }
    var shikiInput by remember { mutableStateOf("") }
    var shikiVisible by remember { mutableStateOf(false) }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(pal.canvas)
            .imePadding(),
    ) {
        ScreenHeader("Настройки")

        LazyColumn(
            modifier = Modifier.weight(1f),
            contentPadding = PaddingValues(
                start = Space.MD.dp,
                end = Space.MD.dp,
                top = 4.dp,
                bottom = 110.dp,
            ),
            verticalArrangement = Arrangement.spacedBy(Space.MD.dp),
        ) {
            // 1. Оформление
            item(key = "sec_appearance") {
                SettingsGroup("Оформление") {
                    Column(
                        modifier = Modifier.padding(horizontal = Space.MD.dp, vertical = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text("Тема интерфейса и системной панели", style = AniType.body, color = pal.ink)
                        val skinIdx = SkinOptions.indexOfFirst { it.first == state.settings.themeSkin }.coerceAtLeast(0)
                        SegmentedControl(
                            options = SkinOptions.map { it.second },
                            selectedIndex = skinIdx,
                            onSelect = { idx ->
                                onUpdateSettings(state.settings.copy(themeSkin = SkinOptions[idx].first))
                            },
                        )
                    }
                    HairlineDivider()
                    SettingRow(
                        title = "Русские названия аниме",
                        subtitle = "Использовать базу animori-data",
                        trailing = {
                            Switch(
                                checked = state.settings.preferRussianTitles,
                                onCheckedChange = {
                                    onUpdateSettings(state.settings.copy(preferRussianTitles = it))
                                },
                            )
                        },
                    )
                }
            }

            // 2. Плеер
            item(key = "sec_player") {
                SettingsGroup("Плеер") {
                    SettingRow(
                        title = "Автопропуск опенинга",
                        subtitle = "Перескакивать OP-сегмент при начале воспроизведения",
                        trailing = {
                            Switch(
                                checked = state.settings.autoSkipOpening,
                                onCheckedChange = {
                                    onUpdateSettings(state.settings.copy(autoSkipOpening = it))
                                },
                            )
                        },
                    )
                    HairlineDivider()
                    SettingRow(
                        title = "Автопропуск эндинга",
                        subtitle = "Перескакивать ED-сегмент или переходить к следующей серии",
                        trailing = {
                            Switch(
                                checked = state.autoSkipEnding,
                                onCheckedChange = onToggleAutoSkipEnding,
                            )
                        },
                    )
                    HairlineDivider()
                    SettingRow(
                        title = "Автопереключение при начале ED (5 с)",
                        subtitle = "Через 5 секунд после начала эндинга включать следующую серию",
                        trailing = {
                            Switch(
                                checked = state.autoNextOnEnding,
                                onCheckedChange = onToggleAutoNextOnEnding,
                            )
                        },
                    )
                    HairlineDivider()
                    SettingRow(
                        title = "Авто-переключение источника",
                        subtitle = "Пробовать другую озвучку/источник при ошибке",
                        trailing = {
                            Switch(
                                checked = state.autoFallbackSource,
                                onCheckedChange = onToggleAutoFallback,
                            )
                        },
                    )
                    HairlineDivider()
                    SettingRow(
                        title = "Скрывать филлеры по умолчанию",
                        subtitle = "Включать фильтр «Только канон» при открытии тайтла",
                        trailing = {
                            Switch(
                                checked = state.hideFillersDefault,
                                onCheckedChange = onToggleHideFillers,
                            )
                        },
                    )
                    HairlineDivider()
                    SettingRow(
                        title = "Уведомления о новых сериях",
                        subtitle = "Оповещать о выходе эпизодов из «Смотрю» и «В планах»",
                        trailing = {
                            Switch(
                                checked = state.airingNotifications,
                                onCheckedChange = onToggleAiringNotifications,
                            )
                        },
                    )
                    HairlineDivider()
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = Space.MD.dp, vertical = 10.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text("Приоритет:", style = AniType.body, color = pal.ink)
                        AniChip(
                            label = "AniLiberty",
                            selected = state.sourcePriority == 0,
                            onClick = { onSetSourcePriority(0) },
                        )
                        AniChip(
                            label = "Kodik",
                            selected = state.sourcePriority == 1,
                            onClick = { onSetSourcePriority(1) },
                        )
                    }
                    if (state.pendingSyncCount > 0u) {
                        HairlineDivider()
                        SettingRow(
                            title = "Очередь авто-синхронизации: ${state.pendingSyncCount}",
                            subtitle = "Не удалось отправить на AniList/Shikimori в офлайне",
                            trailing = {
                                PrimaryButton(label = "Повторить", onClick = onFlushPendingSync)
                            },
                        )
                    }
                    HairlineDivider()
                    SettingRow(
                        title = "Автопереключение серий",
                        subtitle = "Переходить к следующей серии после завершения",
                        trailing = {
                            Switch(
                                checked = state.settings.autoNextEpisode,
                                onCheckedChange = {
                                    onUpdateSettings(state.settings.copy(autoNextEpisode = it))
                                },
                            )
                        },
                    )
                    HairlineDivider()
                    Column(
                        modifier = Modifier.padding(horizontal = Space.MD.dp, vertical = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text("Апскейлинг видео (GPU)", style = AniType.body, color = pal.ink)
                        val activeUpscale = normalizeAndroidUpscaleMode(state.settings.playerUpscale)
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            AndroidUpscaleModes.forEach { mode ->
                                AniChip(
                                    label = upscaleModeLabel(mode),
                                    selected = activeUpscale == mode,
                                    onClick = {
                                        if (state.settings.playerUpscale != mode) {
                                            onUpdateSettings(state.settings.copy(playerUpscale = mode))
                                        }
                                    },
                                )
                            }
                        }
                        Text(
                            text = upscaleModeDescription(activeUpscale),
                            style = AniType.caption,
                            color = pal.inkMuted,
                        )
                    }
                    HairlineDivider()
                    Column(
                        modifier = Modifier.padding(horizontal = Space.MD.dp, vertical = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text("Качество видео по умолчанию", style = AniType.body, color = pal.ink)
                        val qIdx = QualityDefaults.indexOfFirst { it.first == state.settings.preferredQuality }.coerceAtLeast(0)
                        SegmentedControl(
                            options = QualityDefaults.map { it.second },
                            selectedIndex = qIdx,
                            onSelect = { idx ->
                                onUpdateSettings(state.settings.copy(preferredQuality = QualityDefaults[idx].first))
                            },
                        )
                    }
                }
            }

            // 3. Каталог и сеть
            item(key = "sec_network") {
                SettingsGroup("Каталог и сеть") {
                    Column(
                        modifier = Modifier.padding(horizontal = Space.MD.dp, vertical = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text("Источник каталога", style = AniType.body, color = pal.ink)
                        val srcIdx = SourceOptions.indexOfFirst { it.first == state.settings.catalogSource }.coerceAtLeast(0)
                        SegmentedControl(
                            options = SourceOptions.map { it.second },
                            selectedIndex = srcIdx,
                            onSelect = { idx ->
                                onUpdateSettings(state.settings.copy(catalogSource = SourceOptions[idx].first))
                            },
                        )
                    }
                    HairlineDivider()
                    SettingRow(
                        title = "Цензура контента (18+ / Хентай)",
                        subtitle = "Скрывать взрослый контент в поиске, календаре и на главной",
                        trailing = {
                            Switch(
                                checked = state.settings.censorshipEnabled,
                                onCheckedChange = {
                                    onUpdateSettings(state.settings.copy(censorshipEnabled = it))
                                },
                            )
                        },
                    )
                    HairlineDivider()
                    val healthTitle = when {
                        !state.netHealth.online -> "Сеть: Офлайн"
                        state.netHealth.anilistBlocked -> "AniList недоступен (активен Shikimori)"
                        state.netHealth.anilistRateLimited -> "AniList: лимит запросов (${state.netHealth.retryAfterSecs}с)"
                        else -> "Сеть: Подключено"
                    }
                    SettingRow(
                        title = healthTitle,
                        trailing = {
                            if (state.netHealth.anilistBlocked) {
                                SecondaryButton(label = "Сбросить", onClick = onResetBreaker)
                            }
                        },
                    )
                    HairlineDivider()
                    Column(
                        modifier = Modifier.padding(horizontal = Space.MD.dp, vertical = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Text("Прокси (HTTP / SOCKS5)", style = AniType.body, color = pal.ink)
                        val pIdx = ProxyModes.indexOfFirst { it.first == proxyMode }.coerceAtLeast(0)
                        SegmentedControl(
                            options = ProxyModes.map { it.second },
                            selectedIndex = pIdx,
                            onSelect = { idx ->
                                val picked = ProxyModes[idx].first
                                proxyMode = picked
                                if (picked == FfiProxyMode.NONE || picked == FfiProxyMode.SYSTEM) {
                                    onUpdateProxy(picked, proxyUrl)
                                }
                            },
                        )
                        if (proxyMode == FfiProxyMode.HTTP || proxyMode == FfiProxyMode.SOCKS5) {
                            OutlinedTextField(
                                value = proxyUrl,
                                onValueChange = { proxyUrl = it },
                                placeholder = { Text("http://127.0.0.1:8080 или socks5h://127.0.0.1:1080") },
                                singleLine = true,
                                keyboardOptions = KeyboardOptions(
                                    keyboardType = KeyboardType.Uri,
                                    imeAction = ImeAction.Done,
                                    autoCorrectEnabled = false,
                                ),
                                keyboardActions = KeyboardActions(
                                    onDone = {
                                        focusManager.clearFocus()
                                        keyboard?.hide()
                                        onUpdateProxy(proxyMode, proxyUrl)
                                    },
                                ),
                                shape = RoundedCornerShape(Radius.MD.dp),
                                modifier = Modifier.fillMaxWidth(),
                            )
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                PrimaryButton(
                                    label = "Применить",
                                    onClick = {
                                        focusManager.clearFocus()
                                        keyboard?.hide()
                                        onUpdateProxy(proxyMode, proxyUrl)
                                    },
                                    modifier = Modifier.weight(1f),
                                )
                                SecondaryButton(
                                    label = if (state.testingProxy) "Проверка…" else "Проверить",
                                    enabled = !state.testingProxy,
                                    onClick = onTestProxy,
                                    modifier = Modifier.weight(1f),
                                )
                            }
                        } else {
                            SecondaryButton(
                                label = if (state.testingProxy) "Проверка сервисов…" else "Проверить доступность сервисов",
                                enabled = !state.testingProxy,
                                onClick = onTestProxy,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                        state.proxyDiagnostics?.let { probes ->
                            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                probes.forEach { p ->
                                    Text(
                                        text = if (p.ok) "${p.name}: OK (${p.latencyMs} мс)" else "${p.name}: ${p.detail.ifBlank { "Ошибка" }}",
                                        style = AniType.caption,
                                        color = if (p.ok) pal.green else pal.red,
                                    )
                                }
                            }
                        }
                    }
                }
            }

            // 4. Аккаунты и синхронизация
            item(key = "sec_accounts") {
                SettingsGroup("Аккаунты и синхронизация") {
                    Column(
                        modifier = Modifier.padding(Space.MD.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        val al = state.authStatus.anilist
                        if (al != null) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Column(Modifier.weight(1f)) {
                                    Text("AniList", style = AniType.caption, color = pal.inkMuted)
                                    Text(al.username, style = AniType.bodyStrong, color = pal.ink)
                                }
                                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                    PrimaryButton(label = "Синхр.", onClick = { onSyncAccount(FfiOAuthProvider.ANI_LIST) })
                                    SecondaryButton(label = "Выйти", tint = pal.red, onClick = { onDisconnectAccount(FfiOAuthProvider.ANI_LIST) })
                                }
                            }
                        } else {
                            Text("AniList: не подключён", style = AniType.captionStrong, color = pal.ink)
                            OutlinedTextField(
                                value = alToken,
                                onValueChange = { alToken = it },
                                placeholder = { Text("AniList Bearer токен") },
                                singleLine = true,
                                visualTransformation = if (alVisible) VisualTransformation.None else PasswordVisualTransformation(),
                                trailingIcon = {
                                    IconAction(
                                        icon = if (alVisible) Icons.Default.VisibilityOff else Icons.Default.Visibility,
                                        contentDescription = null,
                                        onClick = { alVisible = !alVisible },
                                    )
                                },
                                keyboardOptions = KeyboardOptions(
                                    imeAction = ImeAction.Done,
                                    autoCorrectEnabled = false,
                                ),
                                keyboardActions = KeyboardActions(
                                    onDone = {
                                        focusManager.clearFocus()
                                        keyboard?.hide()
                                        val tok = alToken
                                        alToken = ""
                                        onConnectAniList(tok)
                                    },
                                ),
                                shape = RoundedCornerShape(Radius.MD.dp),
                                modifier = Modifier.fillMaxWidth(),
                            )
                            PrimaryButton(
                                label = "Подключить AniList",
                                enabled = alToken.isNotBlank(),
                                onClick = {
                                    focusManager.clearFocus()
                                    keyboard?.hide()
                                    val tok = alToken
                                    alToken = ""
                                    onConnectAniList(tok)
                                },
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }

                    HairlineDivider()

                    Column(
                        modifier = Modifier.padding(Space.MD.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        val sh = state.authStatus.shikimori
                        if (sh != null) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Column(Modifier.weight(1f)) {
                                    Text("Shikimori", style = AniType.caption, color = pal.inkMuted)
                                    Text(sh.username, style = AniType.bodyStrong, color = pal.ink)
                                }
                                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                    PrimaryButton(label = "Синхр.", onClick = { onSyncAccount(FfiOAuthProvider.SHIKIMORI) })
                                    SecondaryButton(label = "Выйти", tint = pal.red, onClick = { onDisconnectAccount(FfiOAuthProvider.SHIKIMORI) })
                                }
                            }
                        } else {
                            Text("Shikimori: не подключён", style = AniType.captionStrong, color = pal.ink)
                            OutlinedTextField(
                                value = shikiInput,
                                onValueChange = { shikiInput = it },
                                placeholder = { Text("Никнейм или token:...") },
                                singleLine = true,
                                visualTransformation = if (shikiVisible) VisualTransformation.None else PasswordVisualTransformation(),
                                trailingIcon = {
                                    IconAction(
                                        icon = if (shikiVisible) Icons.Default.VisibilityOff else Icons.Default.Visibility,
                                        contentDescription = null,
                                        onClick = { shikiVisible = !shikiVisible },
                                    )
                                },
                                keyboardOptions = KeyboardOptions(
                                    imeAction = ImeAction.Done,
                                    autoCorrectEnabled = false,
                                ),
                                keyboardActions = KeyboardActions(
                                    onDone = {
                                        focusManager.clearFocus()
                                        keyboard?.hide()
                                        val v = shikiInput
                                        shikiInput = ""
                                        onConnectShikimori(v)
                                    },
                                ),
                                shape = RoundedCornerShape(Radius.MD.dp),
                                modifier = Modifier.fillMaxWidth(),
                            )
                            PrimaryButton(
                                label = "Подключить Shikimori",
                                enabled = shikiInput.isNotBlank(),
                                onClick = {
                                    focusManager.clearFocus()
                                    keyboard?.hide()
                                    val v = shikiInput
                                    shikiInput = ""
                                    onConnectShikimori(v)
                                },
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }

                        state.lastSync?.let { sync ->
                            Text(
                                "Последняя синхронизация: отправлено ${sync.pushed}, загружено ${sync.imported}",
                                style = AniType.caption,
                                color = pal.inkMuted,
                            )
                        }
                    }
                }
            }

            // 5. Хранилище и база русских названий
            item(key = "sec_storage") {
                SettingsGroup("Хранилище и данные") {
                    Column(
                        modifier = Modifier.padding(horizontal = Space.MD.dp, vertical = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text("Лимит кэша обложек", style = AniType.body, color = pal.ink)
                        val bIdx = CacheBudgets.indexOfFirst { it.first == state.settings.coverCacheBudgetMib }.coerceAtLeast(1)
                        SegmentedControl(
                            options = CacheBudgets.map { it.second },
                            selectedIndex = bIdx,
                            onSelect = { idx ->
                                onUpdateSettings(state.settings.copy(coverCacheBudgetMib = CacheBudgets[idx].first))
                            },
                        )
                    }
                    HairlineDivider()
                    SettingRow(
                        title = "Дисковый кэш обложек",
                        subtitle = "${state.blobStats.count} файлов · ${formatBytes(state.blobStats.totalBytes.toLong())} / ${formatBytes(state.blobStats.maxBytes.toLong())}",
                        trailing = {
                            SecondaryButton(
                                label = "Очистить",
                                tint = pal.red,
                                onClick = onClearCache,
                            )
                        },
                    )
                    HairlineDivider()
                    val dsSub = if (state.datasetStats.titlesCount > 0u) {
                        val date = state.datasetStats.builtAt?.take(10) ?: "—"
                        "${state.datasetStats.titlesCount} рус. названий · ${state.datasetStats.pairsCount} связей ($date)"
                    } else {
                        "База ещё не загружена"
                    }
                    SettingRow(
                        title = "База animori-data",
                        subtitle = dsSub,
                        trailing = {
                            if (state.syncingDataset) {
                                CircularProgressIndicator(color = pal.accent, strokeWidth = 2.5.dp, modifier = Modifier.size(24.dp))
                            } else {
                                SecondaryButton(label = "Обновить", onClick = onSyncDataset)
                            }
                        },
                    )
                }
            }

            item(key = "settings_nav_spacer") {
                Spacer(Modifier.windowInsetsPadding(WindowInsets.navigationBars))
            }
        }
    }
}

@Composable
private fun SettingsGroup(
    title: String,
    content: @Composable () -> Unit,
) {
    val pal = LocalPalette.current
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            text = title,
            style = AniType.captionStrong,
            color = pal.inkMuted,
            modifier = Modifier.padding(horizontal = 4.dp),
        )
        AppCard(Modifier.fillMaxWidth()) {
            Column(Modifier.fillMaxWidth()) { content() }
        }
    }
}
