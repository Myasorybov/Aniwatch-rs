use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use aniwatch_core::{CoreCommand, PrefetchTarget};
use aniwatch_types::soa::AiringTable;
use aniwatch_types::{LoadPriority, MediaId};
use rust_glass::context::Cursor;
use rust_glass::prelude::*;
use rust_glass::widgets::scroll::set_scroll_offset;
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::image_cache::{DecodedImageKey, L1ImageCache};
use crate::runtime::CoreBridge;
use crate::theme::{
    cover_uv, draw_utility_card_bg, ApplePalette, AppleType, RADIUS_LG, RADIUS_SM, SPACE_LG,
    SPACE_MD, SPACE_SM, SPACE_XS,
};
use crate::views::card::title_layout;

const DAYS_RU: [&str; 7] = ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"];
const CALENDAR_ROW_HEIGHT: f32 = 86.0;
const INITIAL_WARM_COUNT: usize = 16;

#[must_use]
pub fn weekday_index_from_unix_secs(unix_secs: i64) -> usize {
    // 1970-01-01 was a Thursday (index 3 in Mon=0..Sun=6).
    let days = unix_secs.div_euclid(86_400);
    ((days + 3).rem_euclid(7)) as usize
}

#[must_use]
pub fn format_countdown(airing_at_secs: i64, now_secs: i64) -> SmolStr {
    let diff = airing_at_secs - now_secs;
    if diff <= 0 {
        return SmolStr::new_static("Вышло");
    }
    let hours = diff / 3600;
    let mins = (diff % 3600) / 60;
    if hours >= 24 {
        let days = hours / 24;
        SmolStr::from(format!("Через {days} дн."))
    } else if hours > 0 {
        SmolStr::from(format!("Через {hours} ч {mins} м"))
    } else {
        SmolStr::from(format!("Через {mins} мин"))
    }
}

#[must_use]
pub fn format_day_count(count: usize) -> SmolStr {
    let mod100 = count % 100;
    let mod10 = count % 10;
    let word = if (11..=14).contains(&mod100) {
        "серий"
    } else if mod10 == 1 {
        "серия"
    } else if (2..=4).contains(&mod10) {
        "серии"
    } else {
        "серий"
    };
    SmolStr::from(format!("{count} {word}"))
}

pub struct CalendarView {
    prefer_russian: bool,
    selected_day: usize,
    only_my_list: bool,
    search_query: String,
    my_media_ids: HashSet<MediaId>,
    airing: AiringTable,
    day_buckets: [Vec<usize>; 7],
    loading: bool,
    error: Option<SmolStr>,
    day_cancel: CancellationToken,
    warm_cancel: CancellationToken,
    warmed_days: [bool; 7],
    active_requests_pending: bool,
    prefetched: HashSet<MediaId>,
}

impl CalendarView {
    #[must_use]
    pub fn new(prefer_russian: bool) -> Self {
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        Self {
            prefer_russian,
            selected_day: weekday_index_from_unix_secs(now_secs),
            only_my_list: false,
            search_query: String::new(),
            my_media_ids: HashSet::new(),
            airing: AiringTable::new(),
            day_buckets: std::array::from_fn(|_| Vec::new()),
            loading: true,
            error: None,
            day_cancel: CancellationToken::new(),
            warm_cancel: CancellationToken::new(),
            warmed_days: [false; 7],
            active_requests_pending: false,
            prefetched: HashSet::new(),
        }
    }

    pub fn set_prefer_russian(&mut self, prefer: bool) {
        self.prefer_russian = prefer;
    }

    pub fn set_my_media_ids(&mut self, ids: HashSet<MediaId>) {
        self.my_media_ids = ids;
    }

    pub fn set_loading(&mut self, loading: bool) {
        self.loading = loading;
        if loading {
            self.error = None;
        }
    }

    pub fn apply_error(&mut self, message: SmolStr) {
        self.loading = false;
        if self.airing.is_empty() {
            self.error = Some(message);
        }
    }

    pub fn cancel_active_requests(&mut self) {
        if self.active_requests_pending {
            self.day_cancel.cancel();
            self.day_cancel = CancellationToken::new();
            self.active_requests_pending = false;
        }
    }

    pub fn apply_airing(
        &mut self,
        table: AiringTable,
        bridge: &CoreBridge,
        cache: &mut L1ImageCache,
    ) {
        self.day_cancel.cancel();
        self.day_cancel = CancellationToken::new();
        self.warm_cancel.cancel();
        self.warm_cancel = CancellationToken::new();
        self.active_requests_pending = false;
        self.loading = false;
        self.error = None;
        self.warmed_days = [false; 7];

        for bucket in &mut self.day_buckets {
            bucket.clear();
        }
        for (idx, &airing_at) in table.airing_at_secs.iter().enumerate() {
            let day = weekday_index_from_unix_secs(airing_at);
            self.day_buckets[day].push(idx);
        }
        self.airing = table;

        self.warm_day(self.selected_day, INITIAL_WARM_COUNT, bridge, cache);
    }

    fn trigger_refresh(&mut self, bridge: &CoreBridge) {
        let reset_net = self.error.is_some() || self.airing.is_empty();
        self.loading = true;
        self.error = None;
        if reset_net {
            bridge.reset_network_and_reload(vec![CoreCommand::RefreshAiringSchedule]);
        } else {
            bridge.clear_image_cooldowns();
            bridge.dispatch(CoreCommand::RefreshAiringSchedule);
        }
    }

    #[must_use]
    pub fn needs_recovery(&self) -> bool {
        self.error.is_some() || (self.airing.is_empty() && !self.loading)
    }

    pub fn prepare_recovery(&mut self, cmds: &mut Vec<CoreCommand>) {
        if self.needs_recovery() {
            self.loading = true;
            self.error = None;
            cmds.push(CoreCommand::RefreshAiringSchedule);
        }
    }

    fn preload_thumb(
        &self,
        idx: usize,
        priority: LoadPriority,
        bridge: &CoreBridge,
        cache: &L1ImageCache,
    ) -> bool {
        let Some(url) = self.airing.thumb_urls[idx].as_ref() else {
            return false;
        };
        let key = DecodedImageKey::thumbnail(self.airing.media_ids[idx]);
        // Preloading must not promote off-screen rows ahead of visible ones in the LRU.
        if cache.contains(&key) {
            return false;
        }
        let cancel = match priority {
            LoadPriority::Background => &self.warm_cancel,
            _ => &self.day_cancel,
        };
        bridge.enqueue_image(key, url, priority, Some(cancel));
        true
    }

    fn warm_day(&self, day: usize, limit: usize, bridge: &CoreBridge, cache: &L1ImageCache) {
        for &idx in self.day_buckets[day].iter().take(limit) {
            self.preload_thumb(idx, LoadPriority::Background, bridge, cache);
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        bridge: &CoreBridge,
        cache: &mut L1ImageCache,
        pal: ApplePalette,
    ) -> Option<MediaId> {
        let mut clicked_id = None;
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        ui.padded(vec2(SPACE_LG, 0.0), |ui| {
            ui.space(SPACE_LG);
            ui.with_max_width(1020.0, |ui| {
                ui.horizontal(|ui| {
                    let left_w = (ui.available_width() - 140.0).max(200.0);
                    ui.vertical(left_w, |ui| {
                        ui.styled_text("Календарь выхода серий", AppleType::display_md(), pal.ink);
                        ui.space(SPACE_XS);
                        ui.styled_text(
                            "Расписание онгоингов по дням недели",
                            AppleType::caption(),
                            pal.ink_muted,
                        );
                    });
                    ui.horizontal_right(|ui| {
                        if self.loading {
                            ui.spinner();
                            ui.space(SPACE_XS);
                        }
                        if ui
                            .add_enabled(!self.loading, |ui| ui.add(Button::new("Обновить").small()))
                            .clicked()
                        {
                            self.trigger_refresh(bridge);
                        }
                    });
                });
                ui.space(SPACE_SM);

                let prev_day = self.selected_day;
                let prev_only = self.only_my_list;
                let prev_q = self.search_query.clone();
                ui.horizontal(|ui| {
                    ui.spacing = SPACE_MD;
                    ui.add(pal.segmented(&mut self.selected_day, &DAYS_RU).width(420.0));
                    if ui
                        .add(
                            Button::new("Только мои")
                                .small()
                                .selected(self.only_my_list),
                        )
                        .clicked()
                    {
                        self.only_my_list = !self.only_my_list;
                    }
                    ui.add(
                        TextEdit::new(&mut self.search_query)
                            .search()
                            .hint("Поиск…")
                            .width(180.0),
                    );
                });
                if !self.airing.is_empty() {
                    let q_hdr = self.search_query.trim().to_lowercase();
                    let count = self.day_buckets[self.selected_day]
                        .iter()
                        .filter(|&&idx| {
                            (!self.only_my_list
                                || self.my_media_ids.contains(&self.airing.media_ids[idx]))
                                && (q_hdr.is_empty()
                                    || self.airing.titles[idx].to_lowercase().contains(&q_hdr)
                                    || self.airing.russian_titles[idx]
                                        .as_deref()
                                        .is_some_and(|ru| ru.to_lowercase().contains(&q_hdr)))
                        })
                        .count();
                    let count_text = format_day_count(count);
                    ui.space(4.0);
                    ui.styled_text(&count_text, AppleType::caption(), pal.ink_muted);
                }
                if self.selected_day != prev_day
                    || self.only_my_list != prev_only
                    || self.search_query != prev_q
                {
                    self.cancel_active_requests();
                    set_scroll_offset(ui, "calendar-scroll", Vec2::ZERO);
                    ui.ctx.request_repaint();
                }
                ui.space(SPACE_MD);
            });

            let q = self.search_query.trim().to_lowercase();
            let visible_indices: Vec<usize> = self.day_buckets[self.selected_day]
                .iter()
                .copied()
                .filter(|&idx| {
                    if self.only_my_list
                        && !self.my_media_ids.contains(&self.airing.media_ids[idx])
                    {
                        return false;
                    }
                    if q.is_empty() {
                        return true;
                    }
                    self.airing.titles[idx].to_lowercase().contains(&q)
                        || self.airing.russian_titles[idx]
                            .as_deref()
                            .is_some_and(|ru| ru.to_lowercase().contains(&q))
                })
                .collect();
            let day_len = visible_indices.len();

            if self.loading && self.airing.is_empty() {
                ui.with_max_width(1020.0, |ui| {
                    ui.card(|ui| {
                        ui.padded(vec2(SPACE_LG, SPACE_LG), |ui| {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.space(SPACE_SM);
                                ui.styled_text(
                                    "Загрузка расписания онгоингов…",
                                    AppleType::body(),
                                    pal.ink_muted,
                                );
                            });
                        });
                    });
                });
                return;
            }

            if let Some(ref err) = self.error {
                if self.airing.is_empty() {
                    let err_text = err.clone();
                    let mut retry = false;
                    ui.with_max_width(1020.0, |ui| {
                        ui.card(|ui| {
                            ui.padded(vec2(SPACE_LG, SPACE_LG), |ui| {
                                ui.styled_text(
                                    "Не удалось загрузить расписание",
                                    AppleType::body_strong(),
                                    pal.ink,
                                );
                                ui.space(4.0);
                                ui.styled_text(
                                    err_text.as_str(),
                                    AppleType::caption(),
                                    pal.ink_muted,
                                );
                                ui.space(SPACE_SM);
                                if ui.add(Button::new("Повторить").small()).clicked() {
                                    retry = true;
                                }
                            });
                        });
                    });
                    if retry {
                        self.trigger_refresh(bridge);
                    }
                    return;
                }
            }

            if day_len == 0 {
                let mut refresh = false;
                ui.with_max_width(1020.0, |ui| {
                    ui.card(|ui| {
                        ui.padded(vec2(SPACE_LG, SPACE_LG), |ui| {
                            ui.styled_text(
                                "На этот день выходов не запланировано",
                                AppleType::body_strong(),
                                pal.ink,
                            );
                            ui.space(4.0);
                            ui.styled_text(
                                "Выберите другой день недели или обновите расписание.",
                                AppleType::caption(),
                                pal.ink_muted,
                            );
                            ui.space(SPACE_SM);
                            if ui.add(Button::new("Обновить").small()).clicked() {
                                refresh = true;
                            }
                        });
                    });
                });
                if refresh {
                    self.trigger_refresh(bridge);
                }
                return;
            }

            let prev_spacing = ui.spacing;
            ui.spacing = SPACE_SM;
            let mut all_visible_cached = true;
            let mut requested_any = false;
            let vis_range = ScrollArea::new()
                .id("calendar-scroll")
                .insets(0.0, 88.0)
                .content_width(1020.0)
                .show_rows(ui, CALENDAR_ROW_HEIGHT, day_len, |ui, range| {
                    let row_w = ui.available_width();
                    for pos in range.clone() {
                        let idx = visible_indices[pos];
                        let media_id = self.airing.media_ids[idx];
                        let title = if self.prefer_russian {
                            self.airing.russian_titles[idx]
                                .as_deref()
                                .filter(|s| !s.is_empty())
                                .unwrap_or(self.airing.titles[idx].as_str())
                        } else {
                            self.airing.titles[idx].as_str()
                        };
                        let episode = self.airing.episodes[idx];
                        let airing_at = self.airing.airing_at_secs[idx];
                        let countdown = format_countdown(airing_at, now_secs);

                        let row_rect = ui.allocate(vec2(row_w, CALENDAR_ROW_HEIGHT));
                        let resp = ui.interact(
                            ui.make_id(("cal-row", media_id.get(), episode.get())),
                            row_rect,
                            Sense::Click,
                        );
                        if resp.hovered() {
                            ui.ctx.cursor = Cursor::Pointer;
                            if self.prefetched.insert(media_id) {
                                let target = PrefetchTarget {
                                    media_id,
                                    mal_id: bridge.core().lookup_mal_id(media_id),
                                    title: self.airing.titles[idx].clone(),
                                    cover_url: self.airing.thumb_urls[idx].clone(),
                                };
                                bridge.dispatch(CoreCommand::PrefetchMedia(Box::new(target)));
                            }
                        }
                        if resp.clicked() {
                            clicked_id = Some(media_id);
                        }

                        let key = DecodedImageKey::thumbnail(media_id);
                        let tex = cache.get(&key);
                        if let (None, Some(url)) = (tex, self.airing.thumb_urls[idx].as_ref()) {
                            all_visible_cached = false;
                            requested_any = true;
                            bridge.enqueue_image(
                                key,
                                url,
                                LoadPriority::Visible,
                                Some(&self.day_cancel),
                            );
                        }

                        let ep_s = format!("Серия {}", episode.get());
                        let cd_layout =
                            ui.layout_text(countdown.as_str(), &AppleType::caption_strong());
                        let pill_w = cd_layout.size.x + 24.0;
                        let thumb_rect = Rect::from_min_size(
                            row_rect.min + vec2(12.0, 10.0),
                            vec2(48.0, 66.0),
                        );
                        let text_x = thumb_rect.max.x + 14.0;
                        let max_title_w = (row_rect.max.x - pill_w - 28.0 - text_x).max(120.0);
                        let t_layout =
                            title_layout(ui, title, AppleType::body_strong(), max_title_w, 1);
                        let ep_layout = ui.layout_text(&ep_s, &AppleType::caption());

                        let mut p = ui.painter();
                        draw_utility_card_bg(&mut p, row_rect, pal);
                        if resp.hovered() {
                            p.stroke(row_rect, RADIUS_LG, 1.5, pal.accent);
                        }

                        if let Some((img_id, iw, ih)) = tex {
                            p.image(
                                thumb_rect,
                                RADIUS_SM,
                                img_id,
                                cover_uv(iw, ih, thumb_rect),
                                Color::WHITE,
                            );
                        } else {
                            p.gradient(
                                thumb_rect,
                                RADIUS_SM,
                                pal.tile_2,
                                pal.surface_pearl,
                                vec2(0.4, 1.0),
                            );
                            p.icon(
                                thumb_rect.center(),
                                18.0,
                                Icon::Photo,
                                pal.ink_muted.alpha(0.46),
                            );
                        }

                        p.text(vec2(text_x, row_rect.min.y + 18.0), &t_layout, pal.ink);
                        p.text(
                            vec2(text_x, row_rect.min.y + 44.0),
                            &ep_layout,
                            pal.ink_muted,
                        );

                        let cd_color = if airing_at <= now_secs {
                            pal.green
                        } else {
                            pal.accent
                        };
                        let pill = Rect::from_min_size(
                            vec2(row_rect.max.x - pill_w - 16.0, row_rect.center().y - 15.0),
                            vec2(pill_w, 30.0),
                        );
                        p.fill(pill, Corner::Capsule, cd_color.alpha(0.14));
                        p.text_centered(pill, &cd_layout, cd_color, 1.0);
                    }
                    range
                });
            ui.spacing = prev_spacing;

            // Preload adjacent off-screen rows of the selected day without blocking visible items.
            let ahead = vis_range.end..(vis_range.end + 8).min(day_len);
            let behind = vis_range.start.saturating_sub(4)..vis_range.start;
            for pos in ahead.chain(behind) {
                let idx = self.day_buckets[self.selected_day][pos];
                requested_any |= self.preload_thumb(idx, LoadPriority::Preload, bridge, cache);
            }
            if requested_any {
                self.active_requests_pending = true;
            }

            // Once all visible rows on screen are cached, silently pre-warm one other weekday per pass.
            if all_visible_cached {
                for offset in 1..7 {
                    let day = (self.selected_day + offset) % 7;
                    if !self.warmed_days[day] {
                        self.warmed_days[day] = true;
                        self.warm_day(day, usize::MAX, bridge, cache);
                        break;
                    }
                }
            }
        });

        clicked_id
    }
}

#[cfg(test)]
mod tests {
    use std::num::{NonZeroU16, NonZeroU32};

    use aniwatch_types::{EpisodeNumber, SafeImageUrl, ThemeSkin};
    use rust_glass::headless::Headless;

    use super::*;
    use crate::image_cache::DecodedRgbaImage;

    #[test]
    fn weekday_mapping_matches_thursday_epoch() {
        assert_eq!(weekday_index_from_unix_secs(0), 3);
        assert_eq!(weekday_index_from_unix_secs(4 * 86_400), 0);
    }

    #[test]
    fn countdown_formats_correctly() {
        assert_eq!(format_countdown(100, 200), "Вышло");
        assert_eq!(format_countdown(1000, 100), "Через 15 мин");
        assert_eq!(format_countdown(7300, 100), "Через 2 ч 0 м");
        assert_eq!(format_countdown(200_000, 0), "Через 2 дн.");
    }

    #[test]
    fn format_day_count_pluralizes_russian_correctly() {
        assert_eq!(format_day_count(0), "0 серий");
        assert_eq!(format_day_count(1), "1 серия");
        assert_eq!(format_day_count(2), "2 серии");
        assert_eq!(format_day_count(5), "5 серий");
        assert_eq!(format_day_count(11), "11 серий");
        assert_eq!(format_day_count(21), "21 серия");
        assert_eq!(format_day_count(24), "24 серии");
    }

    #[test]
    fn calendar_view_buckets_days_and_renders_virtualized_rows() {
        let dir = std::env::temp_dir().join(format!("aniwatch-cal-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bridge = CoreBridge::start_for_test(&dir).unwrap();
        let mut cache = L1ImageCache::with_defaults();

        let mut table = AiringTable::new();
        let id1 = MediaId::new(NonZeroU32::new(101).unwrap());
        let id2 = MediaId::new(NonZeroU32::new(102).unwrap());
        let ep1 = EpisodeNumber::new(NonZeroU16::new(1).unwrap());
        // Day 0 (Monday = 4 * 86_400) and Day 1 (Tuesday = 5 * 86_400)
        table.push(
            id1,
            ep1,
            4 * 86_400 + 3600,
            SmolStr::new_static("Monday Anime"),
            Some(SmolStr::new_static("Аниме понедельника")),
            Some(SafeImageUrl::try_from("https://s4.anilist.co/101.jpg").unwrap()),
        );
        table.push(
            id2,
            ep1,
            5 * 86_400 + 3600,
            SmolStr::new_static("Tuesday Anime"),
            None,
            None,
        );

        let mut view = CalendarView::new(true);
        view.selected_day = 0;
        view.apply_airing(table, &bridge, &mut cache);
        assert_eq!(view.day_buckets[0], vec![0]);
        assert_eq!(view.day_buckets[1], vec![1]);
        assert!(!view.loading);

        let mut h = Headless::new(1024, 700, 1.0).unwrap();
        cache.insert(
            DecodedImageKey::thumbnail(id1),
            DecodedRgbaImage {
                width: 4,
                height: 4,
                rgba: vec![255; 4 * 4 * 4],
            },
            &mut h.ctx,
        );
        assert!(cache.get(&DecodedImageKey::thumbnail(id1)).is_some());

        let pal = ApplePalette::for_skin(ThemeSkin::Dark);
        h.ctx.begin_frame(vec2(1024.0, 700.0), 1.0, 0.0, &[]);
        let screen = h.ctx.screen;
        region(&mut h.ctx, "cal-test", screen, |ui| {
            ui.clip = screen;
            let clicked = view.show(ui, &bridge, &mut cache, pal);
            assert!(clicked.is_none());
        });
        h.ctx.end_frame();
        // Tuesday (day 1) should be warmed as soon as Monday's visible item is cached.
        assert!(view.warmed_days[1]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
