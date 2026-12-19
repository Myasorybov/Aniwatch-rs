use std::collections::HashSet;
use std::sync::Arc;

use aniwatch_types::{
    MediaCardTable, MediaId, SharedCollectionEntry, SharedCollectionSnapshot,
};
use rust_glass::prelude::*;
use smol_str::SmolStr;

use crate::image_cache::L1ImageCache;
use crate::runtime::CoreBridge;
use crate::theme::{ApplePalette, AppleType, SPACE_LG, SPACE_MD, SPACE_SM};
use crate::views::card::{CardGrid, CardRenderer};

const SHARED_COLLECTION_SURFACE_ID: u16 = 300;

pub enum SharedCollectionAction {
    None,
    OpenDetail(MediaId),
}

pub struct SharedCollectionView {
    prefer_russian: bool,
    loading: bool,
    error: Option<SmolStr>,
    snapshot: Option<Arc<SharedCollectionSnapshot>>,
    overwrite_existing: bool,
    select_open: bool,
    selected_ids: HashSet<MediaId>,
    grid: CardGrid,
    prefetched: HashSet<MediaId>,
}

impl SharedCollectionView {
    #[must_use]
    pub fn new(prefer_russian: bool) -> Self {
        Self {
            prefer_russian,
            loading: false,
            error: None,
            snapshot: None,
            overwrite_existing: false,
            select_open: false,
            selected_ids: HashSet::new(),
            grid: CardGrid::default(),
            prefetched: HashSet::new(),
        }
    }

    pub fn set_prefer_russian(&mut self, prefer: bool) {
        self.prefer_russian = prefer;
    }

    pub fn begin_loading(&mut self) {
        self.loading = true;
        self.error = None;
        self.snapshot = None;
        self.overwrite_existing = false;
        self.select_open = false;
        self.selected_ids.clear();
        self.grid = CardGrid::default();
        self.prefetched.clear();
    }

    pub fn apply_error(&mut self, message: SmolStr) {
        if self.loading {
            self.loading = false;
            self.error = Some(message);
        }
    }

    pub fn apply_snapshot(&mut self, snapshot: Arc<SharedCollectionSnapshot>) {
        self.loading = false;
        self.error = None;
        let mut table = MediaCardTable::with_capacity(snapshot.items.len());
        for item in snapshot.items.iter() {
            if let Some(ref card) = item.card {
                table.push(card.clone(), item.russian_title.clone());
            }
        }
        self.grid = CardGrid::default();
        self.grid.append(&table, None);
        self.prefetched.clear();
        self.selected_ids = snapshot.items.iter().map(|i| i.entry.media_id).collect();
        self.snapshot = Some(snapshot);
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        bridge: &CoreBridge,
        cache: &mut L1ImageCache,
        pal: ApplePalette,
    ) -> SharedCollectionAction {
        let mut action = SharedCollectionAction::None;
        let mut import_entries: Option<Vec<SharedCollectionEntry>> = None;
        let mut copy_url: Option<String> = None;

        ui.padded(vec2(SPACE_LG, SPACE_LG), |ui| {
            ui.with_max_width(1340.0, |ui| {
                if self.loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.space(SPACE_SM);
                        ui.styled_text("Загрузка общей коллекции…", AppleType::body(), pal.ink_muted);
                    });
                    return;
                }

                if let Some(ref err) = self.error {
                    ui.card(|ui| {
                        ui.padded(vec2(SPACE_LG, SPACE_LG), |ui| {
                            ui.styled_text(
                                "Не удалось загрузить коллекцию",
                                AppleType::body_strong(),
                                pal.ink,
                            );
                            ui.space(4.0);
                            ui.styled_text(err.as_str(), AppleType::caption(), pal.ink_muted);
                        });
                    });
                    return;
                }

                let Some(ref snap) = self.snapshot else {
                    ui.styled_text(
                        "Нет данных коллекции",
                        AppleType::body_strong(),
                        pal.ink_muted,
                    );
                    return;
                };

                let total = snap.items.len();
                let selected_count = snap
                    .items
                    .iter()
                    .filter(|i| self.selected_ids.contains(&i.entry.media_id))
                    .count();
                let count_label = format!("{selected_count} / {total} тайтлов");
                ui.horizontal(|ui| {
                    ui.spacing = SPACE_SM;
                    ui.styled_text(snap.title.as_str(), AppleType::display_lg(), pal.ink);
                    ui.styled_text(&count_label, AppleType::caption(), pal.ink_muted);
                });
                ui.space(SPACE_SM);

                let add_label = format!("Добавить ({selected_count})");
                ui.horizontal(|ui| {
                    ui.spacing = SPACE_SM;
                    if ui
                        .add(
                            Button::new(&add_label)
                                .icon(Icon::Plus)
                                .prominent(),
                        )
                        .clicked()
                    {
                        if selected_count > 0 {
                            import_entries = Some(
                                snap.items
                                    .iter()
                                    .filter(|i| self.selected_ids.contains(&i.entry.media_id))
                                    .map(|i| i.entry.clone())
                                    .collect(),
                            );
                        } else {
                            ui.ctx.toast(Some(Icon::Warning), "Выберите хотя бы один тайтл");
                        }
                    }
                    if ui
                        .add(
                            Button::new(if self.select_open {
                                "Скрыть выбор"
                            } else {
                                "Выбрать тайтлы"
                            })
                            .selected(self.select_open),
                        )
                        .clicked()
                    {
                        self.select_open = !self.select_open;
                    }
                    if ui
                        .add(Button::new("Скопировать ссылку").icon(Icon::Share))
                        .clicked()
                    {
                        copy_url = Some(snap.source_url.to_string());
                    }
                    ui.toggle(&mut self.overwrite_existing, "Перезаписывать существующие");
                });

                if self.select_open {
                    ui.space(SPACE_SM);
                    ui.card(|ui| {
                        ui.padded(vec2(SPACE_MD, SPACE_SM), |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing = SPACE_SM;
                                if ui.add(Button::new("Выбрать все").small()).clicked() {
                                    self.selected_ids =
                                        snap.items.iter().map(|i| i.entry.media_id).collect();
                                }
                                if ui.add(Button::new("Снять все").small()).clicked() {
                                    self.selected_ids.clear();
                                }
                            });
                            ui.space(6.0);
                            for item in snap.items.iter() {
                                let id = item.entry.media_id;
                                let mut checked = self.selected_ids.contains(&id);
                                let fallback = format!("Тайтл #{}", id.get());
                                let title = item
                                    .russian_title
                                    .as_deref()
                                    .filter(|s| self.prefer_russian && !s.is_empty())
                                    .or_else(|| item.card.as_ref().map(|c| c.title.as_str()))
                                    .unwrap_or(&fallback);
                                if ui.checkbox(&mut checked, title).clicked() {
                                    if checked {
                                        self.selected_ids.insert(id);
                                    } else {
                                        self.selected_ids.remove(&id);
                                    }
                                }
                            }
                        });
                    });
                }

                ui.space(SPACE_MD);

                if self.grid.is_empty() {
                    ui.styled_text(
                        "Карточки тайтлов не удалось загрузить, но вы всё равно можете добавить их в коллекцию.",
                        AppleType::caption(),
                        pal.ink_muted,
                    );
                    return;
                }

                ScrollArea::new()
                    .id("shared-collection-grid")
                    .insets(0.0, 88.0)
                    .show(ui, |ui| {
                        let mut renderer = CardRenderer {
                            cache,
                            bridge,
                            pal,
                            prefer_russian: self.prefer_russian,
                            prefetched: &mut self.prefetched,
                        };
                        let (clicked, _) =
                            self.grid.show(ui, SHARED_COLLECTION_SURFACE_ID, &mut renderer);
                        if let Some(id) = clicked {
                            action = SharedCollectionAction::OpenDetail(id);
                        }
                    });
            });
        });

        if let Some(url) = copy_url {
            ui.ctx.copy_text(url);
            ui.ctx
                .toast(Some(Icon::Check), "Ссылка на коллекцию скопирована");
        }
        if let Some(entries) = import_entries {
            match bridge
                .core()
                .import_shared_collection(&entries, self.overwrite_existing)
            {
                Ok(added) => {
                    let msg = if added > 0 {
                        format!("Импортировано тайтлов в коллекцию: {added}")
                    } else {
                        "Все выбранные тайтлы уже есть в вашей коллекции".to_owned()
                    };
                    ui.ctx.toast(Some(Icon::Check), msg);
                }
                Err(err) => {
                    ui.ctx.toast(Some(Icon::Warning), err.to_string());
                }
            }
        }

        action
    }
}
