use aniwatch_core::CoreCommand;
use aniwatch_net::{ProxyMode as NetProxyMode, ProxySettings};
use aniwatch_store::{BlobStats, DatasetStats, StoredProxyMode};
use aniwatch_types::{
    AccountSyncSummary, AppSettings, AuthStatus, CatalogSource, ConnectAccountRequest, NetHealth,
    OAuthProvider, OAuthToken, PlayerUpscaleMode, ProxyDiagnostics, ThemeSkin, WifiSyncSnapshot,
    WifiSyncSummary,
};
use rust_glass::prelude::*;

use smallvec::SmallVec;

use crate::image_cache::L1ImageCache;
use crate::player::{
    anime4k_shaders_installed, available_upscale_modes, effective_upscale_mode, upscale_mode_label,
};
use crate::runtime::CoreBridge;
use crate::theme::{ApplePalette, AppleType, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};

const SKIN_LABELS: [&str; 3] = ["AMOLED", "Тёмная", "Светлая"];
const SOURCE_LABELS: [&str; 3] = ["Авто", "Shikimori", "AniList"];
const QUALITY_LABELS: [&str; 3] = ["1080p", "720p", "480p"];
const CACHE_BUDGET_MIB: [u16; 4] = [128, 256, 512, 1024];
const CACHE_BUDGET_LABELS: [&str; 4] = ["128 МБ", "256 МБ", "512 МБ", "1 ГБ"];
const HUD_TIMEOUT_MS: [u32; 4] = [1500, 2500, 4000, 6000];
const HUD_TIMEOUT_LABELS: [&str; 4] = ["1.5 с", "2.5 с", "4 с", "6 с"];
const PROXY_LABELS: [&str; 4] = ["Выкл", "Система", "HTTP", "SOCKS5"];

pub struct SettingsView {
    pub(super) theme_skin: ThemeSkin,
    pub(super) glass_tint: f32,
    pub(super) reduce_transparency: bool,
    pub(super) settings: AppSettings,
    pub(super) blob_stats: BlobStats,
    pub(super) dataset_stats: DatasetStats,
    pub(super) net_health: NetHealth,
    pub(super) proxy_mode: StoredProxyMode,
    pub(super) proxy_url: String,
    pub(super) diagnostics: Option<ProxyDiagnostics>,
    pub(super) testing_proxy: bool,
    pub(super) auth_status: AuthStatus,
    pub(super) anilist_token: String,
    pub(super) shikimori_token: String,
    pub(super) last_sync: Option<AccountSyncSummary>,
    pub(super) auth_error: Option<String>,
    pub(super) shaders_installed: bool,
    pub(super) extra_prefs: aniwatch_store::StoredPlayerExtraPrefs,
    pub(super) adv_prefs: aniwatch_store::StoredPlayerAdvancedPrefs,
    pub(super) pending_sync_count: u32,
    pub(super) audio_lang_input: String,
    pub(super) sub_lang_input: String,
    pub(super) extra_prefs_dirty: bool,
    pub(super) wifi_sync: WifiSyncSnapshot,
    pub(super) wifi_device_name: String,
    pub(super) wifi_manual_addr: String,
    pub(super) wifi_pin_input: String,
}

impl SettingsView {
    #[must_use]
    pub fn new(bridge: &CoreBridge, settings: AppSettings) -> Self {
        let theme_skin = settings.theme_skin;
        let blob_stats = bridge.core().blob_stats().unwrap_or(BlobStats {
            count: 0,
            total_bytes: 0,
            max_bytes: 0,
        });
        let dataset_stats = bridge.core().dataset_stats().unwrap_or_default();
        let net_health = bridge.core().net_health();
        let auth_status = bridge.core().auth_status().unwrap_or_default();
        let stored_proxy = bridge.core().get_proxy_config().ok();
        let extra_prefs = bridge.core().get_player_extra_prefs().unwrap_or_default();
        let adv_prefs = bridge.core().get_player_advanced_prefs().unwrap_or_default();
        let pending_sync_count = bridge.core().get_pending_sync_count().unwrap_or(0);
        let audio_lang_input = extra_prefs
            .preferred_audio_lang
            .as_deref()
            .unwrap_or("")
            .to_owned();
        let sub_lang_input = extra_prefs
            .preferred_sub_lang
            .as_deref()
            .unwrap_or("")
            .to_owned();
        let wifi_sync = bridge.core().get_wifi_sync_snapshot();
        let wifi_device_name = wifi_sync.config.device_name.to_string();
        let (proxy_mode, proxy_url) = match stored_proxy {
            Some(cfg) => (cfg.mode, cfg.url.to_string()),
            None => (StoredProxyMode::None, String::new()),
        };

        Self {
            theme_skin,
            glass_tint: Theme::DEFAULT_GLASS_TINT,
            reduce_transparency: false,
            settings,
            blob_stats,
            dataset_stats,
            net_health,
            proxy_mode,
            proxy_url,
            diagnostics: None,
            testing_proxy: false,
            auth_status,
            anilist_token: String::new(),
            shikimori_token: String::new(),
            last_sync: None,
            auth_error: None,
            shaders_installed: anime4k_shaders_installed(),
            extra_prefs,
            adv_prefs,
            pending_sync_count,
            audio_lang_input,
            sub_lang_input,
            extra_prefs_dirty: false,
            wifi_sync,
            wifi_device_name,
            wifi_manual_addr: String::new(),
            wifi_pin_input: String::new(),
        }
    }

    pub fn apply_settings(&mut self, settings: AppSettings) {
        self.theme_skin = settings.theme_skin;
        self.settings = settings;
    }

    pub fn apply_net_health(&mut self, health: NetHealth) {
        self.net_health = health;
    }

    pub fn apply_cache_cleared(&mut self, stats: BlobStats) {
        self.blob_stats = stats;
    }

    pub fn apply_dataset_synced(&mut self, stats: DatasetStats) {
        self.dataset_stats = stats;
    }

    pub fn apply_proxy_diagnostics(&mut self, diag: ProxyDiagnostics) {
        self.testing_proxy = false;
        self.diagnostics = Some(diag);
    }

    pub fn apply_auth_status(&mut self, status: AuthStatus) {
        self.auth_status = status;
        self.auth_error = None;
    }

    pub fn apply_account_synced(&mut self, summary: AccountSyncSummary) {
        self.last_sync = Some(summary);
        self.auth_error = None;
    }

    pub fn apply_error(&mut self, msg: String) {
        self.testing_proxy = false;
        self.auth_error = Some(msg);
    }

    pub fn take_extra_prefs_dirty(&mut self) -> bool {
        std::mem::take(&mut self.extra_prefs_dirty)
    }

    pub fn apply_pending_sync_count(&mut self, count: u32) {
        self.pending_sync_count = count;
    }

    pub fn apply_wifi_sync_snapshot(&mut self, snapshot: WifiSyncSnapshot) {
        if self.wifi_device_name.trim().is_empty() {
            self.wifi_device_name = snapshot.config.device_name.to_string();
        }
        self.wifi_sync = snapshot;
    }

    pub fn apply_wifi_sync_completed(&mut self, summary: WifiSyncSummary, bridge: &CoreBridge) {
        self.wifi_sync.last_summary = Some(summary);
        self.extra_prefs = bridge.core().get_player_extra_prefs().unwrap_or_default();
        self.adv_prefs = bridge.core().get_player_advanced_prefs().unwrap_or_default();
        self.audio_lang_input = self
            .extra_prefs
            .preferred_audio_lang
            .as_deref()
            .unwrap_or("")
            .to_owned();
        self.sub_lang_input = self
            .extra_prefs
            .preferred_sub_lang
            .as_deref()
            .unwrap_or("")
            .to_owned();
        self.extra_prefs_dirty = true;
    }

    fn save_wifi_config(&self, bridge: &CoreBridge) {
        let mut cfg = self.wifi_sync.config.clone();
        let trimmed = self.wifi_device_name.trim();
        if !trimmed.is_empty() {
            cfg.device_name = smol_str::SmolStr::from(trimmed);
        }
        bridge.dispatch(CoreCommand::UpdateWifiSyncConfig(Box::new(cfg)));
    }

    fn save_adv_prefs(&mut self, bridge: &CoreBridge) {
        let _ = bridge.core().save_player_advanced_prefs(&self.adv_prefs);
        self.extra_prefs_dirty = true;
    }

    fn save_extra_prefs(&mut self, bridge: &CoreBridge) {
        self.extra_prefs.preferred_audio_lang = Some(self.audio_lang_input.trim())
            .filter(|s| !s.is_empty())
            .map(smol_str::SmolStr::from);
        self.extra_prefs.preferred_sub_lang = Some(self.sub_lang_input.trim())
            .filter(|s| !s.is_empty())
            .map(smol_str::SmolStr::from);
        let _ = bridge.core().save_player_extra_prefs(&self.extra_prefs);
        self.extra_prefs_dirty = true;
    }

    fn save_settings(&self, bridge: &CoreBridge) {
        bridge.dispatch(CoreCommand::UpdateSettings(Box::new(self.settings)));
    }

    fn apply_proxy(&self, bridge: &CoreBridge) {
        let raw = self.proxy_url.trim().to_owned();
        let mode = match self.proxy_mode {
            StoredProxyMode::None => NetProxyMode::None,
            StoredProxyMode::System => NetProxyMode::System,
            StoredProxyMode::Http => NetProxyMode::Http(raw.into_boxed_str()),
            StoredProxyMode::Socks5 => NetProxyMode::Socks5(raw.into_boxed_str()),
        };
        bridge.dispatch(CoreCommand::UpdateProxy(Box::new(ProxySettings {
            mode,
            username: None,
            password: None,
        })));
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        bridge: &CoreBridge,
        cache: &mut L1ImageCache,
        pal: ApplePalette,
    ) -> Option<ThemeSkin> {
        let mut new_skin = None;

        ScrollArea::new()
            .id("settings-scroll")
            .insets(SPACE_LG, 88.0)
            .content_width(880.0)
            .show(ui, |ui| {
                ui.padded(vec2(SPACE_LG, 0.0), |ui| {
                    ui.styled_text("Настройки", AppleType::display_md(), pal.ink);
                    ui.space(SPACE_MD);

                    // 1. Оформление
                    section(ui, "Оформление", |ui| {
                        SettingsRow::new("Тема интерфейса")
                            .icon(Icon::Palette, pal.accent)
                            .show(ui, |ui| {
                                let mut skin_idx = match self.theme_skin {
                                    ThemeSkin::Amoled => 0,
                                    ThemeSkin::Dark => 1,
                                    ThemeSkin::Light => 2,
                                };
                                let prev = skin_idx;
                                ComboBox::new(&mut skin_idx, &SKIN_LABELS).width(180.0).show(ui);
                                if skin_idx != prev {
                                    let picked = match skin_idx {
                                        1 => ThemeSkin::Dark,
                                        2 => ThemeSkin::Light,
                                        _ => ThemeSkin::Amoled,
                                    };
                                    self.theme_skin = picked;
                                    self.settings.theme_skin = picked;
                                    self.save_settings(bridge);
                                    new_skin = Some(picked);
                                }
                            });

                        SettingsRow::new("Плотность Liquid Glass")
                            .icon(Icon::Drop, pal.accent)
                            .show(ui, |ui| {
                                ui.add(Slider::new(&mut self.glass_tint, 0.0..=1.0).width(180.0));
                            });

                        SettingsRow::new("Уменьшить прозрачность")
                            .icon(Icon::Eye, pal.ink_muted)
                            .show(ui, |ui| {
                                ui.add(Toggle::new(&mut self.reduce_transparency));
                            });

                        SettingsRow::new("Русские названия аниме")
                            .icon(Icon::Info, pal.accent)
                            .show(ui, |ui| {
                                let prev = self.settings.prefer_russian_titles;
                                ui.add(Toggle::new(&mut self.settings.prefer_russian_titles));
                                if self.settings.prefer_russian_titles != prev {
                                    self.save_settings(bridge);
                                }
                            });
                    });

                    ui.space(SPACE_MD);

                    // 2. Плеер и апскейлинг
                    section(ui, "Плеер и апскейлинг", |ui| {
                        let modes = available_upscale_modes();
                        let mut active_mode = effective_upscale_mode(self.settings.player_upscale);
                        let labels: SmallVec<[&str; 6]> =
                            modes.iter().map(|&m| upscale_mode_label(m)).collect();
                        SettingsRow::new("Апскейлер видео")
                            .icon(Icon::Play, pal.accent)
                            .show(ui, |ui| {
                                let mut idx = modes
                                    .iter()
                                    .position(|&m| m == active_mode)
                                    .unwrap_or(0);
                                let prev = idx;
                                ComboBox::new(&mut idx, &labels).width(180.0).show(ui);
                                if idx != prev {
                                    if let Some(&picked) = modes.get(idx) {
                                        active_mode = picked;
                                        self.settings.player_upscale = picked;
                                        self.save_settings(bridge);
                                    }
                                }
                            });

                        SettingsRow::new("Автопропуск опенинга")
                            .icon(Icon::Forward, pal.accent)
                            .show(ui, |ui| {
                                let prev = self.settings.auto_skip_opening;
                                ui.add(Toggle::new(&mut self.settings.auto_skip_opening));
                                if self.settings.auto_skip_opening != prev {
                                    self.save_settings(bridge);
                                }
                            });

                        SettingsRow::new("Автопереключение серий")
                            .icon(Icon::Layers, pal.accent)
                            .show(ui, |ui| {
                                let prev = self.settings.auto_next_episode;
                                ui.add(Toggle::new(&mut self.settings.auto_next_episode));
                                if self.settings.auto_next_episode != prev {
                                    self.save_settings(bridge);
                                }
                            });

                        SettingsRow::new("Качество видео по умолчанию")
                            .icon(Icon::Sliders, pal.accent)
                            .show(ui, |ui| {
                                let mut q_idx = match self.settings.preferred_quality {
                                    720 => 1,
                                    480 => 2,
                                    _ => 0,
                                };
                                let prev = q_idx;
                                ComboBox::new(&mut q_idx, &QUALITY_LABELS).width(180.0).show(ui);
                                if q_idx != prev {
                                    self.settings.preferred_quality = match q_idx {
                                        1 => 720,
                                        2 => 480,
                                        _ => 1080,
                                    };
                                    self.save_settings(bridge);
                                }
                            });

                        SettingsRow::new("Автопропуск эндинга")
                            .icon(Icon::Forward, pal.green)
                            .show(ui, |ui| {
                                let prev = self.extra_prefs.auto_skip_ending;
                                ui.add(Toggle::new(&mut self.extra_prefs.auto_skip_ending));
                                if self.extra_prefs.auto_skip_ending != prev {
                                    self.save_extra_prefs(bridge);
                                }
                            });

                        SettingsRow::new("Автопереключение при начале ED (5 с)")
                            .icon(Icon::Forward, pal.accent)
                            .show(ui, |ui| {
                                let prev = self.extra_prefs.auto_next_on_ending;
                                ui.add(Toggle::new(&mut self.extra_prefs.auto_next_on_ending));
                                if self.extra_prefs.auto_next_on_ending != prev {
                                    self.save_extra_prefs(bridge);
                                }
                            });
                        ui.caption("Через 5 секунд после начала эндинга автоматически включится следующая серия. Во время отсчёта можно нажать «Отмена».");

                        SettingsRow::new("Автоскрытие HUD")
                            .icon(Icon::Eye, pal.accent)
                            .show(ui, |ui| {
                                let mut idx = HUD_TIMEOUT_MS
                                    .iter()
                                    .position(|&ms| ms == self.extra_prefs.hud_auto_hide_ms)
                                    .unwrap_or(1);
                                let prev = idx;
                                ComboBox::new(&mut idx, &HUD_TIMEOUT_LABELS).width(180.0).show(ui);
                                if idx != prev {
                                    self.extra_prefs.hud_auto_hide_ms = HUD_TIMEOUT_MS[idx];
                                    self.save_extra_prefs(bridge);
                                }
                            });

                        SettingsRow::new("Приоритет источников")
                            .icon(Icon::Layers, pal.accent)
                            .show(ui, |ui| {
                                let mut src_p = usize::from(self.adv_prefs.source_priority.min(1));
                                let prev = src_p;
                                ComboBox::new(&mut src_p, &["AniLiberty → Kodik", "Kodik → AniLiberty"])
                                    .width(190.0)
                                    .show(ui);
                                if src_p != prev {
                                    self.adv_prefs.source_priority = src_p as u8;
                                    self.save_adv_prefs(bridge);
                                }
                            });

                        SettingsRow::new("Авто-переключение при ошибке")
                            .icon(Icon::Warning, pal.orange)
                            .show(ui, |ui| {
                                let prev = self.adv_prefs.auto_fallback_source;
                                ui.add(Toggle::new(&mut self.adv_prefs.auto_fallback_source));
                                if self.adv_prefs.auto_fallback_source != prev {
                                    self.save_adv_prefs(bridge);
                                }
                            });

                        SettingsRow::new("Запоминать громкость / скорость")
                            .icon(Icon::Volume, pal.accent)
                            .show(ui, |ui| {
                                let prev_v = self.adv_prefs.remember_volume;
                                let prev_s = self.adv_prefs.remember_speed;
                                ui.toggle(&mut self.adv_prefs.remember_volume, "Громк.");
                                ui.space(SPACE_XS);
                                ui.toggle(&mut self.adv_prefs.remember_speed, "Скор.");
                                if self.adv_prefs.remember_volume != prev_v
                                    || self.adv_prefs.remember_speed != prev_s
                                {
                                    self.save_adv_prefs(bridge);
                                }
                            });

                        SettingsRow::new("Нормализация звука (dynaudnorm)")
                            .icon(Icon::Volume, pal.green)
                            .show(ui, |ui| {
                                let prev = self.adv_prefs.audio_normalize;
                                ui.add(Toggle::new(&mut self.adv_prefs.audio_normalize));
                                if self.adv_prefs.audio_normalize != prev {
                                    self.save_adv_prefs(bridge);
                                }
                            });

                        SettingsRow::new("Скрывать филлеры по умолчанию")
                            .icon(Icon::Check, pal.accent)
                            .show(ui, |ui| {
                                let prev = self.adv_prefs.hide_fillers_default;
                                ui.add(Toggle::new(&mut self.adv_prefs.hide_fillers_default));
                                if self.adv_prefs.hide_fillers_default != prev {
                                    self.save_adv_prefs(bridge);
                                }
                            });

                        SettingsRow::new("Уведомления о новых сериях")
                            .icon(Icon::Bell, pal.accent)
                            .show(ui, |ui| {
                                let prev = self.adv_prefs.airing_notifications;
                                ui.add(Toggle::new(&mut self.adv_prefs.airing_notifications));
                                if self.adv_prefs.airing_notifications != prev {
                                    self.save_adv_prefs(bridge);
                                }
                            });

                        SettingsRow::new("Discord Rich Presence")
                            .icon(Icon::User, pal.accent)
                            .show(ui, |ui| {
                                let prev = self.adv_prefs.discord_rpc_enabled;
                                let prev_h = self.adv_prefs.discord_rpc_hide_adult;
                                ui.toggle(&mut self.adv_prefs.discord_rpc_enabled, "Вкл");
                                ui.space(SPACE_XS);
                                ui.toggle(&mut self.adv_prefs.discord_rpc_hide_adult, "Скрыть 18+");
                                if self.adv_prefs.discord_rpc_enabled != prev
                                    || self.adv_prefs.discord_rpc_hide_adult != prev_h
                                {
                                    self.save_adv_prefs(bridge);
                                }
                            });

                        ui.space(SPACE_XS);
                        ui.horizontal(|ui| {
                            ui.spacing = SPACE_SM;
                            ui.add(
                                TextEdit::new(&mut self.audio_lang_input)
                                    .hint("Аудио (напр. rus, jpn)")
                                    .width(180.0),
                            );
                            ui.add(
                                TextEdit::new(&mut self.sub_lang_input)
                                    .hint("Субтитры (rus, off)")
                                    .width(180.0),
                            );
                            if ui.add(Button::new("Применить").small()).clicked() {
                                self.save_extra_prefs(bridge);
                                ui.ctx.toast(Some(Icon::Check), "Предпочтения дорожек сохранены");
                            }
                        });

                        let shader_note = if active_mode == PlayerUpscaleMode::AmdVideoSr {
                            "Увеличение до 2×. Нужны совместимая Radeon, AMD AMF и фильтр sr_amf в mpv. Если фильтр недоступен, апскейл отключится для этой серии."
                        } else if active_mode == PlayerUpscaleMode::RtxVsr {
                            "RTX Video Super Resolution (только Windows): требует NVIDIA RTX 20/30/40/50+, mpv ≥ 0.39 и включённый RTX VSR в NVIDIA App / Панели управления NVIDIA"
                        } else if self.shaders_installed {
                            "Шейдеры Anime4K установлены в ~/.local/share/aniwatch/shaders"
                        } else {
                            "Шейдеры Anime4K не найдены — используется встроенный GPU ewa_lanczossharp"
                        };
                        ui.caption(shader_note);
                    });

                    ui.space(SPACE_MD);

                    // 3. Каталог и сеть
                    section(ui, "Каталог и сеть", |ui| {
                        SettingsRow::new("Источник каталога")
                            .icon(Icon::Grid, pal.accent)
                            .show(ui, |ui| {
                                let mut src_idx = match self.settings.catalog_source {
                                    CatalogSource::Auto => 0,
                                    CatalogSource::Shikimori => 1,
                                    CatalogSource::AniList => 2,
                                };
                                let prev = src_idx;
                                ComboBox::new(&mut src_idx, &SOURCE_LABELS).width(180.0).show(ui);
                                if src_idx != prev {
                                    self.settings.catalog_source = match src_idx {
                                        1 => CatalogSource::Shikimori,
                                        2 => CatalogSource::AniList,
                                        _ => CatalogSource::Auto,
                                    };
                                    self.save_settings(bridge);
                                }
                            });

                        SettingsRow::new("Цензура контента (скрывать 18+ / Хентай)")
                            .icon(Icon::Eye, pal.accent)
                            .show(ui, |ui| {
                                let prev = self.settings.censorship_enabled;
                                ui.add(Toggle::new(&mut self.settings.censorship_enabled));
                                if self.settings.censorship_enabled != prev {
                                    self.save_settings(bridge);
                                }
                            });
                        ui.caption("По умолчанию включено. Отключите, чтобы показывать 18+ и Хентай в каталоге, поиске, на главной и в календаре.");

                        let health_text = if !self.net_health.online {
                            "Сеть: Офлайн"
                        } else if self.net_health.anilist_blocked {
                            "Сеть: AniList заблокирован (активен Shikimori)"
                        } else {
                            "Сеть: Подключено"
                        };
                        SettingsRow::new(health_text)
                            .icon(Icon::Wifi, if self.net_health.online { pal.green } else { pal.red })
                            .show(ui, |ui| {
                                if self.net_health.anilist_blocked
                                    && ui.add(Button::new("Сбросить блокировку").small()).clicked()
                                {
                                    bridge.dispatch(CoreCommand::ResetAniListCircuitBreaker);
                                }
                            });

                        SettingsRow::new("Режим прокси")
                            .icon(Icon::Sliders, pal.accent)
                            .show(ui, |ui| {
                                let mut p_idx = match self.proxy_mode {
                                    StoredProxyMode::None => 0,
                                    StoredProxyMode::System => 1,
                                    StoredProxyMode::Http => 2,
                                    StoredProxyMode::Socks5 => 3,
                                };
                                let prev = p_idx;
                                ComboBox::new(&mut p_idx, &PROXY_LABELS).width(180.0).show(ui);
                                if p_idx != prev {
                                    self.proxy_mode = match p_idx {
                                        1 => StoredProxyMode::System,
                                        2 => StoredProxyMode::Http,
                                        3 => StoredProxyMode::Socks5,
                                        _ => StoredProxyMode::None,
                                    };
                                    if matches!(self.proxy_mode, StoredProxyMode::None | StoredProxyMode::System) {
                                        self.apply_proxy(bridge);
                                    }
                                }
                            });

                        if matches!(self.proxy_mode, StoredProxyMode::Http | StoredProxyMode::Socks5) {
                            ui.space(SPACE_XS);
                            ui.horizontal(|ui| {
                                ui.spacing = SPACE_SM;
                                ui.add(
                                    TextEdit::new(&mut self.proxy_url)
                                        .hint("http://127.0.0.1:8080 или socks5h://127.0.0.1:1080")
                                        .width(360.0),
                                );
                                if ui.prominent_button("Применить").clicked() {
                                    self.apply_proxy(bridge);
                                }
                                if ui.button("Проверить").clicked() {
                                    self.testing_proxy = true;
                                    bridge.dispatch(CoreCommand::TestProxy);
                                }
                            });
                        }

                        if self.testing_proxy {
                            ui.space(SPACE_XS);
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.space(SPACE_XS);
                                ui.caption("Проверка доступности сервисов…");
                            });
                        } else if let Some(ref diag) = self.diagnostics {
                            ui.space(SPACE_XS);
                            for probe in &diag.probes {
                                let msg = if probe.ok {
                                    format!("{}: OK ({} мс)", probe.name, probe.latency_ms)
                                } else {
                                    format!("{}: Ошибка", probe.name)
                                };
                                ui.caption(&msg);
                            }
                        }
                    });

                    ui.space(SPACE_MD);

                    // 4. Аккаунты (AniList & Shikimori)
                    section(ui, "Синхронизация аккаунтов", |ui| {
                        let al_title = match &self.auth_status.anilist {
                            Some(acc) => format!("AniList: {}", acc.username),
                            None => "AniList: не подключён".to_owned(),
                        };
                        ui.styled_text(&al_title, AppleType::caption_strong(), pal.ink);
                        ui.space(4.0);
                        ui.horizontal(|ui| {
                            ui.spacing = SPACE_SM;
                            if self.auth_status.anilist.is_some() {
                                if ui.prominent_button("Синхронизировать").clicked() {
                                    bridge.dispatch(CoreCommand::SyncAccount(OAuthProvider::AniList));
                                }
                                if ui
                                    .add(Button::new("Отключить").tinted(pal.red))
                                    .clicked()
                                {
                                    bridge.dispatch(CoreCommand::DisconnectAccount(
                                        OAuthProvider::AniList,
                                    ));
                                }
                            } else {
                                ui.add(
                                    TextEdit::new(&mut self.anilist_token)
                                        .hint("AniList OAuth токен…")
                                        .password()
                                        .width(340.0),
                                );
                                if ui.prominent_button("Подключить").clicked() {
                                    let tok = self.anilist_token.trim().to_owned();
                                    if let Ok(token) = OAuthToken::try_from(tok) {
                                        bridge.dispatch(CoreCommand::ConnectAccount(Box::new(
                                            ConnectAccountRequest::AniListToken { token },
                                        )));
                                        self.anilist_token.clear();
                                    }
                                }
                            }
                        });

                        ui.space(SPACE_SM);
                        ui.separator();
                        ui.space(SPACE_SM);

                        let sh_title = match &self.auth_status.shikimori {
                            Some(acc) => format!("Shikimori: {}", acc.username),
                            None => "Shikimori: не подключён".to_owned(),
                        };
                        ui.styled_text(&sh_title, AppleType::caption_strong(), pal.ink);
                        ui.space(4.0);
                        ui.horizontal(|ui| {
                            ui.spacing = SPACE_SM;
                            if self.auth_status.shikimori.is_some() {
                                if ui.prominent_button("Синхронизировать").clicked() {
                                    bridge.dispatch(CoreCommand::SyncAccount(
                                        OAuthProvider::Shikimori,
                                    ));
                                }
                                if ui
                                    .add(Button::new("Отключить").tinted(pal.red))
                                    .clicked()
                                {
                                    bridge.dispatch(CoreCommand::DisconnectAccount(
                                        OAuthProvider::Shikimori,
                                    ));
                                }
                            } else {
                                ui.add(
                                    TextEdit::new(&mut self.shikimori_token)
                                        .hint("Shikimori OAuth токен…")
                                        .password()
                                        .width(340.0),
                                );
                                if ui.prominent_button("Подключить").clicked() {
                                    let tok = self.shikimori_token.trim().to_owned();
                                    if let Ok(token) = OAuthToken::try_from(tok) {
                                        bridge.dispatch(CoreCommand::ConnectAccount(Box::new(
                                            ConnectAccountRequest::ShikimoriToken {
                                                token,
                                                refresh_token: None,
                                                expires_at_ms: None,
                                            },
                                        )));
                                        self.shikimori_token.clear();
                                    }
                                }
                            }
                        });

                        if self.pending_sync_count > 0 {
                            ui.space(SPACE_XS);
                            ui.horizontal(|ui| {
                                ui.spacing = SPACE_SM;
                                ui.styled_text(
                                    &format!("Очередь авто-синхронизации: {}", self.pending_sync_count),
                                    AppleType::caption_strong(),
                                    pal.orange,
                                );
                                if ui.add(Button::new("Повторить отправку").small()).clicked() {
                                    bridge.dispatch(CoreCommand::FlushPendingSync);
                                }
                            });
                        }

                        if let Some(ref sync) = self.last_sync {
                            ui.space(SPACE_XS);
                            ui.caption(&format!(
                                "Последняя синхронизация: {} отправлено, {} загружено",
                                sync.pushed, sync.imported
                            ));
                        }
                        if let Some(ref err) = self.auth_error {
                            ui.space(SPACE_XS);
                            ui.styled_text(err, AppleType::caption(), pal.red);
                        }
                    });

                    ui.space(SPACE_MD);

                    // 5. Синхронизация по Wi-Fi
                    section(ui, "Синхронизация по Wi-Fi", |ui| {
                        SettingsRow::new("Включить Wi-Fi синхронизацию")
                            .icon(Icon::Wifi, if self.wifi_sync.running { pal.green } else { pal.ink_muted })
                            .show(ui, |ui| {
                                let prev = self.wifi_sync.config.enabled;
                                ui.add(Toggle::new(&mut self.wifi_sync.config.enabled));
                                if self.wifi_sync.config.enabled != prev {
                                    self.save_wifi_config(bridge);
                                }
                            });

                        let addr_info = match (&self.wifi_sync.local_ip, self.wifi_sync.running) {
                            (Some(ip), true) => format!("Сервер запущен: {ip}:{}", self.wifi_sync.listen_port),
                            (_, true) => format!("Сервер запущен на порту {}", self.wifi_sync.listen_port),
                            _ => "Отключено — включите, чтобы синхронизировать библиотеку и настройки в локальной сети".to_owned(),
                        };
                        ui.caption(&addr_info);

                        ui.space(SPACE_XS);
                        ui.horizontal(|ui| {
                            ui.spacing = SPACE_SM;
                            ui.add(
                                TextEdit::new(&mut self.wifi_device_name)
                                    .hint("Имя устройства")
                                    .width(240.0),
                            );
                            if ui.add(Button::new("Сохранить имя").small()).clicked() {
                                self.save_wifi_config(bridge);
                                ui.ctx.toast(Some(Icon::Check), "Имя устройства сохранено");
                            }
                        });

                        SettingsRow::new("Автосинхронизация в Wi-Fi сети")
                            .icon(Icon::Check, pal.accent)
                            .show(ui, |ui| {
                                let prev = self.wifi_sync.config.auto_sync;
                                ui.add(Toggle::new(&mut self.wifi_sync.config.auto_sync));
                                if self.wifi_sync.config.auto_sync != prev {
                                    self.save_wifi_config(bridge);
                                }
                            });

                        SettingsRow::new("Переносить скачанные серии")
                            .icon(Icon::Download, pal.accent)
                            .show(ui, |ui| {
                                let prev = self.wifi_sync.config.sync_downloads;
                                ui.add(Toggle::new(&mut self.wifi_sync.config.sync_downloads));
                                if self.wifi_sync.config.sync_downloads != prev {
                                    self.save_wifi_config(bridge);
                                }
                            });

                        ui.space(SPACE_XS);
                        ui.separator();
                        ui.space(SPACE_XS);

                        if let Some(ref pair) = self.wifi_sync.pairing {
                            ui.styled_text(
                                &format!(
                                    "Код сопряжения: {}   ({}:{})",
                                    pair.pin, pair.local_addr, pair.port
                                ),
                                AppleType::caption_strong(),
                                pal.green,
                            );
                            ui.space(4.0);
                            if ui.add(Button::new("Отменить сопряжение").small()).clicked() {
                                bridge.dispatch(CoreCommand::StopWifiPairing);
                            }
                        } else {
                            ui.horizontal(|ui| {
                                ui.spacing = SPACE_SM;
                                if ui.prominent_button("Показать PIN-код").clicked() {
                                    bridge.dispatch(CoreCommand::StartWifiPairing);
                                }
                                if ui.button("Найти в сети").clicked() {
                                    bridge.dispatch(CoreCommand::ScanWifiPeers);
                                }
                            });
                        }

                        if !self.wifi_sync.discovered_peers.is_empty() {
                            ui.space(SPACE_XS);
                            ui.styled_text("Найдены в сети:", AppleType::caption_strong(), pal.ink);
                            for peer in self.wifi_sync.discovered_peers.iter() {
                                let status_tag = if peer.paired {
                                    "сопряжён"
                                } else if peer.pairing_open {
                                    "ждёт PIN"
                                } else {
                                    "в сети"
                                };
                                let label = format!(
                                    "{} ({}:{}) · {}",
                                    peer.device_name, peer.addr, peer.port, status_tag
                                );
                                ui.horizontal(|ui| {
                                    ui.spacing = SPACE_SM;
                                    ui.caption(&label);
                                    if !peer.paired
                                        && ui.add(Button::new("Выбрать").small()).clicked()
                                    {
                                        self.wifi_manual_addr =
                                            format!("{}:{}", peer.addr, peer.port);
                                    }
                                });
                            }
                        }

                        ui.space(SPACE_XS);
                        ui.horizontal(|ui| {
                            ui.spacing = SPACE_SM;
                            ui.add(
                                TextEdit::new(&mut self.wifi_manual_addr)
                                    .hint("IP:порт (напр. 192.168.1.10:47832)")
                                    .width(260.0),
                            );
                            ui.add(
                                TextEdit::new(&mut self.wifi_pin_input)
                                    .hint("6-значный PIN")
                                    .width(130.0),
                            );
                            if ui.prominent_button("Сопрячь").clicked() {
                                let addr = self.wifi_manual_addr.trim().to_owned();
                                let pin = self.wifi_pin_input.trim().to_owned();
                                if !addr.is_empty() && pin.len() == 6 {
                                    bridge.dispatch(CoreCommand::PairWifiPeer {
                                        addr: addr.into_boxed_str(),
                                        pin: smol_str::SmolStr::from(pin),
                                    });
                                    self.wifi_pin_input.clear();
                                } else {
                                    ui.ctx.toast(
                                        Some(Icon::Warning),
                                        "Укажите IP:порт и 6-значный PIN-код",
                                    );
                                }
                            }
                        });

                        if !self.wifi_sync.paired_peers.is_empty() {
                            ui.space(SPACE_SM);
                            ui.separator();
                            ui.space(SPACE_XS);
                            ui.styled_text("Сопряжённые устройства:", AppleType::caption_strong(), pal.ink);
                            for peer in self.wifi_sync.paired_peers.iter() {
                                let state_txt = if peer.online { "онлайн" } else { "офлайн" };
                                let dl_txt = if peer.remote_downloads_count > 0 {
                                    format!(" · серий: {}", peer.remote_downloads_count)
                                } else {
                                    String::new()
                                };
                                let row_label = format!("{} ({state_txt}{dl_txt})", peer.device_name);
                                ui.horizontal(|ui| {
                                    ui.spacing = SPACE_SM;
                                    ui.styled_text(
                                        &row_label,
                                        AppleType::caption(),
                                        if peer.online { pal.green } else { pal.ink_muted },
                                    );
                                    if ui.add(Button::new("Синхр.").small()).clicked() {
                                        bridge.dispatch(CoreCommand::SyncWifiPeer {
                                            device_id: peer.device_id.clone(),
                                            include_downloads: self.wifi_sync.config.sync_downloads,
                                        });
                                    }
                                    if ui.add(Button::new("Серии").small()).clicked() {
                                        bridge.dispatch(CoreCommand::SyncWifiPeer {
                                            device_id: peer.device_id.clone(),
                                            include_downloads: true,
                                        });
                                    }
                                    if ui
                                        .add(Button::new("Отвязать").small().tinted(pal.red))
                                        .clicked()
                                    {
                                        bridge.dispatch(CoreCommand::UnpairWifiPeer(
                                            peer.device_id.clone(),
                                        ));
                                    }
                                });
                            }
                        }

                        if let Some(ref tr) = self.wifi_sync.transfer {
                            ui.space(SPACE_XS);
                            let done_mb = tr.bytes_transferred as f64 / (1024.0 * 1024.0);
                            let tot_mb = tr.total_bytes as f64 / (1024.0 * 1024.0);
                            ui.caption(&format!(
                                "Передача {}: серия {} ({}/{}) · {done_mb:.1} / {tot_mb:.1} МБ",
                                tr.media_title,
                                tr.episode,
                                tr.completed_files + 1,
                                tr.total_files,
                            ));
                        } else if self.wifi_sync.syncing {
                            ui.space(SPACE_XS);
                            ui.caption("Идёт синхронизация по Wi-Fi…");
                        }

                        if let Some(ref sum) = self.wifi_sync.last_summary {
                            ui.space(SPACE_XS);
                            ui.caption(&format!(
                                "Последняя Wi-Fi синхронизация ({}): ↓{} ↑{}, история: {}, теги: {}, озвучки: {}, серий: {}",
                                sum.peer_name,
                                sum.collection_imported,
                                sum.collection_pushed,
                                sum.history_imported,
                                sum.tags_merged,
                                sum.translations_merged,
                                sum.downloads_transferred,
                            ));
                        }
                        if let Some(ref err) = self.wifi_sync.last_error {
                            ui.space(SPACE_XS);
                            ui.styled_text(err, AppleType::caption(), pal.red);
                        }
                    });

                    ui.space(SPACE_MD);

                    // 6. Хранилище и кэш
                    section(ui, "Хранилище и кэш", |ui| {
                        SettingsRow::new("Лимит кэша обложек")
                            .icon(Icon::Folder, pal.accent)
                            .show(ui, |ui| {
                                let mut b_idx = CACHE_BUDGET_MIB
                                    .iter()
                                    .position(|&m| m == self.settings.cover_cache_budget_mib)
                                    .unwrap_or(1);
                                let prev = b_idx;
                                ComboBox::new(&mut b_idx, &CACHE_BUDGET_LABELS).width(180.0).show(ui);
                                if b_idx != prev {
                                    self.settings.cover_cache_budget_mib = CACHE_BUDGET_MIB[b_idx];
                                    self.save_settings(bridge);
                                }
                            });

                        let used_mb = self.blob_stats.total_bytes as f64 / (1024.0 * 1024.0);
                        let max_mb = self.blob_stats.max_bytes as f64 / (1024.0 * 1024.0);
                        let cache_label = format!(
                            "Дисковый кэш: {} файлов ({used_mb:.1} / {max_mb:.0} МБ)",
                            self.blob_stats.count
                        );
                        SettingsRow::new(&cache_label)
                            .icon(Icon::Folder, pal.accent)
                            .show(ui, |ui| {
                                if ui
                                    .add(
                                        Button::new("Очистить кэш")
                                            .icon(Icon::Trash)
                                            .small()
                                            .tinted(pal.red),
                                    )
                                    .clicked()
                                {
                                    cache.clear(ui.ctx);
                                    bridge.dispatch(CoreCommand::ClearCache);
                                }
                            });

                        SettingsRow::new("База русских названий (animori-data)")
                            .icon(Icon::Download, pal.accent)
                            .show(ui, |ui| {
                                if ui.add(Button::new("Обновить базу").small()).clicked() {
                                    bridge.dispatch(CoreCommand::SyncDataset);
                                }
                            });
                        let dataset_note = if self.dataset_stats.titles_count > 0 {
                            let built = self
                                .dataset_stats
                                .built_at
                                .as_deref()
                                .map(|s| s.get(..10).unwrap_or(s))
                                .unwrap_or("—");
                            format!(
                                "Загружено: {} русских названий, {} связей MAL↔AniList (сборка {})",
                                self.dataset_stats.titles_count,
                                self.dataset_stats.pairs_count,
                                built
                            )
                        } else {
                            "База ещё не загружена — нажмите «Обновить базу» или дождитесь фоновой синхронизации".to_owned()
                        };
                        ui.caption(&dataset_note);
                    });

                    ui.space(SPACE_LG);
                });
            });

        new_skin
    }
}
