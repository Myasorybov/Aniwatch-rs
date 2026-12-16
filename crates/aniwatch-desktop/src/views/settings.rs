use aniwatch_core::CoreCommand;
use aniwatch_net::{ProxyMode as NetProxyMode, ProxySettings};
use aniwatch_store::{BlobStats, DatasetStats, StoredProxyMode};
use aniwatch_types::{
    AccountSyncSummary, AppSettings, AuthStatus, CatalogSource, ConnectAccountRequest, NetHealth,
    OAuthProvider, OAuthToken, PlayerUpscaleMode, ProxyDiagnostics, ThemeSkin,
};
use rust_glass::prelude::*;

use crate::image_cache::L1ImageCache;
use crate::player::{anime4k_shaders_installed, upscale_mode_label};
use crate::runtime::CoreBridge;
use crate::theme::{ApplePalette, AppleType, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::upscaler::UpscalerStatus;

const SKIN_LABELS: [&str; 3] = ["AMOLED", "Тёмная", "Светлая"];
const SOURCE_LABELS: [&str; 3] = ["Авто", "Shikimori", "AniList"];
const PROXY_LABELS: [&str; 4] = ["Выкл", "Система", "HTTP", "SOCKS5"];
const UPSCALE_MODES: [PlayerUpscaleMode; 5] = [
    PlayerUpscaleMode::Off,
    PlayerUpscaleMode::HighQuality,
    PlayerUpscaleMode::Anime4kFast,
    PlayerUpscaleMode::Anime4kQuality,
    PlayerUpscaleMode::Anime4kDenoise,
];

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
                        SettingsRow::new("Апскейлер видео (libmpv / Anime4K)")
                            .icon(Icon::Play, pal.accent)
                            .show(ui, |ui| {
                                let labels: [&str; 5] = [
                                    upscale_mode_label(UPSCALE_MODES[0]),
                                    upscale_mode_label(UPSCALE_MODES[1]),
                                    upscale_mode_label(UPSCALE_MODES[2]),
                                    upscale_mode_label(UPSCALE_MODES[3]),
                                    upscale_mode_label(UPSCALE_MODES[4]),
                                ];
                                let mut idx = UPSCALE_MODES
                                    .iter()
                                    .position(|&m| m == self.settings.player_upscale)
                                    .unwrap_or(0);
                                let prev = idx;
                                ComboBox::new(&mut idx, &labels).width(180.0).show(ui);
                                if idx != prev {
                                    self.settings.player_upscale = UPSCALE_MODES[idx];
                                    self.save_settings(bridge);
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

                        let ncnn_label = match bridge.upscaler_status() {
                            UpscalerStatus::Vulkan => "2× NCNN апскейл обложек (Vulkan)",
                            UpscalerStatus::Cpu => "2× NCNN апскейл обложек (CPU)",
                            UpscalerStatus::Unavailable => "2× NCNN апскейл обложек (модель не найдена)",
                        };
                        SettingsRow::new(ncnn_label)
                            .icon(Icon::Photo, pal.accent)
                            .show(ui, |ui| {
                                let prev = self.settings.enable_ncnn_upscale;
                                ui.add(Toggle::new(&mut self.settings.enable_ncnn_upscale));
                                if self.settings.enable_ncnn_upscale != prev {
                                    self.save_settings(bridge);
                                }
                            });

                        let shader_note = if self.shaders_installed {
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

                    // 5. Хранилище и кэш
                    section(ui, "Хранилище и кэш", |ui| {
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
