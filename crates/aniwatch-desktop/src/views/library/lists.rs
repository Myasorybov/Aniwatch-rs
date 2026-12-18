use aniwatch_core::CoreCommand;
use aniwatch_types::{LoadPriority, WatchStatus};
use rust_glass::prelude::*;

use crate::image_cache::{DecodedImageKey, L1ImageCache};
use crate::runtime::CoreBridge;
use crate::theme::{
    cover_uv, draw_utility_card_bg, truncate_text, ApplePalette, AppleType, RADIUS_LG, RADIUS_SM,
    SPACE_MD, SPACE_SM, SPACE_XS,
};
use crate::views::card::format_watch_status_short;

use super::{LibraryAction, LibraryView};

const STATUS_TABS: [(WatchStatus, &str); 6] = [
    (WatchStatus::Watching, "Смотрю"),
    (WatchStatus::Repeating, "Пересматриваю"),
    (WatchStatus::Planning, "В планах"),
    (WatchStatus::Completed, "Просмотрено"),
    (WatchStatus::Paused, "Отложено"),
    (WatchStatus::Dropped, "Брошено"),
];

pub(super) fn draw_lists_tab(
    view: &mut LibraryView,
    ui: &mut Ui,
    bridge: &CoreBridge,
    cache: &mut L1ImageCache,
    pal: ApplePalette,
) -> LibraryAction {
    let mut action = LibraryAction::None;

    ui.horizontal(|ui| {
        ui.spacing = SPACE_XS;
        for (status, label) in STATUS_TABS {
            let active = view.active_status == status;
            if ui
                .add(Button::new(label).small().selected(active))
                .clicked()
                && !active
            {
                view.active_status = status;
                view.cached_rows_dirty = true;
            }
        }
        ui.space(SPACE_MD);
        let sort_label = if view.sort_by_title {
            "Сорт: По названию"
        } else {
            "Сорт: Недавние"
        };
        if ui.add(Button::new(sort_label).small()).clicked() {
            view.sort_by_title = !view.sort_by_title;
            view.cached_rows_dirty = true;
        }
        let total_count = view.collection.as_ref().map_or(0, |t| t.len());
        if !view.cached_rows.is_empty()
            && ui
                .add(Button::new("Поделиться").icon(Icon::Share).small())
                .on_hover_text(ui, "Скопировать ссылку на этот список")
                .clicked()
        {
            let title = format_watch_status_short(view.active_status);
            match bridge
                .core()
                .build_collection_magic_link(title, Some(view.active_status))
            {
                Ok(link) => {
                    ui.ctx.copy_text(link);
                    ui.ctx.toast(Some(Icon::Check), "Ссылка на список скопирована");
                }
                Err(err) => {
                    ui.ctx.toast(Some(Icon::Warning), err.to_string());
                }
            }
        }
        if total_count > view.cached_rows.len()
            && ui
                .add(Button::new("Вся коллекция").small())
                .on_hover_text(ui, "Скопировать ссылку на все списки")
                .clicked()
        {
            match bridge.core().build_collection_magic_link("Моя коллекция", None) {
                Ok(link) => {
                    ui.ctx.copy_text(link);
                    ui.ctx
                        .toast(Some(Icon::Check), "Ссылка на коллекцию скопирована");
                }
                Err(err) => {
                    ui.ctx.toast(Some(Icon::Warning), err.to_string());
                }
            }
        }
    });

    ui.space(SPACE_MD);

    view.ensure_sorted_rows();

    let rows = &view.cached_rows;
    let Some(table) = view.collection.as_ref().filter(|_| !rows.is_empty()) else {
        ui.space((ui.available_height() * 0.18).min(100.0));
        ui.horizontal_centered(|ui| {
            let mark = ui.allocate(vec2(68.0, 68.0));
            let mut p = ui.painter();
            p.fill(mark, 22.0, pal.link.alpha(0.13));
            p.icon(mark.center(), 36.0, Icon::Layers, pal.link);
        });
        ui.space(SPACE_XS);
        ui.horizontal_centered(|ui| {
            ui.styled_text(
                "В этом списке пока нет аниме",
                AppleType::tagline(),
                pal.ink,
            );
        });
        ui.horizontal_centered(|ui| {
            ui.styled_text(
                "Выберите аниме в каталоге и нажмите «В список» на его странице.",
                AppleType::caption(),
                pal.ink_muted,
            );
        });
        ui.space(SPACE_MD);
        return ui.horizontal_centered(|ui| {
            if ui
                .add(Button::new("Открыть каталог").icon(Icon::Grid).prominent())
                .clicked()
            {
                LibraryAction::OpenCatalog
            } else {
                LibraryAction::None
            }
        });
    };

    ScrollArea::new()
        .id("library-lists-scroll")
        .insets(0.0, 128.0)
        .show_rows(ui, 92.0, rows.len(), |ui, range| {
            let row_w = ui.available_width();
            for pos in range {
                let Some(row) = table.get(rows[pos]) else {
                    continue;
                };
                let media_id = row.media_id;
                let title = row.display_title(view.prefer_russian);
                let progress = row.progress;
                let episodes = row.episodes;
                let status = row.status;

                let row_rect = ui.allocate(vec2(row_w, 84.0));
                let card_resp = ui.interact(
                    ui.make_id(("lib-list-row", media_id.get())),
                    Rect {
                        min: row_rect.min,
                        max: vec2(row_rect.max.x - 190.0, row_rect.max.y),
                    },
                    Sense::Click,
                );
                if card_resp.clicked() {
                    action = LibraryAction::OpenDetail(media_id);
                }

                let tex = bridge.cached_image(
                    cache,
                    DecodedImageKey::thumbnail(media_id),
                    row.thumb_url,
                    LoadPriority::Preload,
                );

                let title_s = truncate_text(title, 52);
                let sub_s = match episodes {
                    Some(tot) => format!(
                        "{}  ·  {progress} / {tot} эп.",
                        format_watch_status_short(status)
                    ),
                    None => format!("{}  ·  {progress} эп.", format_watch_status_short(status)),
                };
                let t_layout = ui.layout_text(&title_s, &AppleType::body_strong());
                let sub_layout = ui.layout_text(&sub_s, &AppleType::caption());
                let pct = episodes
                    .filter(|&t| t > 0)
                    .map(|t| (f32::from(progress) / f32::from(t)).clamp(0.0, 1.0))
                    .unwrap_or(0.0);

                {
                    let mut p = ui.painter();
                    draw_utility_card_bg(&mut p, row_rect, pal);
                    if card_resp.hovered() {
                        p.stroke(row_rect, RADIUS_LG, 1.5, pal.accent);
                    }

                    let thumb_rect =
                        Rect::from_min_size(row_rect.min + vec2(12.0, 9.0), vec2(48.0, 66.0));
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

                    let bar_w = (row_rect.max.x - tx - 210.0).max(40.0);
                    let track =
                        Rect::from_min_size(vec2(tx, row_rect.max.y - 16.0), vec2(bar_w, 4.0));
                    p.fill(track, Corner::Capsule, pal.divider_soft);
                    if pct > 0.0 {
                        let fill = Rect::from_min_size(
                            track.min,
                            vec2((track.width() * pct).max(4.0), 4.0),
                        );
                        p.fill(fill, Corner::Capsule, pal.accent);
                    }
                }

                let btn_rect = Rect::from_min_size(
                    vec2(row_rect.max.x - 176.0, row_rect.center().y - 18.0),
                    vec2(164.0, 36.0),
                );
                ui.in_rect(("lib-actions", media_id.get()), btn_rect, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing = 8.0;
                        if ui.add(Button::new("+1 эп.").small().prominent()).clicked() {
                            bridge.dispatch(CoreCommand::SetWatchStatus {
                                media_id,
                                status,
                                progress: progress.saturating_add(1),
                            });
                        }
                        if ui
                            .add(Button::icon_only(Icon::Trash).small().tinted(pal.red))
                            .clicked()
                        {
                            bridge.dispatch(CoreCommand::DeleteCollection(media_id));
                        }
                    });
                });

                ui.space(SPACE_SM);
            }
        });

    action
}
