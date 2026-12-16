use std::path::PathBuf;

use aniwatch_core::CoreCommand;
use aniwatch_types::{
    DownloadStatus, ImageKey, ImageVariant, LoadPriority, MediaId, PlayerUpscaleMode,
};
use rust_glass::prelude::*;
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::image_cache::{DecodedImageKey, L1ImageCache};
use crate::player::{MediaSource, MpvLaunchRequest};
use crate::runtime::{CoreBridge, ImageDecodeRequest};
use crate::theme::{
    ApplePalette, AppleType, RADIUS_LG, RADIUS_SM, SPACE_SM, cover_uv, draw_utility_card_bg,
    truncate_text,
};

use super::LibraryView;

#[must_use]
pub fn make_offline_request(
    dl: &aniwatch_types::DownloadedEpisode,
    prefer_russian: bool,
    upscale_mode: PlayerUpscaleMode,
    auto_skip_opening: bool,
) -> MpvLaunchRequest {
    let base_title = if prefer_russian {
        dl.russian_title.as_deref().unwrap_or(dl.media_title.as_str())
    } else {
        dl.media_title.as_str()
    };
    let opening_skip = match (dl.opening_start_sec, dl.opening_end_sec) {
        (Some(s), Some(e)) if e > s => Some((
            u16::try_from(s).unwrap_or(u16::MAX),
            u16::try_from(e).unwrap_or(u16::MAX),
        )),
        _ => None,
    };
    MpvLaunchRequest {
        media_id: dl.media_id,
        episode: dl.episode.get(),
        title: SmolStr::from(format!("{base_title} — Серия {}", dl.episode.get())),
        source: MediaSource::LocalFile(PathBuf::from(dl.file_path.as_ref())),
        resume_sec: 0,
        referer: None,
        opening_skip,
        upscale_mode,
        auto_skip_opening,
    }
}

pub(super) enum DownloadAction {
    None,
    OpenDetail(MediaId),
    PlayOffline(Box<MpvLaunchRequest>),
}

pub(super) fn draw_downloads_tab(
    view: &LibraryView,
    ui: &mut Ui,
    bridge: &CoreBridge,
    cache: &mut L1ImageCache,
    pal: ApplePalette,
    upscale: bool,
) -> DownloadAction {
    let mut action = DownloadAction::None;

    if view.downloads.is_empty() {
        ui.card(|ui| {
            ui.padded(vec2(24.0, 24.0), |ui| {
                ui.styled_text("Загрузок нет", AppleType::body_strong(), pal.ink);
                ui.space(4.0);
                ui.styled_text(
                    "Скачивайте серии на странице тайтла для офлайн-просмотра.",
                    AppleType::caption(),
                    pal.ink_muted,
                );
            });
        });
        return action;
    }

    ScrollArea::new()
        .id("library-downloads-scroll")
        .insets(0.0, 128.0)
        .show_rows(ui, 94.0, view.downloads.len(), |ui, range| {
            let row_w = ui.available_width();
            for i in range {
                let dl = &view.downloads[i];
                let title = if view.prefer_russian {
                    dl.russian_title.as_deref().unwrap_or(dl.media_title.as_str())
                } else {
                    dl.media_title.as_str()
                };

                let row_rect = ui.allocate(vec2(row_w, 86.0));
                let card_resp = ui.interact(
                    ui.make_id(("lib-dl", dl.media_id.get(), dl.episode.get())),
                    Rect {
                        min: row_rect.min,
                        max: vec2(row_rect.max.x - 210.0, row_rect.max.y),
                    },
                    Sense::Click,
                );
                if card_resp.clicked() {
                    action = DownloadAction::OpenDetail(dl.media_id);
                }

                let key = DecodedImageKey {
                    key: ImageKey {
                        id: aniwatch_types::ImageId::new(dl.media_id.as_nonzero()),
                        variant: ImageVariant::Thumb,
                    },
                    target_width: 112,
                    target_height: 156,
                    upscaled: upscale,
                };
                let tex = if let Some(hit) = cache.get(&key) {
                    Some(hit)
                } else {
                    if let Some(ref url) = dl.thumb_url {
                        bridge.request_image(ImageDecodeRequest {
                            media_id: dl.media_id,
                            variant: ImageVariant::Thumb,
                            url: url.clone(),
                            priority: LoadPriority::Preload,
                            target_width: 112,
                            target_height: 156,
                            upscale,
                            cancel: CancellationToken::new(),
                        });
                    }
                    None
                };

                let title_s = truncate_text(title, 46);
                let status_str = match dl.status {
                    DownloadStatus::Queued => "В очереди".to_owned(),
                    DownloadStatus::Downloading => format!("Загрузка {}%", dl.progress_pct),
                    DownloadStatus::Completed => {
                        let mb = dl.downloaded_bytes as f64 / (1024.0 * 1024.0);
                        format!("Готово ({mb:.1} МБ)")
                    }
                    DownloadStatus::Failed => "Ошибка загрузки".to_owned(),
                    DownloadStatus::Cancelled => "Отменено".to_owned(),
                };
                let sub_s = format!(
                    "Серия {}  ·  {}  ·  {status_str}",
                    dl.episode.get(),
                    dl.translation_title
                );
                let t_layout = ui.layout_text(&title_s, &AppleType::body_strong());
                let sub_layout = ui.layout_text(&sub_s, &AppleType::caption());
                let pct = (f32::from(dl.progress_pct) / 100.0).clamp(0.0, 1.0);

                {
                    let mut p = ui.painter();
                    draw_utility_card_bg(&mut p, row_rect, pal);
                    if card_resp.hovered() {
                        p.stroke(row_rect, RADIUS_LG, 1.5, pal.accent);
                    }

                    let thumb_rect =
                        Rect::from_min_size(row_rect.min + vec2(12.0, 9.0), vec2(48.0, 68.0));
                    if let Some((img_id, iw, ih)) = tex {
                        p.image(
                            thumb_rect,
                            RADIUS_SM,
                            img_id,
                            cover_uv(iw, ih, thumb_rect),
                            Color::WHITE,
                        );
                    } else {
                        p.fill(thumb_rect, RADIUS_SM, pal.tile_2);
                    }

                    let tx = thumb_rect.max.x + 14.0;
                    p.text(vec2(tx, row_rect.min.y + 14.0), &t_layout, pal.ink);
                    p.text(vec2(tx, row_rect.min.y + 38.0), &sub_layout, pal.ink_muted);

                    if dl.status != DownloadStatus::Completed {
                        let track = Rect::from_min_size(
                            vec2(tx, row_rect.max.y - 16.0),
                            vec2((row_rect.max.x - tx - 220.0).max(40.0), 4.0),
                        );
                        p.fill(track, Corner::Capsule, pal.divider_soft);
                        p.fill(
                            Rect::from_min_size(track.min, vec2((track.width() * pct).max(4.0), 4.0)),
                            Corner::Capsule,
                            pal.accent,
                        );
                    }
                }

                let btn_rect = Rect::from_min_size(
                    vec2(row_rect.max.x - 196.0, row_rect.center().y - 18.0),
                    vec2(184.0, 36.0),
                );
                ui.in_rect(("lib-dl-acts", dl.media_id.get(), dl.episode.get()), btn_rect, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing = 8.0;
                        match dl.status {
                            DownloadStatus::Completed => {
                                if ui
                                    .add(Button::new("Смотреть").icon(Icon::Play).small().prominent())
                                    .clicked()
                                {
                                    let settings = bridge.core().get_settings().unwrap_or_default();
                                    let req = make_offline_request(
                                        dl,
                                        view.prefer_russian,
                                        settings.player_upscale,
                                        settings.auto_skip_opening,
                                    );
                                    action = DownloadAction::PlayOffline(Box::new(req));
                                }
                            }
                            DownloadStatus::Queued | DownloadStatus::Downloading => {
                                if ui.add(Button::new("Отмена").small()).clicked() {
                                    bridge.dispatch(CoreCommand::CancelDownload {
                                        media_id: dl.media_id,
                                        episode: dl.episode,
                                    });
                                }
                            }
                            DownloadStatus::Failed | DownloadStatus::Cancelled => {
                                if ui.add(Button::new("Повтор").small()).clicked() {
                                    bridge.dispatch(CoreCommand::RetryDownload {
                                        media_id: dl.media_id,
                                        episode: dl.episode,
                                    });
                                }
                            }
                        }
                        if ui
                            .add(Button::icon_only(Icon::Trash).small().tinted(pal.red))
                            .clicked()
                        {
                            bridge.dispatch(CoreCommand::DeleteDownload {
                                media_id: dl.media_id,
                                episode: dl.episode,
                            });
                        }
                    });
                });

                ui.space(SPACE_SM);
            }
        });

    action
}
