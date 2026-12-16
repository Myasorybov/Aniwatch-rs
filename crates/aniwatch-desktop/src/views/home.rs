use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use aniwatch_core::{CoreCommand, PrefetchTarget};
use aniwatch_types::soa::CollectionTable;
use aniwatch_types::{
    CatalogSort, HomeFeedPage, HomeSnapshot, ImageKey, ImageVariant, LoadPriority, MediaDetail,
    MediaId, SafeImageUrl, ShelfKind, WatchStatus,
};
use rust_glass::prelude::*;
use rust_glass::widgets::scroll::{scroll_offset, set_scroll_offset};
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::image_cache::{synthetic_image_media_id, DecodedImageKey, L1ImageCache};
use crate::runtime::{CoreBridge, ImageDecodeRequest};
use crate::theme::{
    cover_uv, draw_product_shadow, draw_utility_card_bg, ApplePalette, AppleType, RADIUS_LG,
    RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL,
};
use crate::views::card::{
    compute_grid_layout, ensure_poster_loaded, title_layout, visible_items, CardGrid, CardRenderer,
    GridLayout, MediaCardData,
};
use crate::views::detail::warm_detail_header_textures;

const HOME_FEED_SURFACE_ID: u16 = 2;

#[derive(Clone, Copy, Debug)]
pub enum HomeAction {
    None,
    OpenDetail(MediaId),
    QuickNav(CatalogSort),
}

struct ContinueItem {
    media_id: MediaId,
    title: SmolStr,
    progress: Option<f32>,
    progress_label: SmolStr,
    thumb_url: Option<SafeImageUrl>,
}

struct ShelfSection {
    kind: ShelfKind,
    title: &'static str,
    cards: Vec<MediaCardData>,
}

pub struct HomeView {
    prefer_russian: bool,
    shelves: Vec<ShelfSection>,
    collection: Option<Arc<CollectionTable>>,
    continue_items: Vec<ContinueItem>,

    spotlight_ids: Vec<MediaId>,
    spotlight_idx: usize,
    spotlight_nonce: u64,
    spotlight_last_ms: Option<u64>,
    spotlight_details: HashMap<MediaId, MediaDetail>,
    spotlight_requested: HashSet<MediaId>,

    feed: CardGrid,
    feed_page: u16,
    feed_has_more: bool,
    feed_loading: bool,
    prefetched: HashSet<MediaId>,
}

impl HomeView {
    #[must_use]
    pub fn new(prefer_russian: bool) -> Self {
        Self {
            prefer_russian,
            shelves: Vec::new(),
            collection: None,
            continue_items: Vec::new(),
            spotlight_ids: Vec::new(),
            spotlight_idx: 0,
            spotlight_nonce: fresh_spotlight_nonce(),
            spotlight_last_ms: None,
            spotlight_details: HashMap::new(),
            spotlight_requested: HashSet::new(),
            feed: CardGrid::default(),
            feed_page: 0,
            feed_has_more: true,
            feed_loading: false,
            prefetched: HashSet::new(),
        }
    }

    #[must_use]
    pub fn first_media_id(&self) -> Option<MediaId> {
        self.spotlight_ids
            .first()
            .copied()
            .or_else(|| {
                self.shelves
                    .first()
                    .and_then(|s| s.cards.first().map(|c| c.id))
            })
            .or_else(|| self.feed.first_id())
    }

    pub fn set_prefer_russian(&mut self, prefer: bool) {
        if self.prefer_russian != prefer {
            self.prefer_russian = prefer;
            self.rebuild_continue_items();
        }
    }

    pub fn reset_feed(&mut self) {
        self.feed = CardGrid::default();
        self.feed_page = 0;
        self.feed_has_more = true;
        self.feed_loading = false;
        self.prefetched.clear();
    }

    pub fn apply_home_snapshot(&mut self, snap: &HomeSnapshot, bridge: &CoreBridge) {
        self.shelves.clear();

        for shelf in snap.shelves.iter() {
            let mut cards = Vec::with_capacity(shelf.cards.len());
            for i in 0..shelf.cards.len() {
                cards.push(MediaCardData::from_table(&shelf.cards, i));
            }
            let title = match shelf.kind {
                ShelfKind::Trending => "В тренде сейчас",
                ShelfKind::Airing => "Онгоинги сезона",
                ShelfKind::Top => "Топ рейтинга",
                ShelfKind::Genre => "Популярное",
                ShelfKind::Recommended => "Рекомендуем",
            };
            self.shelves.push(ShelfSection {
                kind: shelf.kind,
                title,
                cards,
            });
        }

        let current_year = if snap.generated_at_ms > 0 {
            aniwatch_types::season_and_year_from_unix_secs(snap.generated_at_ms / 1000).1
        } else {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            aniwatch_types::season_and_year_from_unix_secs(secs).1
        };

        let all_present = self.spotlight_ids.len() >= aniwatch_types::SPOTLIGHT_LIMIT
            && self
                .spotlight_ids
                .iter()
                .all(|id| snap.shelves.iter().any(|s| s.cards.ids.contains(id)));
        let keep_initial_on_bg_swr = snap.generated_at_ms > 0
            && !snap.from_cache
            && all_present
            && self
                .spotlight_last_ms
                .is_some_and(|prev| snap.generated_at_ms.saturating_sub(prev) < 5_000);

        if snap.generated_at_ms == 0 {
            self.spotlight_ids = aniwatch_types::select_spotlight_ids(
                &snap.shelves,
                current_year,
                0,
                &[],
                aniwatch_types::SPOTLIGHT_LIMIT,
            );
        } else if !keep_initial_on_bg_swr {
            let avoid = std::mem::take(&mut self.spotlight_ids);
            if self.spotlight_last_ms.is_some() {
                self.spotlight_nonce =
                    aniwatch_types::splitmix64(self.spotlight_nonce ^ snap.generated_at_ms) | 1;
            }
            self.spotlight_ids = aniwatch_types::select_spotlight_ids(
                &snap.shelves,
                current_year,
                self.spotlight_nonce,
                &avoid,
                aniwatch_types::SPOTLIGHT_LIMIT,
            );
            self.spotlight_last_ms = Some(snap.generated_at_ms);
        } else {
            self.spotlight_last_ms = Some(snap.generated_at_ms);
        }

        self.spotlight_details
            .retain(|id, _| self.spotlight_ids.contains(id));
        self.spotlight_requested
            .retain(|id| self.spotlight_ids.contains(id));

        if self.spotlight_idx >= self.spotlight_ids.len() {
            self.spotlight_idx = 0;
        }
        self.dispatch_spotlight_prefetch(bridge);

        if self.feed.is_empty() && !self.feed_loading {
            self.feed_loading = true;
            bridge.dispatch(CoreCommand::LoadHomeFeedPage { page: 1 });
        }
    }

    fn dispatch_spotlight_prefetch(&mut self, bridge: &CoreBridge) {
        let count = self.spotlight_ids.len();
        if count == 0 {
            return;
        }
        let cur = self.spotlight_idx % count;
        if let Some(&first_id) = self.spotlight_ids.get(cur) {
            let ready = self
                .spotlight_details
                .get(&first_id)
                .is_some_and(|d| d.banner_url.is_some());
            if !ready {
                self.spotlight_requested.insert(first_id);
                bridge.dispatch(CoreCommand::LoadSpotlight(first_id));
            }
        }
        if count > 1 {
            let mut order = Vec::with_capacity(count);
            order.push((cur + 1) % count);
            order.push((cur + count - 1) % count);
            for i in 0..count {
                if i != cur && !order.contains(&i) {
                    order.push(i);
                }
            }
            let mut prefetch_ids = Vec::with_capacity(count - 1);
            for idx in order {
                let id = self.spotlight_ids[idx];
                let ready = self
                    .spotlight_details
                    .get(&id)
                    .is_some_and(|d| d.banner_url.is_some());
                if !ready && self.spotlight_requested.insert(id) {
                    prefetch_ids.push(id);
                }
            }
            if !prefetch_ids.is_empty() {
                bridge.dispatch(CoreCommand::PrefetchSpotlight(
                    prefetch_ids.into_boxed_slice(),
                ));
            }
        }
    }

    pub fn apply_spotlight(
        &mut self,
        detail: MediaDetail,
        bridge: &CoreBridge,
        cache: &mut L1ImageCache,
        upscale: bool,
    ) {
        let id = detail.card.id;
        if !self.spotlight_ids.contains(&id) {
            return;
        }
        let count = self.spotlight_ids.len();
        let priority = if count > 0 {
            let cur = self.spotlight_idx % count;
            let prev = (cur + count - 1) % count;
            let next = (cur + 1) % count;
            if self.spotlight_ids[cur] == id
                || self.spotlight_ids[prev] == id
                || self.spotlight_ids[next] == id
            {
                LoadPriority::Visible
            } else {
                LoadPriority::Preload
            }
        } else {
            LoadPriority::Preload
        };
        warm_detail_header_textures(&detail, priority, upscale, cache, bridge);
        self.spotlight_details.insert(id, detail);
    }

    fn warm_spotlight_index(
        &mut self,
        idx: usize,
        priority: LoadPriority,
        bridge: &CoreBridge,
        cache: &mut L1ImageCache,
        upscale: bool,
    ) {
        let Some(&id) = self.spotlight_ids.get(idx) else {
            return;
        };
        if let Some(detail) = self.spotlight_details.get(&id) {
            warm_detail_header_textures(detail, priority, upscale, cache, bridge);
            if detail.banner_url.is_none() && self.spotlight_requested.insert(id) {
                bridge.dispatch(CoreCommand::LoadSpotlight(id));
            }
        } else if let Ok(Some(detail)) = bridge.core().get_cached_detail(id) {
            warm_detail_header_textures(&detail, priority, upscale, cache, bridge);
            let missing_banner = detail.banner_url.is_none();
            self.spotlight_details.insert(id, detail);
            if missing_banner && self.spotlight_requested.insert(id) {
                bridge.dispatch(CoreCommand::LoadSpotlight(id));
            }
        } else if self.spotlight_requested.insert(id) {
            bridge.dispatch(CoreCommand::PrefetchSpotlight(Box::new([id])));
        }
    }

    pub fn apply_collection(&mut self, table: Arc<CollectionTable>) {
        self.collection = Some(table);
        self.rebuild_continue_items();
    }

    fn rebuild_continue_items(&mut self) {
        self.continue_items.clear();
        let Some(ref table) = self.collection else {
            return;
        };
        for i in 0..table.len() {
            let status = table.statuses[i];
            if !matches!(status, WatchStatus::Watching | WatchStatus::Repeating) {
                continue;
            }
            let title = if self.prefer_russian {
                table.russian_titles[i]
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(table.titles[i].as_str())
            } else {
                table.titles[i].as_str()
            };
            self.continue_items.push(ContinueItem {
                media_id: table.media_ids[i],
                title: SmolStr::from(title),
                progress: table.episodes[i]
                    .filter(|&n| n > 0)
                    .map(|total| (f32::from(table.progress[i]) / f32::from(total)).min(1.0)),
                progress_label: progress_label(table.progress[i], table.episodes[i]),
                thumb_url: table.thumb_urls[i].clone(),
            });
        }
    }

    pub fn apply_feed_page(&mut self, page: &HomeFeedPage) {
        self.feed_loading = false;
        self.feed_page = page.page;
        self.feed_has_more = page.has_more;

        if page.page <= 1 {
            self.feed = CardGrid::default();
        }
        self.feed.append(&page.cards, None);
    }

    fn select_spotlight(
        &mut self,
        next_idx: usize,
        bridge: &CoreBridge,
        cache: &mut L1ImageCache,
        upscale: bool,
    ) {
        if self.spotlight_ids.is_empty() {
            return;
        }
        let count = self.spotlight_ids.len();
        self.spotlight_idx = next_idx % count;
        let cur = self.spotlight_idx;
        if let Some(&id) = self.spotlight_ids.get(cur) {
            let has_banner = self
                .spotlight_details
                .get(&id)
                .is_some_and(|d| d.banner_url.is_some());
            if let Some(detail) = self.spotlight_details.get(&id) {
                warm_detail_header_textures(detail, LoadPriority::Visible, upscale, cache, bridge);
            } else if let Ok(Some(detail)) = bridge.core().get_cached_detail(id) {
                warm_detail_header_textures(&detail, LoadPriority::Visible, upscale, cache, bridge);
                self.spotlight_details.insert(id, detail);
            }
            if !has_banner {
                self.spotlight_requested.insert(id);
                bridge.dispatch(CoreCommand::LoadSpotlight(id));
            }
        }
        if count > 1 {
            let next = (cur + 1) % count;
            let prev = (cur + count - 1) % count;
            self.warm_spotlight_index(next, LoadPriority::Preload, bridge, cache, upscale);
            if prev != next {
                self.warm_spotlight_index(prev, LoadPriority::Preload, bridge, cache, upscale);
            }
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        bridge: &CoreBridge,
        cache: &mut L1ImageCache,
        pal: ApplePalette,
        upscale: bool,
    ) -> HomeAction {
        let mut action = HomeAction::None;

        ScrollArea::new()
            .id("home-scroll")
            .insets(SPACE_LG, 88.0)
            .show(ui, |ui| {
                // Spotlight and rails share the same side margins.
                if let Some(hero_act) = self.draw_spotlight_hero(ui, bridge, cache, pal, upscale) {
                    action = hero_act;
                }

                // 2. Continue Watching Rail (stable scope_id so toggling never shifts siblings).
                ui.scope_id(Id::new("home-continue-scope"), |ui| {
                    if !self.continue_items.is_empty() {
                        self.draw_continue_rail(ui, bridge, cache, pal, upscale, &mut action);
                    }
                });

                let layout = compute_grid_layout(ui.available_width() - 2.0 * SPACE_LG);
                for shelf in &self.shelves {
                    let kind = shelf.kind;

                    ui.space(SPACE_SM);
                    ui.padded(vec2(SPACE_LG, 0.0), |ui| {
                        let rail_id: &'static str = match kind {
                            ShelfKind::Trending => "rail-trending",
                            ShelfKind::Airing => "rail-airing",
                            ShelfKind::Top => "rail-top",
                            ShelfKind::Genre => "rail-genre",
                            ShelfKind::Recommended => "rail-recommended",
                        };

                        if rail_header(ui, rail_id, shelf, layout, pal) {
                            action = HomeAction::QuickNav(match kind {
                                ShelfKind::Trending => CatalogSort::Trending,
                                ShelfKind::Top => CatalogSort::Score,
                                _ => CatalogSort::Popularity,
                            });
                        }
                        ScrollArea::horizontal()
                            .id(rail_id)
                            .height(layout.row_height + 2.0)
                            .show(ui, |ui| {
                                let cards = &shelf.cards;
                                let mut renderer = CardRenderer {
                                    cache,
                                    bridge,
                                    pal,
                                    upscale,
                                    prefer_russian: self.prefer_russian,
                                    prefetched: &mut self.prefetched,
                                };
                                let range = rail_range(ui, cards.len(), layout.card_w, layout.gap);
                                for card in &cards[range] {
                                    if renderer.draw(ui, card, layout.card_w, layout.poster_h) {
                                        action = HomeAction::OpenDetail(card.id);
                                    }
                                }
                                reserve_rail(ui, cards.len(), layout.card_w, layout.gap);
                            });
                    });
                }

                if self.feed.is_empty()
                    && self.feed_page == 0
                    && !self.feed_loading
                    && self.shelves.is_empty()
                {
                    return;
                }
                // 4. Discovery Feed Grid ("Откройте для себя").
                ui.space(SPACE_XL);
                ui.padded(vec2(SPACE_LG, 0.0), |ui| {
                    ui.styled_text("Откройте для себя", AppleType::display_md(), pal.ink);
                    ui.space(SPACE_MD);
                    let mut renderer = CardRenderer {
                        cache,
                        bridge,
                        pal,
                        upscale,
                        prefer_russian: self.prefer_russian,
                        prefetched: &mut self.prefetched,
                    };
                    let (clicked, near_bottom) =
                        self.feed.show(ui, HOME_FEED_SURFACE_ID, &mut renderer);
                    if let Some(id) = clicked {
                        action = HomeAction::OpenDetail(id);
                    }

                    if self.feed_has_more {
                        ui.space(SPACE_SM);
                        ui.horizontal_centered(|ui| {
                            if self.feed_loading {
                                ui.spinner();
                            } else if near_bottom || ui.button("Загрузить ещё").clicked()
                            {
                                self.feed_loading = true;
                                let next_page = self.feed_page.saturating_add(1).max(1);
                                bridge.dispatch(CoreCommand::LoadHomeFeedPage { page: next_page });
                            }
                        });
                    }
                    ui.space(SPACE_XL);
                });
            });

        action
    }

    fn draw_spotlight_hero(
        &mut self,
        ui: &mut Ui,
        bridge: &CoreBridge,
        cache: &mut L1ImageCache,
        pal: ApplePalette,
        upscale: bool,
    ) -> Option<HomeAction> {
        let mut action = None;
        let Some(&media_id) = self.spotlight_ids.get(self.spotlight_idx) else {
            if self.shelves.is_empty() && self.feed.is_empty() {
                ui.padded(vec2(SPACE_LG, 0.0), |ui| {
                    ui.horizontal(|ui| {
                        ui.styled_text("Нет данных каталога", AppleType::body_strong(), pal.ink);
                        if ui.button("Обновить").clicked() {
                            bridge.dispatch(CoreCommand::RefreshHome);
                        }
                    });
                });
            }
            return None;
        };
        let width = ui.available_width() - 2.0 * SPACE_LG;
        let hero_h = (ui.clip.height() * 0.44).clamp(300.0, 404.0);
        let hero_rect = ui
            .allocate(vec2(ui.available_width(), hero_h))
            .shrink2(vec2(SPACE_LG, 0.0));
        if !ui.clip.intersects(&hero_rect) {
            return None;
        }
        let count = self.spotlight_ids.len();
        let current = self.spotlight_idx;
        let prev = (current + count - 1) % count;
        let next = (current + 1) % count;
        if count > 1 {
            self.warm_spotlight_index(next, LoadPriority::Preload, bridge, cache, upscale);
            if prev != next {
                self.warm_spotlight_index(prev, LoadPriority::Preload, bridge, cache, upscale);
            }
        }
        let layout = compute_grid_layout(width);
        let card = self.spotlight_card(self.spotlight_idx)?;
        let current_cover_tex = ensure_poster_loaded(
            card,
            layout.card_w,
            layout.poster_h,
            upscale,
            LoadPriority::Visible,
            cache,
            bridge,
        );
        let card_mal_id = card.mal_id;
        let card_title = card.title.clone();
        let card_cover = card.cover_url.clone();
        let detail = self.spotlight_details.get(&media_id);
        let banner = detail.and_then(|d| d.banner_url.as_ref());
        let banner_tex = banner.and_then(|url| {
            let img_media_id = synthetic_image_media_id(url.as_str());
            let variant = ImageVariant::Banner;
            let key = DecodedImageKey {
                key: ImageKey {
                    id: aniwatch_types::ImageId::new(img_media_id.as_nonzero()),
                    variant,
                },
                target_width: 2560,
                target_height: 1440,
                upscaled: upscale,
            };
            if let Some(hit) = cache.get(&key) {
                Some(hit)
            } else {
                bridge.request_image(ImageDecodeRequest {
                    media_id: img_media_id,
                    variant,
                    url: url.clone(),
                    priority: LoadPriority::Visible,
                    target_width: 2560,
                    target_height: 1440,
                    upscale,
                    cancel: CancellationToken::new(),
                });
                None
            }
        });
        let title = detail
            .and_then(|d| d.russian_title.as_deref())
            .filter(|s| self.prefer_russian && !s.trim().is_empty())
            .unwrap_or_else(|| card.display_title(self.prefer_russian));
        let style = if width < 1100.0 {
            AppleType::display_lg()
        } else {
            AppleType::hero_display()
        };
        let title_layout = title_layout(ui, title, style, width * 0.445, 2);
        let meta_layout = ui.layout_text(&card.meta_line, &AppleType::caption_strong());
        let score_layout = card
            .score_text
            .as_ref()
            .map(|score| ui.layout_text(score, &AppleType::caption_strong()));
        let kicker = ui.layout_text(
            "В ФОКУСЕ",
            &AppleType::fine_print().weight(Weight::Semibold),
        );
        let left = hero_rect.min.x + (width * 0.036).clamp(28.0, 58.0);
        let col = compute_spotlight_column_layout(
            hero_rect,
            title_layout.size.y,
            title_layout.caret(0).2,
        );
        {
            let mut p = ui.painter();
            p.fill(hero_rect, RADIUS_LG, pal.tile_2);
            if let Some((img, iw, ih)) = banner_tex {
                p.image(
                    hero_rect,
                    RADIUS_LG,
                    img,
                    cover_uv(iw, ih, hero_rect),
                    Color::WHITE,
                );
            } else if let Some((img, iw, ih)) = current_cover_tex {
                p.image(
                    hero_rect,
                    RADIUS_LG,
                    img,
                    cover_uv(iw, ih, hero_rect),
                    Color::WHITE.alpha(0.36),
                );
            }
            // Keep the text column opaque even on bright, high-contrast banners.
            p.gradient(
                hero_rect,
                RADIUS_LG,
                pal.tile_1,
                pal.tile_1.alpha(0.28),
                vec2(1.0, 0.0),
            );
            p.gradient(
                hero_rect,
                RADIUS_LG,
                pal.tile_1,
                pal.accent.alpha(0.16),
                vec2(1.0, 0.0),
            );
            p.stroke(hero_rect, RADIUS_LG, 1.0, pal.hairline);
            p.fill(
                rect(left, col.kicker_y + 6.0, 24.0, 3.0),
                Corner::Capsule,
                pal.link,
            );
            p.text(vec2(left + 34.0, col.kicker_y), &kicker, pal.link);
            p.text(vec2(left, col.title_y), &title_layout, pal.ink);
            let mut meta_x = left;
            if let Some(score) = score_layout {
                p.icon(
                    vec2(meta_x + 8.0, col.meta_y + 9.0),
                    16.0,
                    Icon::Star,
                    pal.gold,
                );
                p.text(vec2(meta_x + 21.0, col.meta_y), &score, pal.ink);
                meta_x += 38.0 + score.size.x;
            }
            p.text(vec2(meta_x, col.meta_y), &meta_layout, pal.ink_secondary);
        }

        let cta = rect(left, col.cta_y, 432.0, 48.0);
        let mut selected = None;
        let mut hover_cta = false;
        let mut hover_prev = false;
        let mut hover_next = false;
        ui.row_in_rect("hero-ctas", cta, |ui| {
            let info_resp = ui.add(
                Button::new("Подробнее")
                    .icon(Icon::Info)
                    .prominent()
                    .large(),
            );
            if info_resp.hovered() {
                hover_cta = true;
            }
            if info_resp.clicked() {
                action = Some(HomeAction::OpenDetail(media_id));
            }
            if count > 1 {
                ui.space(SPACE_MD);
                let prev_resp = ui
                    .add(Button::icon_only(Icon::ChevronLeft).clear())
                    .on_hover_text(ui, "Предыдущий тайтл");
                if prev_resp.hovered() {
                    hover_prev = true;
                }
                if prev_resp.clicked() {
                    selected = Some(prev);
                }
                let dots = ui.allocate(vec2(12.0 * count as f32 + 8.0, 24.0));
                let mut x = dots.min.x;
                for i in 0..count {
                    let active = i == current;
                    let w = if active { 20.0 } else { 6.0 };
                    let color = if active {
                        pal.link
                    } else {
                        pal.ink_muted.alpha(0.5)
                    };
                    ui.painter().fill(
                        rect(x, dots.center().y - 3.0, w, 6.0),
                        Corner::Capsule,
                        color,
                    );
                    x += w + 6.0;
                }
                let next_resp = ui
                    .add(Button::icon_only(Icon::ChevronRight).clear())
                    .on_hover_text(ui, "Следующий тайтл");
                if next_resp.hovered() {
                    hover_next = true;
                }
                if next_resp.clicked() {
                    selected = Some(next);
                }
            }
        });

        if hover_cta {
            if self.prefetched.insert(media_id) {
                bridge.dispatch(CoreCommand::PrefetchMedia(Box::new(PrefetchTarget {
                    media_id,
                    mal_id: card_mal_id,
                    title: card_title.clone(),
                    cover_url: card_cover.clone(),
                })));
            }
            if let Some(d) = self.spotlight_details.get(&media_id) {
                warm_detail_header_textures(d, LoadPriority::Visible, upscale, cache, bridge);
            }
        }
        if hover_prev {
            self.warm_spotlight_index(prev, LoadPriority::Visible, bridge, cache, upscale);
            let prev2 = (prev + count - 1) % count;
            if prev2 != prev {
                self.warm_spotlight_index(prev2, LoadPriority::Preload, bridge, cache, upscale);
            }
        }
        if hover_next {
            self.warm_spotlight_index(next, LoadPriority::Visible, bridge, cache, upscale);
            let next2 = (next + 1) % count;
            if next2 != next {
                self.warm_spotlight_index(next2, LoadPriority::Preload, bridge, cache, upscale);
            }
        }

        // The three posters reuse the rail textures, including during a banner cache miss.
        let center = vec2(hero_rect.min.x + width * 0.765, hero_rect.center().y);
        let h = (hero_h - 48.0).min(width * 0.255);
        let step = (h * 0.54).min(width * 0.126);
        let mut hovered_poster_idx = None;
        for (index, side) in [(prev, -1.0), (next, 1.0), (current, 0.0)] {
            if (side < 0.0 && count < 3) || (side > 0.0 && count == 1) {
                continue;
            }
            let Some(item) = self.spotlight_card(index) else {
                continue;
            };
            let height = if side == 0.0 { h } else { h * 0.80 };
            let poster = Rect::from_center_size(
                center + vec2(step * side, 0.0),
                vec2(height * 0.69, height),
            );
            let tex = if index == current {
                current_cover_tex
            } else {
                ensure_poster_loaded(
                    item,
                    layout.card_w,
                    layout.poster_h,
                    upscale,
                    LoadPriority::Visible,
                    cache,
                    bridge,
                )
            };
            let (clicked, hovered) = spotlight_poster(ui, item, poster, tex, side == 0.0, pal);
            if hovered {
                hovered_poster_idx = Some(index);
            }
            if clicked {
                if index == current {
                    action = Some(HomeAction::OpenDetail(media_id));
                } else {
                    selected = Some(index);
                }
            }
        }
        if let Some(index) = hovered_poster_idx {
            if index == current {
                if self.prefetched.insert(media_id) {
                    bridge.dispatch(CoreCommand::PrefetchMedia(Box::new(PrefetchTarget {
                        media_id,
                        mal_id: card_mal_id,
                        title: card_title,
                        cover_url: card_cover,
                    })));
                }
                if let Some(d) = self.spotlight_details.get(&media_id) {
                    warm_detail_header_textures(d, LoadPriority::Visible, upscale, cache, bridge);
                }
            } else {
                self.warm_spotlight_index(index, LoadPriority::Visible, bridge, cache, upscale);
            }
        }
        if let Some(index) = selected {
            self.select_spotlight(index, bridge, cache, upscale);
        }
        action
    }

    fn spotlight_card(&self, index: usize) -> Option<&MediaCardData> {
        let id = *self.spotlight_ids.get(index)?;
        self.shelves
            .iter()
            .flat_map(|s| &s.cards)
            .find(|card| card.id == id)
    }

    fn draw_continue_rail(
        &mut self,
        ui: &mut Ui,
        bridge: &CoreBridge,
        cache: &mut L1ImageCache,
        pal: ApplePalette,
        upscale: bool,
        action: &mut HomeAction,
    ) {
        ui.space(SPACE_LG);
        ui.padded(vec2(SPACE_LG, 0.0), |ui| {
            ui.styled_text("Продолжить просмотр", AppleType::display_md(), pal.ink);
            ui.space(SPACE_SM);

            ScrollArea::horizontal()
                .id("rail-continue")
                .height(112.0)
                .fade_sides(20.0, 20.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let range = rail_range(ui, self.continue_items.len(), 268.0, 12.0);
                        let mut hovered_continue = None;
                        for item in &self.continue_items[range] {
                            let card_rect = ui.allocate(vec2(268.0, 92.0));
                            let resp = ui.interact(
                                ui.make_id(("continue", item.media_id.get())),
                                card_rect,
                                Sense::Click,
                            );
                            if resp.hovered() {
                                hovered_continue = Some((
                                    item.media_id,
                                    item.title.clone(),
                                    item.thumb_url.clone(),
                                ));
                            }
                            if resp.clicked() {
                                *action = HomeAction::OpenDetail(item.media_id);
                            }

                            let key = DecodedImageKey {
                                key: ImageKey {
                                    id: aniwatch_types::ImageId::new(item.media_id.as_nonzero()),
                                    variant: ImageVariant::Thumb,
                                },
                                target_width: 112,
                                target_height: 156,
                                upscaled: upscale,
                            };
                            let tex = if let Some(hit) = cache.get(&key) {
                                Some(hit)
                            } else {
                                if let Some(ref url) = item.thumb_url {
                                    bridge.request_image(ImageDecodeRequest {
                                        media_id: item.media_id,
                                        variant: ImageVariant::Thumb,
                                        url: url.clone(),
                                        priority: LoadPriority::Visible,
                                        target_width: 112,
                                        target_height: 156,
                                        upscale,
                                        cancel: CancellationToken::new(),
                                    });
                                }
                                None
                            };

                            let t_layout = title_layout(
                                ui,
                                &item.title,
                                AppleType::caption_strong(),
                                182.0,
                                2,
                            );
                            let ep_layout =
                                ui.layout_text(&item.progress_label, &AppleType::fine_print());

                            let mut p = ui.painter();
                            draw_utility_card_bg(&mut p, card_rect, pal);
                            if resp.hovered() {
                                p.stroke(card_rect, RADIUS_LG, 1.5, pal.accent);
                            }

                            let thumb_rect = Rect::from_min_size(
                                card_rect.min + vec2(10.0, 10.0),
                                vec2(52.0, 72.0),
                            );
                            draw_product_shadow(&mut p, thumb_rect, RADIUS_SM, pal);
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

                            let tx = thumb_rect.max.x + 12.0;
                            p.text(vec2(tx, card_rect.min.y + 10.0), &t_layout, pal.ink);
                            p.text(vec2(tx, card_rect.min.y + 50.0), &ep_layout, pal.ink_muted);

                            let Some(pct) = item.progress else {
                                continue;
                            };
                            let bar_w = card_rect.max.x - tx - 14.0;
                            let track = Rect::from_min_size(
                                vec2(tx, card_rect.max.y - 18.0),
                                vec2(bar_w.max(20.0), 4.0),
                            );
                            p.fill(track, Corner::Capsule, pal.divider_soft);
                            let fill_r =
                                Rect::from_min_size(track.min, vec2(track.width() * pct, 4.0));
                            if pct > 0.0 {
                                p.fill(fill_r, Corner::Capsule, pal.accent);
                            }
                        }
                        reserve_rail(ui, self.continue_items.len(), 268.0, 12.0);
                        if let Some((media_id, title, thumb_url)) = hovered_continue {
                            if self.prefetched.insert(media_id) {
                                if let Ok(Some(detail)) = bridge.core().get_cached_detail(media_id) {
                                    warm_detail_header_textures(
                                        &detail,
                                        LoadPriority::Preload,
                                        upscale,
                                        cache,
                                        bridge,
                                    );
                                }
                                let target = PrefetchTarget {
                                    media_id,
                                    mal_id: bridge.core().lookup_mal_id(media_id),
                                    title,
                                    cover_url: thumb_url,
                                };
                                bridge.dispatch(CoreCommand::PrefetchMedia(Box::new(target)));
                            }
                        }
                    });
                });
        });
    }
}

fn fresh_spotlight_nonce() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| u64::try_from(d.as_nanos()).unwrap_or(1));
    let pid = u64::from(std::process::id());
    aniwatch_types::splitmix64(nanos ^ pid.wrapping_mul(0x9E37_79B9_7F4A_7C15)) | 1
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct SpotlightColumnLayout {
    kicker_y: f32,
    title_y: f32,
    meta_y: f32,
    cta_y: f32,
}

/// Anchors spotlight metadata and CTA controls to a fixed 2-line title slot so switching between
/// 1-line and 2-line titles never shifts the action buttons.
fn compute_spotlight_column_layout(
    hero_rect: Rect,
    title_h: f32,
    line_h: f32,
) -> SpotlightColumnLayout {
    let title_slot_h = line_h * 2.0;
    let block_top = hero_rect.center().y - (title_slot_h + 148.0) * 0.5;
    let meta_y = block_top + 44.0 + title_slot_h;
    let title_y = meta_y - 14.0 - title_h.min(title_slot_h);
    let kicker_y = title_y - 30.0;
    SpotlightColumnLayout {
        kicker_y,
        title_y,
        meta_y,
        cta_y: meta_y + 46.0,
    }
}

fn spotlight_poster(
    ui: &mut Ui,
    item: &MediaCardData,
    poster: Rect,
    tex: Option<(ImageId, u32, u32)>,
    current: bool,
    pal: ApplePalette,
) -> (bool, bool) {
    let id = ui.make_id(("spotlight", item.id.get()));
    let response = ui.interact(id, poster, Sense::Click);
    if response.hovered() {
        ui.ctx.cursor = rust_glass::context::Cursor::Pointer;
    }
    ui.ctx.focusable(id);
    if let Some(node) = ui.access(id, rust_glass::accessibility::Role::Button, poster) {
        node.label(item.title.as_str()).selected(current);
    }
    let mut p = ui.painter();
    draw_product_shadow(&mut p, poster, RADIUS_LG, pal);
    if let Some((img, iw, ih)) = tex {
        p.image(
            poster,
            RADIUS_LG,
            img,
            cover_uv(iw, ih, poster),
            Color::WHITE,
        );
    } else {
        p.fill(poster, RADIUS_LG, pal.tile_2);
    }
    if !current && !response.hovered() {
        p.fill(poster, RADIUS_LG, Color::black(0.35));
    }
    let border = if response.hovered() {
        pal.link
    } else {
        Color::white(0.24)
    };
    p.stroke(poster, RADIUS_LG, 1.5, border);
    ui.focus_ring(id, poster, RADIUS_LG);
    (response.clicked(), response.hovered())
}

fn rail_header(
    ui: &mut Ui,
    id: &'static str,
    shelf: &ShelfSection,
    layout: GridLayout,
    pal: ApplePalette,
) -> bool {
    let header = ui.allocate(vec2(ui.available_width(), 36.0));
    let stride = layout.card_w + layout.gap;
    let end = (stride * shelf.cards.len() as f32 - layout.gap - header.width()).max(0.0);
    let offset = scroll_offset(ui, id).x.clamp(0.0, end);
    let mut target = offset;
    let mut show_all = false;
    ui.row_in_rect("title", header, |ui| {
        ui.styled_text(shelf.title, AppleType::display_md(), pal.ink);
    });
    let tools = rect(header.max.x - 236.0, header.min.y, 236.0, header.height());
    let accent = ui.ctx.theme.accent;
    ui.ctx.theme.accent = pal.link;
    ui.in_rect("actions", tools, |ui| {
        ui.horizontal_right(|ui| {
            ui.spacing = 8.0;
            show_all = ui.add(Button::new("Смотреть все").plain()).clicked();
            if end > 0.5 {
                let page = layout.cols as f32 * stride;
                if ui
                    .add_enabled(offset > 0.0, |ui| {
                        ui.add(Button::icon_only(Icon::ChevronLeft))
                    })
                    .clicked()
                {
                    target = (offset - page).max(0.0);
                }
                if ui
                    .add_enabled(offset < end, |ui| {
                        ui.add(Button::icon_only(Icon::ChevronRight))
                    })
                    .clicked()
                {
                    target = (offset + page).min(end);
                }
            }
        });
    });
    ui.ctx.theme.accent = accent;
    if target != offset {
        set_scroll_offset(ui, id, vec2(target, 0.0));
    }
    show_all
}

fn progress_label(progress: u16, episodes: Option<u16>) -> SmolStr {
    match episodes.filter(|&n| n > 0) {
        Some(total) => smol_str::format_smolstr!("Просмотрено {progress} из {total}"),
        None => smol_str::format_smolstr!("Просмотрено серий — {progress}"),
    }
}

fn rail_range(ui: &mut Ui, count: usize, width: f32, gap: f32) -> std::ops::Range<usize> {
    if !ui.clip.is_positive() {
        return 0..0;
    }
    ui.spacing = gap;
    let range = visible_items(
        ui.cursor.x,
        width + gap,
        count,
        ui.clip.min.x,
        ui.clip.max.x,
    );
    ui.space(range.start as f32 * (width + gap));
    range
}

fn reserve_rail(ui: &mut Ui, count: usize, width: f32, gap: f32) {
    ui.reserve(vec2((count as f32 * (width + gap) - gap).max(0.0), 0.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_labels_do_not_invent_episode_totals() {
        assert_eq!(progress_label(0, Some(12)), "Просмотрено 0 из 12");
        assert_eq!(progress_label(3, None), "Просмотрено серий — 3");
        assert_eq!(progress_label(3, Some(0)), "Просмотрено серий — 3");
    }

    #[test]
    fn spotlight_buttons_stay_fixed_regardless_of_title_line_count() {
        let hero_rect = rect(24.0, 68.0, 1280.0, 380.0);
        for line_h in [44.0_f32, 54.0_f32] {
            let one_line = compute_spotlight_column_layout(hero_rect, line_h, line_h);
            let two_lines = compute_spotlight_column_layout(hero_rect, line_h * 2.0, line_h);
            let over_two = compute_spotlight_column_layout(hero_rect, line_h * 3.0, line_h);

            assert_eq!(one_line.cta_y, two_lines.cta_y);
            assert_eq!(one_line.meta_y, two_lines.meta_y);
            assert_eq!(over_two.cta_y, two_lines.cta_y);
            assert_eq!(over_two.meta_y, two_lines.meta_y);

            assert_eq!(one_line.title_y - one_line.kicker_y, 30.0);
            assert_eq!(two_lines.title_y - two_lines.kicker_y, 30.0);
            assert_eq!(one_line.meta_y - (one_line.title_y + line_h), 14.0);
            assert_eq!(two_lines.meta_y - (two_lines.title_y + line_h * 2.0), 14.0);
        }
    }

    #[test]
    fn spotlight_hero_buttons_stay_stationary_when_clicking_between_one_and_two_line_titles() {
        use aniwatch_types::soa::MediaCardTable;
        use aniwatch_types::{MediaCard, MediaFormat, MediaId, ShelfSnapshot, ThemeSkin};
        use rust_glass::input::Event;

        let tmp_dir =
            std::env::temp_dir().join(format!("aniwatch_home_hero_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).expect("create temp dir");
        let bridge = CoreBridge::start_for_test(&tmp_dir).expect("start test bridge");

        let mut view = HomeView::new(true);
        let cards = MediaCardTable::from_cards([
            MediaCard {
                id: MediaId::try_from(101u32).unwrap(),
                mal_id: None,
                title: "Дандадан".into(),
                thumb_url: None,
                cover_url: None,
                genres: Default::default(),
                episodes: Some(12),
                year: Some(2024),
                score: None,
                format: MediaFormat::Tv,
                watch_status: None,
            },
            MediaCard {
                id: MediaId::try_from(102u32).unwrap(),
                mal_id: None,
                title: "Провожающая в последний путь Фрирен: Длинное название в две строки"
                    .into(),
                thumb_url: None,
                cover_url: None,
                genres: Default::default(),
                episodes: Some(28),
                year: Some(2023),
                score: None,
                format: MediaFormat::Tv,
                watch_status: None,
            },
        ]);
        let snap = HomeSnapshot {
            shelves: Box::new([ShelfSnapshot {
                kind: ShelfKind::Trending,
                title: "В тренде".into(),
                cards,
                has_more: false,
            }]),
            airing: Default::default(),
            net_health: Default::default(),
            from_cache: true,
            generated_at_ms: 0,
        };
        view.apply_home_snapshot(&snap, &bridge);

        let mut cache = L1ImageCache::with_defaults();
        let pal = ApplePalette::for_skin(ThemeSkin::Dark);
        let mut ctx = Context::new();
        ctx.set_accessibility(true);
        crate::theme::apply_skin(ThemeSkin::Dark, 0.5, false, &mut ctx);

        let render_buttons = |view: &mut HomeView,
                              ctx: &mut Context,
                              cache: &mut L1ImageCache,
                              events: &[Event],
                              time: f64| {
            ctx.begin_frame(vec2(1328.0, 860.0), 1.0, time, events);
            let screen = ctx.screen;
            region(ctx, "home-hero-test", screen, |ui| {
                ui.clip = screen;
                view.draw_spotlight_hero(ui, &bridge, cache, pal, false);
            });
            ctx.end_frame();
            let find_rect = |label: &str| {
                ctx.access_nodes()
                    .iter()
                    .find(|n| n.label == label)
                    .map(|n| n.rect)
                    .expect(label)
            };
            (
                find_rect("Подробнее"),
                find_rect(Icon::ChevronLeft.name()),
                find_rect(Icon::ChevronRight.name()),
            )
        };

        let short_h = ctx
            .text
            .layout("Дандадан", &AppleType::hero_display().wrap(1280.0 * 0.445))
            .size
            .y;
        let long_h = ctx
            .text
            .layout(
                "Провожающая в последний путь Фрирен: Длинное название в две строки",
                &AppleType::hero_display().wrap(1280.0 * 0.445),
            )
            .size
            .y;
        assert!(long_h > short_h);

        let first = render_buttons(&mut view, &mut ctx, &mut cache, &[], 0.0);
        assert_eq!(view.spotlight_idx, 0);

        // Click "next" at the center of ChevronRight; index switches 0 -> 1 (1-line -> 2-line).
        let next_pos = first.2.center();
        render_buttons(
            &mut view,
            &mut ctx,
            &mut cache,
            &[Event::PointerMoved(next_pos), Event::PointerDown],
            0.05,
        );
        let second = render_buttons(&mut view, &mut ctx, &mut cache, &[Event::PointerUp], 0.10);
        assert_eq!(view.spotlight_idx, 1);
        assert_eq!(first, second);

        // Clicking at the exact same cursor position switches 1 -> 0 without moving any button.
        render_buttons(&mut view, &mut ctx, &mut cache, &[Event::PointerDown], 0.15);
        let third = render_buttons(&mut view, &mut ctx, &mut cache, &[Event::PointerUp], 0.20);
        assert_eq!(view.spotlight_idx, 0);
        assert_eq!(first, third);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn home_view_caches_all_spotlight_details_and_retains_on_switch() {
        use aniwatch_types::soa::MediaCardTable;
        use aniwatch_types::{
            MediaCard, MediaDetail, MediaFormat, MediaId, SafeImageUrl, ShelfSnapshot,
        };

        let tmp_dir = std::env::temp_dir().join(format!(
            "aniwatch_home_spotlight_cache_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).expect("create temp dir");
        let bridge = CoreBridge::start_for_test(&tmp_dir).expect("start test bridge");

        let mut view = HomeView::new(true);
        let id1 = MediaId::try_from(201u32).unwrap();
        let id2 = MediaId::try_from(202u32).unwrap();
        let card = |id: MediaId, title: &str| MediaCard {
            id,
            mal_id: None,
            title: title.into(),
            thumb_url: None,
            cover_url: None,
            genres: Default::default(),
            episodes: Some(12),
            year: Some(2024),
            score: None,
            format: MediaFormat::Tv,
            watch_status: None,
        };
        let cards = MediaCardTable::from_cards([card(id1, "First"), card(id2, "Second")]);
        let snap = HomeSnapshot {
            shelves: Box::new([ShelfSnapshot {
                kind: ShelfKind::Trending,
                title: "В тренде".into(),
                cards,
                has_more: false,
            }]),
            airing: Default::default(),
            net_health: Default::default(),
            from_cache: true,
            generated_at_ms: 0,
        };
        view.apply_home_snapshot(&snap, &bridge);
        assert_eq!(view.spotlight_ids, vec![id1, id2]);

        let mut cache = L1ImageCache::with_defaults();
        // Receive slide 2 while slide 1 is active: must be stored, not dropped.
        let detail2 = MediaDetail {
            card: card(id2, "Second"),
            native_title: None,
            russian_title: Some("Второй тайтл".into()),
            banner_url: Some(SafeImageUrl::try_from("https://s4.anilist.co/b202.jpg").unwrap()),
            description: "Desc 2".into(),
            studios: Default::default(),
            tags: Default::default(),
            duration_mins: Some(24),
            season: None,
            is_adult: false,
            shiki_score: None,
            related: Default::default(),
            characters: Default::default(),
        };
        view.apply_spotlight(detail2, &bridge, &mut cache, false);
        assert!(view.spotlight_details.contains_key(&id2));

        // Switching to slide 2 must immediately have its cached MediaDetail ready.
        view.select_spotlight(1, &bridge, &mut cache, false);
        assert_eq!(view.spotlight_idx, 1);
        assert_eq!(
            view.spotlight_details
                .get(&id2)
                .and_then(|d| d.russian_title.as_deref()),
            Some("Второй тайтл")
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn home_view_spotlight_prefers_new_airing_above_six_and_rotates_on_refresh() {
        use aniwatch_types::soa::MediaCardTable;
        use aniwatch_types::{MediaCard, MediaFormat, MediaId, Score100, ShelfSnapshot};

        let tmp_dir = std::env::temp_dir().join(format!(
            "aniwatch_home_spotlight_rotate_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).expect("create temp dir");
        let bridge = CoreBridge::start_for_test(&tmp_dir).expect("start test bridge");

        let mk = |id: u32, year: u16, score: u8| MediaCard {
            id: MediaId::try_from(id).unwrap(),
            mal_id: None,
            title: format!("Show {id}").into(),
            thumb_url: None,
            cover_url: None,
            genres: Default::default(),
            episodes: Some(12),
            year: Some(year),
            score: Some(Score100::try_from(score).unwrap()),
            format: MediaFormat::Tv,
            watch_status: None,
        };

        let trending_cards =
            MediaCardTable::from_cards([mk(1, 2012, 92), mk(2, 2016, 90), mk(3, 2019, 88)]);
        let mut airing_vec: Vec<MediaCard> =
            (100..116).map(|i| mk(i, 2026, 75)).collect();
        airing_vec.push(mk(99, 2026, 55)); // below 6.0, must be excluded
        airing_vec.push(mk(98, 1999, 88)); // old ongoing, must be excluded when tier 0 fills 8

        let snap = |generated_at_ms: u64, from_cache: bool| HomeSnapshot {
            shelves: Box::new([
                ShelfSnapshot {
                    kind: ShelfKind::Trending,
                    title: "В тренде".into(),
                    cards: trending_cards.clone(),
                    has_more: false,
                },
                ShelfSnapshot {
                    kind: ShelfKind::Airing,
                    title: "Онгоинги".into(),
                    cards: MediaCardTable::from_cards(airing_vec.clone()),
                    has_more: false,
                },
            ]),
            airing: Default::default(),
            net_health: Default::default(),
            from_cache,
            generated_at_ms,
        };

        let mut view = HomeView::new(true);
        view.apply_home_snapshot(&snap(1_797_379_200_000, true), &bridge);
        assert_eq!(view.spotlight_ids.len(), aniwatch_types::SPOTLIGHT_LIMIT);
        assert!(view
            .spotlight_ids
            .iter()
            .all(|id| (100..116).contains(&id.get())));

        let first_batch = view.spotlight_ids.clone();
        // Refresh > 5s later rotates to the remaining unseen 8 titles in the 16-title pool.
        view.apply_home_snapshot(&snap(1_797_379_210_000, false), &bridge);
        assert_eq!(view.spotlight_ids.len(), aniwatch_types::SPOTLIGHT_LIMIT);
        assert!(view
            .spotlight_ids
            .iter()
            .all(|id| (100..116).contains(&id.get()) && !first_batch.contains(id)));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
