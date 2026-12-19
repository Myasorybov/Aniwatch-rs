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

fn collection_backup_path() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))?;
    let base = std::path::PathBuf::from(home);
    let downloads = base.join("Downloads");
    if downloads.is_dir() {
        Some(downloads.join("aniwatch-backup.json"))
    } else {
        Some(base.join("aniwatch-backup.json"))
    }
}

fn backup_to_json(
    collection: &[aniwatch_types::CollectionEntry],
    watch_positions: &[aniwatch_types::WatchPosition],
    tags: &[(u32, Vec<smol_str::SmolStr>)],
) -> Result<String, serde_json::Error> {
    let tags_map: serde_json::Map<String, serde_json::Value> = tags
        .iter()
        .map(|(id, list)| {
            (
                id.to_string(),
                serde_json::Value::Array(
                    list.iter()
                        .map(|t| serde_json::Value::String(t.to_string()))
                        .collect(),
                ),
            )
        })
        .collect();
    let root = serde_json::json!({
        "collection": collection,
        "watch_positions": watch_positions,
        "tags": tags_map,
    });
    serde_json::to_string_pretty(&root)
}

type ParsedBackup = (
    Vec<aniwatch_types::CollectionEntry>,
    Vec<aniwatch_types::WatchPosition>,
    Vec<(u32, Vec<smol_str::SmolStr>)>,
);

fn parse_backup_json(raw: &str) -> Option<ParsedBackup> {
    let val: serde_json::Value = serde_json::from_str(raw).ok()?;
    if let Some(obj) = val.as_object() {
        let collection = serde_json::from_value(obj.get("collection")?.clone()).ok()?;
        let watch_positions = obj
            .get("watch_positions")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let mut tags = Vec::new();
        if let Some(tmap) = obj.get("tags").and_then(|v| v.as_object()) {
            for (k, v) in tmap {
                if let (Ok(id), Some(arr)) = (k.parse::<u32>(), v.as_array()) {
                    let list: Vec<smol_str::SmolStr> = arr
                        .iter()
                        .filter_map(|x| x.as_str().map(smol_str::SmolStr::from))
                        .collect();
                    if !list.is_empty() {
                        tags.push((id, list));
                    }
                }
            }
        }
        return Some((collection, watch_positions, tags));
    }
    let collection = serde_json::from_value(val).ok()?;
    Some((collection, Vec::new(), Vec::new()))
}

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

    ui.space(SPACE_SM);
    ui.horizontal(|ui| {
        ui.spacing = SPACE_SM;
        let prev_q = view.list_query.clone();
        ui.add(
            TextEdit::new(&mut view.list_query)
                .search()
                .hint("Поиск в списке…")
                .width(240.0),
        );
        if view.list_query != prev_q {
            view.cached_rows_dirty = true;
        }
        if ui
            .add(Button::new("Экспорт JSON").icon(Icon::Download).small())
            .on_hover_text(ui, "Сохранить коллекцию, историю и теги в Downloads/aniwatch-backup.json")
            .clicked()
        {
            match (
                collection_backup_path(),
                bridge.core().list_collection(),
                bridge.core().list_all_watch_positions(),
                bridge.core().get_collection_tags(),
            ) {
                (Some(path), Ok(collection), Ok(watch_positions), Ok(tags)) => {
                    match backup_to_json(&collection, &watch_positions, &tags) {
                        Ok(json) => match std::fs::write(&path, json) {
                            Ok(()) => ui.ctx.toast(
                                Some(Icon::Check),
                                format!("Сохранено: {}", path.display()),
                            ),
                            Err(err) => ui.ctx.toast(Some(Icon::Warning), err.to_string()),
                        },
                        Err(err) => ui.ctx.toast(Some(Icon::Warning), err.to_string()),
                    }
                }
                (None, _, _, _) => ui
                    .ctx
                    .toast(Some(Icon::Warning), "Не найден домашний каталог"),
                _ => ui
                    .ctx
                    .toast(Some(Icon::Warning), "Не удалось собрать данные для экспорта"),
            }
        }
        if ui
            .add(Button::new("Импорт JSON").small())
            .on_hover_text(ui, "Загрузить из Downloads/aniwatch-backup.json (или старый aniwatch-collection.json)")
            .clicked()
        {
            match collection_backup_path() {
                Some(path) => match std::fs::read_to_string(&path) {
                    Ok(raw) => {
                        if let Some((collection, watch_positions, tags)) = parse_backup_json(&raw) {
                            let c_n = bridge
                                .core()
                                .import_collection_entries(&collection)
                                .unwrap_or(0);
                            let h_n = bridge
                                .core()
                                .import_watch_positions(&watch_positions)
                                .unwrap_or(0);
                            let _ = bridge.core().import_collection_tags(&tags);
                            view.reload_tags(bridge);
                            ui.ctx.toast(
                                Some(Icon::Check),
                                format!("Импортировано: {c_n} тайтлов, {h_n} позиций"),
                            );
                        } else {
                            ui.ctx
                                .toast(Some(Icon::Warning), "Неверный формат JSON-бэкапа");
                        }
                    }
                    Err(err) => ui.ctx.toast(Some(Icon::Warning), err.to_string()),
                },
                None => ui
                    .ctx
                    .toast(Some(Icon::Warning), "Не найден домашний каталог"),
            }
        }
        if ui
            .add(
                Button::new(if view.batch_mode {
                    "Готово"
                } else {
                    "Выбрать"
                })
                .small()
                .selected(view.batch_mode),
            )
            .clicked()
        {
            view.batch_mode = !view.batch_mode;
            if !view.batch_mode {
                view.batch_selected.clear();
            }
        }
    });

    let all_tags = view.all_unique_tags();
    if !all_tags.is_empty() {
        ui.space(SPACE_XS);
        ui.horizontal(|ui| {
            ui.spacing = SPACE_XS;
            ui.styled_text("Теги:", AppleType::fine_print(), pal.ink_muted);
            if ui
                .add(
                    Button::new("Все")
                        .small()
                        .selected(view.active_tag.is_none()),
                )
                .clicked()
                && view.active_tag.is_some()
            {
                view.active_tag = None;
                view.cached_rows_dirty = true;
            }
            for tag in all_tags.iter().take(10) {
                let active = view.active_tag.as_ref() == Some(tag);
                if ui.add(Button::new(tag.as_str()).small().selected(active)).clicked() {
                    view.active_tag = if active { None } else { Some(tag.clone()) };
                    view.cached_rows_dirty = true;
                }
            }
        });
    }

    if view.batch_mode {
        ui.space(SPACE_XS);
        let sel_count = view.batch_selected.len();
        ui.horizontal(|ui| {
            ui.spacing = SPACE_XS;
            if ui.add(Button::new("Выбрать все").small()).clicked() {
                if let Some(ref table) = view.collection {
                    for &idx in &view.cached_rows {
                        view.batch_selected.insert(table.media_ids[idx]);
                    }
                }
            }
            if sel_count > 0 {
                let ids: Box<[aniwatch_types::MediaId]> =
                    view.batch_selected.iter().copied().collect();
                let done_lbl = format!("В «Просмотрено» ({sel_count})");
                if ui.add(Button::new(&done_lbl).small()).clicked() {
                    bridge.dispatch(CoreCommand::BatchSetWatchStatus {
                        media_ids: ids.clone(),
                        status: WatchStatus::Completed,
                    });
                    view.batch_selected.clear();
                }
                let plan_lbl = format!("В «В планах» ({sel_count})");
                if ui.add(Button::new(&plan_lbl).small()).clicked() {
                    bridge.dispatch(CoreCommand::BatchSetWatchStatus {
                        media_ids: ids.clone(),
                        status: WatchStatus::Planning,
                    });
                    view.batch_selected.clear();
                }
                let del_lbl = format!("Удалить ({sel_count})");
                if ui
                    .add(Button::new(&del_lbl).small().tinted(pal.red))
                    .clicked()
                {
                    bridge.dispatch(CoreCommand::BatchDeleteCollection(ids));
                    view.batch_selected.clear();
                }
            }
        });
    }

    if let Some(edit_id) = view.tag_editor_for {
        ui.space(SPACE_XS);
        ui.horizontal(|ui| {
            ui.spacing = SPACE_XS;
            ui.styled_text("Тег:", AppleType::caption_strong(), pal.ink_muted);
            ui.add(
                TextEdit::new(&mut view.tag_input)
                    .hint("Например: любимое")
                    .width(200.0),
            );
            if ui.add(Button::new("Добавить").small().prominent()).clicked() {
                let new_tag = view.tag_input.trim().to_owned();
                if !new_tag.is_empty() {
                    let mut list = view.tags_for(edit_id).to_vec();
                    list.push(smol_str::SmolStr::from(new_tag));
                    let _ = bridge.core().set_media_tags(edit_id, list);
                    view.tag_input.clear();
                    view.reload_tags(bridge);
                }
            }
            let cur_tags = view.tags_for(edit_id).to_vec();
            for t in cur_tags {
                let chip_lbl = format!("{t} ×");
                if ui.add(Button::new(&chip_lbl).small()).clicked() {
                    let mut next = view.tags_for(edit_id).to_vec();
                    next.retain(|item| item != &t);
                    let _ = bridge.core().set_media_tags(edit_id, next);
                    view.reload_tags(bridge);
                }
            }
            if ui.add(Button::new("Закрыть").plain().small()).clicked() {
                view.tag_editor_for = None;
                view.tag_input.clear();
            }
        });
    }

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
                        max: vec2(row_rect.max.x - 240.0, row_rect.max.y),
                    },
                    Sense::Click,
                );
                if card_resp.clicked() {
                    if view.batch_mode {
                        if !view.batch_selected.insert(media_id) {
                            view.batch_selected.remove(&media_id);
                        }
                    } else {
                        action = LibraryAction::OpenDetail(media_id);
                    }
                }

                let tex = bridge.cached_image(
                    cache,
                    DecodedImageKey::thumbnail(media_id),
                    row.thumb_url,
                    LoadPriority::Preload,
                );

                let title_s = truncate_text(title, 52);
                let score_part = row
                    .score
                    .map(|s| format!("  ·  ★ {}", s.get() / 10))
                    .unwrap_or_default();
                let sub_s = match episodes {
                    Some(tot) => format!(
                        "{}  ·  {progress} / {tot} эп.{score_part}",
                        format_watch_status_short(status)
                    ),
                    None => format!(
                        "{}  ·  {progress} эп.{score_part}",
                        format_watch_status_short(status)
                    ),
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
                    vec2(row_rect.max.x - 230.0, row_rect.center().y - 18.0),
                    vec2(218.0, 36.0),
                );
                ui.in_rect(("lib-actions", media_id.get()), btn_rect, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing = 6.0;
                        if view.batch_mode {
                            let mut checked = view.batch_selected.contains(&media_id);
                            if ui.checkbox(&mut checked, "").clicked() {
                                if checked {
                                    view.batch_selected.insert(media_id);
                                } else {
                                    view.batch_selected.remove(&media_id);
                                }
                            }
                        } else {
                            let tag_active = view.tag_editor_for == Some(media_id);
                            if ui
                                .add(Button::icon_only(Icon::Star).small().selected(tag_active))
                                .on_hover_text(ui, "Теги")
                                .clicked()
                            {
                                view.tag_editor_for = if tag_active { None } else { Some(media_id) };
                                view.tag_input.clear();
                            }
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
                        }
                    });
                });

                ui.space(SPACE_SM);
            }
        });

    action
}
