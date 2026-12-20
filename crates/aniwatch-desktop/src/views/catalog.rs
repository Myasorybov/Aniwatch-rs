use std::collections::HashSet;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aniwatch_core::CoreCommand;
use aniwatch_types::{CatalogSort, MediaFormat, MediaId, MediaSeason, SearchFilter, SearchResults};
use rust_glass::input::Key;
use rust_glass::prelude::*;
use smallvec::SmallVec;
use smol_str::SmolStr;

use crate::image_cache::L1ImageCache;
use crate::runtime::CoreBridge;
use crate::theme::{ApplePalette, AppleType, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::views::card::{CardGrid, CardRenderer};
use crate::views::genres::CATALOG_GENRES;

const CATALOG_SURFACE_ID: u16 = 100;

const SORT_LABELS: [&str; 4] = ["Популярные", "В тренде", "Рейтинг", "Новинки"];

const FORMAT_OPTIONS: [(MediaFormat, &str); 5] = [
    (MediaFormat::Tv, "ТВ-сериал"),
    (MediaFormat::Movie, "Фильм"),
    (MediaFormat::Ova, "OVA"),
    (MediaFormat::Ona, "ONA"),
    (MediaFormat::Special, "Спецвыпуск"),
];

const SEASON_OPTIONS: [(MediaSeason, &str); 4] = [
    (MediaSeason::Winter, "Зима"),
    (MediaSeason::Spring, "Весна"),
    (MediaSeason::Summer, "Лето"),
    (MediaSeason::Fall, "Осень"),
];

pub struct CatalogView {
    prefer_russian: bool,
    censorship_enabled: bool,
    query: String,
    last_query: String,
    search_history: Vec<SmolStr>,
    pending_debounce: Option<Instant>,
    focus_requested: bool,

    sort_idx: usize,
    selected_format: Option<MediaFormat>,
    selected_season: Option<MediaSeason>,
    selected_year: Option<u16>,
    selected_genres: SmallVec<[SmolStr; 4]>,
    selected_studio: Option<SmolStr>,
    hide_completed: bool,
    filters_open: bool,
    completed_ids: HashSet<MediaId>,

    grid: CardGrid,
    year_text: String,
    page: u16,
    has_more: bool,
    loading: bool,
    error: Option<SmolStr>,
    prefetched: HashSet<MediaId>,
}

impl CatalogView {
    #[must_use]
    pub fn new(
        bridge: &CoreBridge,
        completed_ids: HashSet<MediaId>,
        prefer_russian: bool,
        censorship_enabled: bool,
    ) -> Self {
        let view = Self {
            prefer_russian,
            censorship_enabled,
            query: String::new(),
            last_query: String::new(),
            search_history: Vec::new(),
            pending_debounce: None,
            focus_requested: false,
            sort_idx: 0,
            selected_format: None,
            selected_season: None,
            selected_year: None,
            selected_genres: SmallVec::new(),
            selected_studio: None,
            hide_completed: false,
            filters_open: false,
            completed_ids,
            grid: CardGrid::default(),
            year_text: String::new(),
            page: 1,
            has_more: false,
            loading: false,
            error: None,
            prefetched: HashSet::new(),
        };
        let _ = bridge;
        view
    }

    pub fn ensure_loaded(&mut self, bridge: &CoreBridge) {
        if self.grid.is_empty() && !self.loading && self.error.is_none() {
            self.dispatch_search(1, bridge);
        }
    }

    pub fn focus_search(&mut self) {
        self.focus_requested = true;
    }

    pub fn set_prefer_russian(&mut self, prefer: bool) {
        self.prefer_russian = prefer;
    }

    pub fn set_censorship_enabled(&mut self, enabled: bool, bridge: &CoreBridge) {
        if self.censorship_enabled != enabled {
            self.censorship_enabled = enabled;
            if enabled {
                self.selected_genres
                    .retain(|g| g.as_str() != "Hentai" && g.as_str() != "Хентай");
            }
            self.dispatch_search(1, bridge);
        }
    }

    pub fn set_completed_ids(&mut self, ids: HashSet<MediaId>) {
        self.completed_ids = ids;
        if self.hide_completed {
            self.rebuild_cards();
        }
    }

    pub fn apply_sort(&mut self, sort: CatalogSort, bridge: &CoreBridge) {
        let idx = match sort {
            CatalogSort::Popularity => 0,
            CatalogSort::Trending => 1,
            CatalogSort::Score => 2,
            CatalogSort::Newest => 3,
        };
        self.sort_idx = idx;
        self.apply_query("", bridge);
    }

    pub fn apply_genre(&mut self, genre: SmolStr, bridge: &CoreBridge) {
        self.query.clear();
        self.last_query.clear();
        self.pending_debounce = None;
        self.selected_format = None;
        self.selected_season = None;
        self.selected_year = None;
        self.year_text.clear();
        self.selected_genres.clear();
        self.selected_genres.push(genre);
        self.selected_studio = None;
        self.filters_open = true;
        self.dispatch_search(1, bridge);
    }

    pub fn apply_studio(&mut self, studio: &str, bridge: &CoreBridge) {
        let trimmed = studio.trim();
        if trimmed.is_empty() {
            return;
        }
        self.query.clear();
        self.last_query.clear();
        self.pending_debounce = None;
        self.selected_format = None;
        self.selected_season = None;
        self.selected_year = None;
        self.year_text.clear();
        self.selected_genres.clear();
        self.selected_studio = Some(SmolStr::from(trimmed));
        self.filters_open = true;
        self.dispatch_search(1, bridge);
    }

    fn record_search_history(&mut self, raw: &str) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        self.search_history.retain(|item| !item.eq_ignore_ascii_case(trimmed));
        self.search_history.insert(0, SmolStr::from(trimmed));
        self.search_history.truncate(6);
    }

    pub fn apply_query(&mut self, query: &str, bridge: &CoreBridge) {
        self.query = query.to_owned();
        self.last_query = self.query.clone();
        self.record_search_history(query);
        self.pending_debounce = None;
        self.selected_format = None;
        self.selected_season = None;
        self.selected_year = None;
        self.year_text.clear();
        self.selected_genres.clear();
        self.selected_studio = None;
        self.dispatch_search(1, bridge);
    }

    fn selected_sort(&self) -> CatalogSort {
        match self.sort_idx {
            1 => CatalogSort::Trending,
            2 => CatalogSort::Score,
            3 => CatalogSort::Newest,
            _ => CatalogSort::Popularity,
        }
    }

    fn build_filter(&self, page: u16) -> SearchFilter {
        SearchFilter {
            query: SmolStr::from(self.query.trim()),
            genres: self.selected_genres.clone(),
            studio: self.selected_studio.clone(),
            year: self.selected_year,
            season: self.selected_season,
            format: self.selected_format,
            sort: self.selected_sort(),
            page,
        }
    }

    fn dispatch_search(&mut self, page: u16, bridge: &CoreBridge) {
        self.loading = true;
        self.error = None;
        if page == 1 {
            self.pending_debounce = None;
        }
        bridge.dispatch(CoreCommand::Search(Box::new(self.build_filter(page))));
    }

    pub fn apply_results(&mut self, res: &SearchResults) {
        self.loading = false;
        self.error = None;
        self.page = res.page;
        self.has_more = res.has_more;

        if res.page <= 1 {
            self.grid = CardGrid::default();
            self.prefetched.clear();
        }
        self.grid.append(
            &res.cards,
            self.hide_completed.then_some(&self.completed_ids),
        );
    }

    pub fn apply_error(&mut self, message: SmolStr) {
        self.loading = false;
        if self.grid.is_empty() {
            self.error = Some(message);
        }
    }

    #[must_use]
    pub fn needs_recovery(&self) -> bool {
        self.error.is_some()
            || (self.grid.is_empty()
                && !self.loading
                && self.query.is_empty()
                && self.selected_studio.is_none())
    }

    pub fn prepare_recovery(&mut self, cmds: &mut Vec<CoreCommand>) {
        if self.needs_recovery() {
            self.loading = true;
            self.error = None;
            self.pending_debounce = None;
            cmds.push(CoreCommand::Search(Box::new(self.build_filter(1))));
        }
    }

    fn rebuild_cards(&mut self) {
        self.grid
            .refilter(self.hide_completed.then_some(&self.completed_ids));
    }

    fn active_filter_count(&self) -> usize {
        usize::from(self.selected_format.is_some())
            + usize::from(self.selected_season.is_some())
            + usize::from(self.selected_year.is_some())
            + self.selected_genres.len()
            + usize::from(self.selected_studio.is_some())
            + usize::from(self.hide_completed)
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        bridge: &CoreBridge,
        cache: &mut L1ImageCache,
        pal: ApplePalette,
    ) -> Option<MediaId> {
        let mut clicked_id = None;

        if let Some(deadline) = self.pending_debounce {
            let now = Instant::now();
            if now >= deadline {
                self.pending_debounce = None;
                self.dispatch_search(1, bridge);
            } else {
                ui.ctx.request_repaint_after(deadline - now);
            }
        }

        ui.padded(vec2(SPACE_LG, SPACE_LG), |ui| {
            ui.with_max_width(1340.0, |ui| {
                let filter_width = 136.0;
                let random_width = 122.0;
                let sort_width = (ui.available_width() * 0.36).clamp(390.0, 480.0);
                let search_width = ui.available_width()
                    - sort_width
                    - filter_width
                    - random_width
                    - 3.0 * SPACE_SM;
                let mut history_pick: Option<SmolStr> = None;
                let mut clear_history = false;
                ui.horizontal(|ui| {
                    ui.spacing = SPACE_SM;
                    let search_resp = ui.add(
                        TextEdit::new(&mut self.query)
                            .search()
                            .hint("Поиск аниме…")
                            .width(search_width),
                    );
                    if self.focus_requested {
                        self.focus_requested = false;
                        ui.ctx.set_focus(Some(search_resp.id));
                    }
                    if self.query != self.last_query {
                        self.last_query = self.query.clone();
                        self.pending_debounce = Some(Instant::now() + Duration::from_millis(260));
                        ui.ctx.request_repaint_after(Duration::from_millis(260));
                    }
                    if ui.ctx.shows_focus(search_resp.id) && ui.ctx.input.take_key(Key::Enter) {
                        self.pending_debounce = None;
                        let submitted = self.query.clone();
                        self.record_search_history(&submitted);
                        self.dispatch_search(1, bridge);
                    }

                    let prev_sort = self.sort_idx;
                    ui.add(
                        pal.segmented(&mut self.sort_idx, &SORT_LABELS)
                            .width(sort_width)
                            .fit(),
                    );
                    if self.sort_idx != prev_sort {
                        self.dispatch_search(1, bridge);
                    }

                    if ui
                        .add(
                            Button::new("Случайное")
                                .icon(Icon::Star)
                                .width(random_width),
                        )
                        .clicked()
                    {
                        let nanos = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_nanos() as u64;
                        let seed = nanos ^ (self.grid.len() as u64).rotate_left(17);
                        if let Some(id) = self.grid.pick_random_id(seed) {
                            clicked_id = Some(id);
                        } else {
                            ui.ctx
                                .toast(Some(Icon::Warning), "Нет загруженных тайтлов для выбора");
                        }
                    }

                    let f_count = self.active_filter_count();
                    let filter_label = if f_count > 0 {
                        format!("Фильтры ({f_count})")
                    } else {
                        "Фильтры".to_owned()
                    };
                    if ui
                        .add(
                            Button::new(&filter_label)
                                .icon(Icon::Sliders)
                                .width(filter_width)
                                .selected(self.filters_open),
                        )
                        .clicked()
                    {
                        self.filters_open = !self.filters_open;
                    }
                });

                if !self.search_history.is_empty() {
                    ui.space(SPACE_XS);
                    ui.horizontal(|ui| {
                        ui.spacing = SPACE_XS;
                        ui.styled_text("Недавние:", AppleType::fine_print(), pal.ink_muted);
                        for item in &self.search_history {
                            if ui.add(Button::new(item.as_str()).small()).clicked() {
                                history_pick = Some(item.clone());
                            }
                        }
                        if ui.add(Button::new("Очистить").plain().small()).clicked() {
                            clear_history = true;
                        }
                    });
                }
                if clear_history {
                    self.search_history.clear();
                } else if let Some(q) = history_pick {
                    self.apply_query(q.as_str(), bridge);
                }

                // Expandable Filter Utility Card (stable scope_id)
                ui.scope_id(Id::new("catalog-filters-scope"), |ui| {
                    if self.filters_open {
                        ui.space(SPACE_SM);
                        ui.card(|ui| {
                            ui.padded(vec2(SPACE_MD, SPACE_SM), |ui| {
                                ui.horizontal(|ui| {
                                    ui.styled_text("Формат:", AppleType::caption_strong(), pal.ink);
                                    ui.space(SPACE_XS);
                                    for (fmt, label) in FORMAT_OPTIONS {
                                        let active = self.selected_format == Some(fmt);
                                        if ui
                                            .add(Button::new(label).small().selected(active))
                                            .clicked()
                                        {
                                            self.selected_format =
                                                if active { None } else { Some(fmt) };
                                            self.dispatch_search(1, bridge);
                                        }
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.styled_text("Сезон:", AppleType::caption_strong(), pal.ink);
                                    ui.space(SPACE_XS);
                                    for (season, label) in SEASON_OPTIONS {
                                        let active = self.selected_season == Some(season);
                                        if ui
                                            .add(Button::new(label).small().selected(active))
                                            .clicked()
                                        {
                                            self.selected_season =
                                                if active { None } else { Some(season) };
                                            self.dispatch_search(1, bridge);
                                        }
                                    }
                                    ui.styled_text("Год", AppleType::caption_strong(), pal.ink);
                                    ui.add(
                                        TextEdit::new(&mut self.year_text)
                                            .hint("Любой")
                                            .width(98.0),
                                    );
                                    self.year_text.retain(|c| c.is_ascii_digit());
                                    self.year_text.truncate(4);
                                    let year = self
                                        .year_text
                                        .parse::<u16>()
                                        .ok()
                                        .filter(|y| (1960..=2100).contains(y));
                                    if (self.year_text.is_empty() || year.is_some())
                                        && year != self.selected_year
                                    {
                                        self.selected_year = year;
                                        self.dispatch_search(1, bridge);
                                    }
                                    if !self.year_text.is_empty() && year.is_none() {
                                        ui.styled_text(
                                            "1960–2100",
                                            AppleType::fine_print(),
                                            pal.ink_muted,
                                        );
                                    }
                                });

                                if let Some(studio) = self.selected_studio.clone() {
                                    ui.horizontal(|ui| {
                                        ui.styled_text(
                                            "Студия:",
                                            AppleType::caption_strong(),
                                            pal.ink,
                                        );
                                        ui.space(SPACE_XS);
                                        let label = format!("{studio} ×");
                                        if ui
                                            .add(Button::new(&label).small().selected(true))
                                            .clicked()
                                        {
                                            self.selected_studio = None;
                                            self.dispatch_search(1, bridge);
                                        }
                                    });
                                }

                                self.genre_filters(ui, bridge);
                                ui.horizontal(|ui| {
                                    let prev_hide = self.hide_completed;
                                    ui.toggle(&mut self.hide_completed, "Скрыть просмотренные");
                                    if self.hide_completed != prev_hide {
                                        self.rebuild_cards();
                                    }
                                    if (self.active_filter_count() > 0
                                        || !self.year_text.is_empty())
                                        && ui.add(Button::new("Сбросить").plain().small()).clicked()
                                    {
                                        self.selected_format = None;
                                        self.selected_season = None;
                                        self.selected_year = None;
                                        self.year_text.clear();
                                        self.selected_genres.clear();
                                        self.selected_studio = None;
                                        self.hide_completed = false;
                                        self.dispatch_search(1, bridge);
                                    }
                                });
                            });
                        });
                    }
                });

                ui.space(4.0);

                if self.grid.is_empty() && !self.loading && !self.has_more {
                    let mut retry = false;
                    let err_msg = self.error.clone();
                    ui.card(|ui| {
                        ui.padded(vec2(SPACE_LG, SPACE_LG), |ui| {
                            if let Some(ref err) = err_msg {
                                ui.styled_text(
                                    "Не удалось загрузить каталог",
                                    AppleType::body_strong(),
                                    pal.ink,
                                );
                                ui.space(4.0);
                                ui.styled_text(err.as_str(), AppleType::caption(), pal.ink_muted);
                                ui.space(SPACE_SM);
                                if ui.add(Button::new("Повторить").small()).clicked() {
                                    retry = true;
                                }
                            } else {
                                ui.styled_text("Ничего не найдено", AppleType::body_strong(), pal.ink);
                                ui.space(4.0);
                                ui.styled_text(
                                    "Попробуйте изменить запрос или сбросить фильтры.",
                                    AppleType::caption(),
                                    pal.ink_muted,
                                );
                            }
                        });
                    });
                    if retry {
                        self.error = None;
                        self.loading = true;
                        bridge.reset_network_and_reload(vec![CoreCommand::Search(Box::new(
                            self.build_filter(1),
                        ))]);
                    }
                    return;
                }

                let near_bottom =
                    ScrollArea::new()
                        .id("catalog-grid")
                        .insets(0.0, 88.0)
                        .show(ui, |ui| {
                            let mut renderer = CardRenderer {
                                cache,
                                bridge,
                                pal,
                                prefer_russian: self.prefer_russian,
                                prefetched: &mut self.prefetched,
                            };
                            let (clicked, near) =
                                self.grid.show(ui, CATALOG_SURFACE_ID, &mut renderer);
                            clicked_id = clicked;
                            if self.loading {
                                ui.horizontal_centered(|ui| {
                                    ui.spinner();
                                });
                            }
                            near || self.grid.is_empty()
                        });

                if near_bottom && self.has_more && !self.loading && self.pending_debounce.is_none()
                {
                    self.dispatch_search(self.page.saturating_add(1), bridge);
                }
            });
        });

        clicked_id
    }

    fn genre_filters(&mut self, ui: &mut Ui, bridge: &CoreBridge) {
        let mut options = SmallVec::<[(&str, &str); 24]>::from_slice(&CATALOG_GENRES);
        if !self.censorship_enabled {
            options.push(("Hentai", "Хентай"));
        }
        for genre in &self.selected_genres {
            if !options.iter().any(|&(key, _)| key == genre.as_str()) {
                options.push((genre, genre));
            }
        }
        let mut toggle = None;
        let width = ui.available_width();
        let mut rest = options.as_slice();
        while !rest.is_empty() {
            ui.horizontal(|ui| {
                ui.spacing = SPACE_XS;
                let mut used = 0.0;
                while let Some((&(key, label), tail)) = rest.split_first() {
                    let chip_width = ui
                        .layout_text(label, &AppleType::fine_print().weight(Weight::Semibold))
                        .size
                        .x
                        + 24.0;
                    if used > 0.0 && used + chip_width > width {
                        break;
                    }
                    let active = self.selected_genres.iter().any(|g| g.as_str() == key);
                    if ui
                        .add(
                            Button::new(label)
                                .small()
                                .width(chip_width)
                                .selected(active),
                        )
                        .clicked()
                    {
                        toggle = Some((SmolStr::new(key), active));
                    }
                    used += chip_width + SPACE_XS;
                    rest = tail;
                }
            });
        }
        drop(options);
        if let Some((genre, active)) = toggle {
            if active {
                self.selected_genres.retain(|g| g != &genre);
            } else {
                self.selected_genres.push(genre);
            }
            self.dispatch_search(1, bridge);
        }
    }
}
