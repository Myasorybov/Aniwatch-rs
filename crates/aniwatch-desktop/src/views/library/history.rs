use aniwatch_types::{ImageKey, ImageVariant, LoadPriority, MediaId};
use rust_glass::prelude::*;
use tokio_util::sync::CancellationToken;

use crate::image_cache::{DecodedImageKey, L1ImageCache};
use crate::runtime::{CoreBridge, ImageDecodeRequest};
use crate::theme::{
    ApplePalette, AppleType, RADIUS_LG, RADIUS_SM, SPACE_SM, cover_uv, draw_utility_card_bg,
    truncate_text,
};

use super::LibraryView;

pub(super) fn draw_history_tab(
    view: &LibraryView,
    ui: &mut Ui,
    bridge: &CoreBridge,
    cache: &mut L1ImageCache,
    pal: ApplePalette,
    upscale: bool,
) -> Option<MediaId> {
    let mut clicked_id = None;

    if view.history.is_empty() {
        ui.card(|ui| {
            ui.padded(vec2(24.0, 24.0), |ui| {
                ui.styled_text("История просмотра пуста", AppleType::body_strong(), pal.ink);
                ui.space(4.0);
                ui.styled_text(
                    "Начните смотреть любое аниме — здесь появятся недавние серии.",
                    AppleType::caption(),
                    pal.ink_muted,
                );
            });
        });
        return None;
    }

    ScrollArea::new()
        .id("library-history-scroll")
        .insets(0.0, 128.0)
        .show_rows(ui, 88.0, view.history.len(), |ui, range| {
            let row_w = ui.available_width();
            for i in range {
                let entry = &view.history[i];
                let title = if view.prefer_russian {
                    entry.russian_title.as_deref().unwrap_or(entry.title.as_str())
                } else {
                    entry.title.as_str()
                };

                let row_rect = ui.allocate(vec2(row_w, 80.0));
                let resp = ui.interact(
                    ui.make_id(("lib-hist", entry.media_id.get(), entry.episode.get())),
                    row_rect,
                    Sense::Click,
                );
                if resp.clicked() {
                    clicked_id = Some(entry.media_id);
                }

                let key = DecodedImageKey {
                    key: ImageKey {
                        id: aniwatch_types::ImageId::new(entry.media_id.as_nonzero()),
                        variant: ImageVariant::Thumb,
                    },
                    target_width: 112,
                    target_height: 156,
                    upscaled: upscale,
                };
                let tex = if let Some(hit) = cache.get(&key) {
                    Some(hit)
                } else {
                    if let Some(ref url) = entry.thumb_url {
                        bridge.request_image(ImageDecodeRequest {
                            media_id: entry.media_id,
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

                let title_s = truncate_text(title, 54);
                let pos_min = entry.position_sec / 60;
                let pos_sec = entry.position_sec % 60;
                let dur_min = entry.duration_sec / 60;
                let dur_sec = entry.duration_sec % 60;
                let sub_s = format!(
                    "Серия {}  ·  {pos_min:02}:{pos_sec:02} / {dur_min:02}:{dur_sec:02}",
                    entry.episode.get()
                );
                let t_layout = ui.layout_text(&title_s, &AppleType::body_strong());
                let sub_layout = ui.layout_text(&sub_s, &AppleType::caption());
                let pct = if entry.duration_sec > 0 {
                    (entry.position_sec as f32 / entry.duration_sec as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };

                let mut p = ui.painter();
                draw_utility_card_bg(&mut p, row_rect, pal);
                if resp.hovered() {
                    p.stroke(row_rect, RADIUS_LG, 1.5, pal.accent);
                }

                let thumb_rect =
                    Rect::from_min_size(row_rect.min + vec2(12.0, 8.0), vec2(46.0, 64.0));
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

                let track = Rect::from_min_size(
                    vec2(tx, row_rect.max.y - 14.0),
                    vec2((row_rect.max.x - tx - 24.0).max(40.0), 4.0),
                );
                p.fill(track, Corner::Capsule, pal.divider_soft);
                if pct > 0.0 {
                    p.fill(
                        Rect::from_min_size(track.min, vec2((track.width() * pct).max(4.0), 4.0)),
                        Corner::Capsule,
                        pal.accent,
                    );
                }

                ui.space(SPACE_SM);
            }
        });

    clicked_id
}
