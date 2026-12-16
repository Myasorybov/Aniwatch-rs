use std::collections::HashSet;
use std::fmt::Write;
use std::ops::Range;

use aniwatch_core::{CoreCommand, ImageTarget, PrefetchTarget};
use aniwatch_types::{
    ImageKey, ImageVariant, LoadPriority, MalId, MediaCardTable, MediaFormat, MediaId,
    SafeImageUrl, Score100, ViewportRange, WatchStatus,
};
use rust_glass::prelude::*;
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::image_cache::{DecodedImageKey, L1ImageCache};
use crate::runtime::{CoreBridge, ImageDecodeRequest};
use crate::theme::{
    cover_uv, draw_product_shadow, ApplePalette, AppleType, RADIUS_CARD_ART, SPACE_XS,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridLayout {
    pub cols: usize,
    pub card_w: f32,
    pub poster_h: f32,
    pub gap: f32,
    pub row_height: f32,
}

#[must_use]
pub fn compute_grid_layout(avail_w: f32) -> GridLayout {
    let gap = 12.0_f32;
    let w = avail_w.max(1.0);
    let cols = ((w + gap) / (160.0 + gap)).floor() as usize;
    let cols = cols.clamp(2, 8);
    let card_w = ((w - gap * (cols as f32 - 1.0)) / cols as f32).clamp(1.0, 216.0);
    let poster_h = (card_w / 0.69).round();
    let row_height = poster_h + CAPTION_HEIGHT;
    GridLayout {
        cols,
        card_w,
        poster_h,
        gap,
        row_height,
    }
}

#[derive(Clone, Debug)]
pub struct MediaCardData {
    pub id: MediaId,
    pub mal_id: Option<MalId>,
    pub title: SmolStr,
    pub thumb_url: Option<SafeImageUrl>,
    pub cover_url: Option<SafeImageUrl>,
    russian_title: Option<SmolStr>,
    pub watch_status: Option<WatchStatus>,
    pub meta_line: SmolStr,
    pub score_text: Option<SmolStr>,
}

impl MediaCardData {
    pub(super) fn from_table(table: &MediaCardTable, i: usize) -> Self {
        Self {
            id: table.ids[i],
            mal_id: table.mal_ids[i],
            title: table.titles[i].clone(),
            russian_title: table.russian_titles[i].clone(),
            thumb_url: table.thumb_urls[i].clone(),
            cover_url: table.cover_urls[i].clone(),
            watch_status: table.watch_statuses[i],
            meta_line: Self::build_meta_line(table.years[i], table.episodes[i], table.formats[i]),
            score_text: Self::format_score(table.scores[i]),
        }
    }

    pub(super) fn display_title(&self, prefer_russian: bool) -> &str {
        self.russian_title
            .as_deref()
            .filter(|s| prefer_russian && !s.trim().is_empty())
            .unwrap_or(&self.title)
    }

    #[must_use]
    pub fn build_meta_line(
        year: Option<u16>,
        episodes: Option<u16>,
        format: MediaFormat,
    ) -> SmolStr {
        let fmt = match format {
            MediaFormat::Tv => "ТВ",
            MediaFormat::TvShort => "ТВ-кор.",
            MediaFormat::Movie => "Фильм",
            MediaFormat::Ova => "OVA",
            MediaFormat::Ona => "ONA",
            MediaFormat::Special => "Спец",
            MediaFormat::Music => "Клип",
            MediaFormat::Unknown => "",
        };
        let mut out = String::with_capacity(36);
        if let Some(y) = year {
            let _ = write!(out, "{y}");
        }
        if let Some(ep) = episodes {
            if !out.is_empty() {
                out.push_str(" · ");
            }
            let _ = write!(out, "{ep} эп.");
        }
        if !fmt.is_empty() {
            if !out.is_empty() {
                out.push_str(" · ");
            }
            out.push_str(fmt);
        }
        SmolStr::from(out)
    }

    #[must_use]
    pub fn format_score(score: Option<Score100>) -> Option<SmolStr> {
        score.map(|s| smol_str::format_smolstr!("{}.{}", s.get() / 10, s.get() % 10))
    }
}

#[must_use]
pub fn format_watch_status_short(status: WatchStatus) -> &'static str {
    match status {
        WatchStatus::Watching => "Смотрю",
        WatchStatus::Repeating => "Пересматриваю",
        WatchStatus::Planning => "В планах",
        WatchStatus::Completed => "Просмотрено",
        WatchStatus::Paused => "Отложено",
        WatchStatus::Dropped => "Брошено",
    }
}

const CAPTION_HEIGHT: f32 = 64.0;

/// Half-open indices for a uniform horizontal rail or vertical grid. The
/// origin is in screen coordinates, including the scroll offset and header.
pub(super) fn visible_items(
    origin: f32,
    stride: f32,
    count: usize,
    low: f32,
    high: f32,
) -> Range<usize> {
    let first = (((low - origin) / stride).floor() as usize).min(count);
    let end = (((high - origin) / stride).ceil() as usize).clamp(first, count);
    first..end
}

#[derive(Default)]
pub(super) struct CardGrid {
    cards: Vec<MediaCardData>,
    shown: Vec<usize>,
    seen: HashSet<MediaId>,
    last_viewport: Option<ViewportRange>,
}

impl CardGrid {
    pub(super) fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }

    pub(super) fn first_id(&self) -> Option<MediaId> {
        self.shown.first().map(|&i| self.cards[i].id)
    }

    pub(super) fn append(&mut self, table: &MediaCardTable, hidden: Option<&HashSet<MediaId>>) {
        for (i, &id) in table.ids.iter().enumerate() {
            if self.seen.insert(id) {
                if !hidden.is_some_and(|ids| ids.contains(&id)) {
                    self.shown.push(self.cards.len());
                }
                self.cards.push(MediaCardData::from_table(table, i));
            }
        }
    }

    pub(super) fn refilter(&mut self, hidden: Option<&HashSet<MediaId>>) {
        self.last_viewport = None;
        self.shown.clear();
        self.shown
            .extend(self.cards.iter().enumerate().filter_map(|(i, card)| {
                (!hidden.is_some_and(|ids| ids.contains(&card.id))).then_some(i)
            }));
    }

    fn targets(&self, range: Range<usize>) -> Vec<ImageTarget> {
        self.shown[range]
            .iter()
            .map(|&i| {
                let card = &self.cards[i];
                ImageTarget {
                    media_id: card.id,
                    // Decode and prefetch the same variant, including on cover-only titles.
                    thumb_url: if card.cover_url.is_none() {
                        card.thumb_url.clone()
                    } else {
                        None
                    },
                    cover_url: card.cover_url.clone(),
                    banner_url: None,
                }
            })
            .collect()
    }

    /// Reserve the whole scroll extent once. Only visible rows need text,
    /// interaction regions or poster decodes, regardless of the page count.
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        surface: u16,
        renderer: &mut CardRenderer<'_>,
    ) -> (Option<MediaId>, bool) {
        let layout = compute_grid_layout(ui.available_width());
        let total = self.shown.len();
        let rows = total.div_ceil(layout.cols);
        let stride = layout.row_height + 16.0;
        let width = (layout.card_w + layout.gap) * layout.cols as f32 - layout.gap;
        let bounds = ui.allocate(vec2(
            ui.available_width(),
            (stride * rows as f32 - 16.0).max(0.0),
        ));
        let visible = visible_items(bounds.min.y, stride, rows, ui.clip.min.y, ui.clip.max.y);
        if visible.is_empty() {
            self.last_viewport = None;
            return (None, false);
        }
        let start = visible.start * layout.cols;
        let end = (visible.end * layout.cols).min(total);
        let preload = (end + 2 * layout.cols).min(total);
        if let Ok(range) = ViewportRange::new(
            surface,
            start as u32,
            end as u32,
            start as u32,
            preload as u32,
        ) {
            if self.last_viewport != Some(range) {
                self.last_viewport = Some(range);
                renderer.bridge.update_viewport(
                    range,
                    &self.targets(start..end),
                    &self.targets(end..preload),
                );
            }
        }

        let near_bottom = visible.end >= rows.saturating_sub(1);
        let mut clicked = None;
        for row in visible {
            let y = bounds.min.y + row as f32 * stride;
            let row_rect = rect(bounds.center().x - width * 0.5, y, width, layout.row_height);
            ui.row_in_rect(("grid", surface, row), row_rect, |ui| {
                ui.spacing = layout.gap;
                let start = row * layout.cols;
                for &i in &self.shown[start..(start + layout.cols).min(total)] {
                    let card = &self.cards[i];
                    if renderer.draw(ui, card, layout.card_w, layout.poster_h) {
                        clicked = Some(card.id);
                    }
                }
            });
        }
        (clicked, near_bottom)
    }
}

pub(super) struct CardRenderer<'a> {
    pub cache: &'a mut L1ImageCache,
    pub bridge: &'a CoreBridge,
    pub pal: ApplePalette,
    pub upscale: bool,
    pub prefer_russian: bool,
    pub prefetched: &'a mut HashSet<MediaId>,
}

/// Use shaped glyph positions so long Cyrillic titles cannot cover metadata.
pub(super) fn title_layout(
    ui: &mut Ui,
    text: &str,
    style: TextStyle,
    width: f32,
    lines: usize,
) -> std::rc::Rc<rust_glass::text::TextLayout> {
    let style = style.wrap(width);
    let layout = ui.layout_text(text, &style);
    let (_, _, height) = layout.caret(0);
    if layout.size.y <= height * lines as f32 + 0.5 {
        return layout;
    }
    let cut = layout.hit(vec2(
        (width - style.size * 1.3).max(0.0),
        height * (lines as f32 - 0.5),
    ));
    let shortened = smol_str::format_smolstr!("{}…", text[..cut].trim_end());
    ui.layout_text(&shortened, &style)
}

/// Ensures the poster texture is requested if not yet in `L1ImageCache`.
pub fn ensure_poster_loaded(
    item: &MediaCardData,
    card_w: f32,
    poster_h: f32,
    upscale: bool,
    priority: LoadPriority,
    cache: &mut L1ImageCache,
    bridge: &CoreBridge,
) -> Option<(ImageId, u32, u32)> {
    // Nearby window widths should reuse one decoded texture.
    let bucket = |size: f32, min: u16, max: u16| {
        let pixels = (size * 2.0).round() as u16;
        pixels
            .clamp(min, max)
            .div_ceil(32)
            .saturating_mul(32)
            .min(max)
    };
    let target_w = bucket(card_w, 160, 520);
    let target_h = bucket(poster_h, 220, 740);
    let variant = if item.cover_url.is_some() {
        ImageVariant::Cover
    } else {
        ImageVariant::Thumb
    };
    let key = DecodedImageKey {
        key: ImageKey {
            id: aniwatch_types::ImageId::new(item.id.as_nonzero()),
            variant,
        },
        target_width: target_w,
        target_height: target_h,
        upscaled: upscale,
    };
    if let Some(hit) = cache.get(&key) {
        return Some(hit);
    }

    let url = item.cover_url.clone().or_else(|| item.thumb_url.clone());
    if let Some(url) = url {
        bridge.request_image(ImageDecodeRequest {
            media_id: item.id,
            variant,
            url,
            priority,
            target_width: target_w,
            target_height: target_h,
            upscale,
            cancel: CancellationToken::new(),
        });
    }
    None
}

impl CardRenderer<'_> {
    pub(super) fn draw(
        &mut self,
        ui: &mut Ui,
        item: &MediaCardData,
        card_w: f32,
        poster_h: f32,
    ) -> bool {
        let pal = self.pal;
        let total_h = poster_h + CAPTION_HEIGHT;
        let id = ui.make_id(("media-card", item.id.get()));
        let card_rect = ui.allocate(vec2(card_w, total_h));
        let response = ui.interact(id, card_rect, Sense::Click);

        if response.hovered() && self.prefetched.insert(item.id) {
            if let Ok(Some(detail)) = self.bridge.core().get_cached_detail(item.id) {
                crate::views::detail::warm_detail_header_textures(
                    &detail,
                    LoadPriority::Preload,
                    self.upscale,
                    self.cache,
                    self.bridge,
                );
            }
            let target = PrefetchTarget {
                media_id: item.id,
                mal_id: item.mal_id,
                title: item.title.clone(),
                cover_url: item.cover_url.clone(),
            };
            self.bridge
                .dispatch(CoreCommand::PrefetchMedia(Box::new(target)));
        }

        let poster_rect = Rect::from_min_size(card_rect.min, vec2(card_w, poster_h));

        let tex = ensure_poster_loaded(
            item,
            card_w,
            poster_h,
            self.upscale,
            LoadPriority::Visible,
            self.cache,
            self.bridge,
        );

        let name_layout = title_layout(
            ui,
            item.display_title(self.prefer_russian),
            AppleType::caption_strong(),
            card_w,
            2,
        );
        let status_layout = item.watch_status.map(|st| {
            ui.layout_text(
                format_watch_status_short(st),
                &AppleType::fine_print().weight(Weight::Semibold),
            )
        });
        let meta_layout = if item.meta_line.is_empty() {
            None
        } else {
            Some(title_layout(
                ui,
                &item.meta_line,
                AppleType::fine_print(),
                card_w,
                1,
            ))
        };
        let score_layout = item.score_text.as_ref().map(|s| {
            ui.layout_text(
                s.as_str(),
                &AppleType::fine_print().weight(Weight::Semibold),
            )
        });

        {
            let mut p = ui.painter();
            draw_product_shadow(&mut p, poster_rect, RADIUS_CARD_ART, pal);

            if let Some((img_id, iw, ih)) = tex {
                let uv = cover_uv(iw, ih, poster_rect);
                p.image(poster_rect, RADIUS_CARD_ART, img_id, uv, Color::WHITE);
            } else {
                p.gradient(
                    poster_rect,
                    RADIUS_CARD_ART,
                    pal.tile_2,
                    pal.surface_pearl,
                    vec2(0.4, 1.0),
                );
                p.icon(
                    poster_rect.center(),
                    34.0,
                    Icon::Photo,
                    pal.ink_muted.alpha(0.46),
                );
            }

            if response.hovered() {
                p.stroke(poster_rect, RADIUS_CARD_ART, 1.5, pal.link);
            } else {
                p.stroke(poster_rect, RADIUS_CARD_ART, 1.0, pal.hairline);
            }

            // Score pill over top-right corner of poster.
            if let Some(ref s_layout) = score_layout {
                let pill_w = s_layout.size.x + 26.0;
                let pill_rect = Rect::from_min_size(
                    vec2(poster_rect.max.x - pill_w - 8.0, poster_rect.min.y + 8.0),
                    vec2(pill_w, 22.0),
                );
                p.fill(pill_rect, Corner::Capsule, Color::black(0.78));
                p.icon(
                    vec2(pill_rect.min.x + 11.0, pill_rect.center().y),
                    11.0,
                    Icon::Star,
                    pal.gold,
                );
                p.text(
                    vec2(
                        pill_rect.min.x + 20.0,
                        pill_rect.center().y - s_layout.size.y * 0.5,
                    ),
                    s_layout,
                    Color::WHITE,
                );
            }

            // Keep status readable independently of the poster and its colours.
            if let (Some(status), Some(label)) = (item.watch_status, status_layout) {
                let dot_color = match status {
                    WatchStatus::Completed => pal.green,
                    WatchStatus::Watching | WatchStatus::Repeating => Color::hex(0x96AEFF),
                    WatchStatus::Paused => pal.orange,
                    WatchStatus::Dropped => pal.red,
                    WatchStatus::Planning => Color::gray(0.75),
                };
                let badge = rect(
                    poster_rect.min.x + 8.0,
                    poster_rect.max.y - 30.0,
                    label.size.x + 28.0,
                    22.0,
                );
                p.fill(badge, Corner::Capsule, Color::black(0.78));
                p.fill(
                    rect(badge.min.x + 8.0, badge.center().y - 3.0, 6.0, 6.0),
                    Corner::Capsule,
                    dot_color,
                );
                p.text(
                    vec2(badge.min.x + 19.0, badge.center().y - label.size.y * 0.5),
                    &label,
                    Color::WHITE,
                );
            }

            let title_pos = vec2(card_rect.min.x, poster_rect.max.y + SPACE_XS);
            p.text(
                title_pos,
                &name_layout,
                if response.hovered() {
                    pal.link
                } else {
                    pal.ink
                },
            );
            if let Some(ref m_layout) = meta_layout {
                let meta_pos = vec2(card_rect.min.x, title_pos.y + name_layout.size.y + 3.0);
                p.text(meta_pos, m_layout, pal.ink_muted);
            }
        }

        response.clicked()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aniwatch_types::{MediaCard, ThemeSkin};

    #[test]
    fn grid_and_labels_match_mobile() {
        for (width, cols) in [(288, 2), (480, 2), (504, 3), (880, 5), (1312, 7), (1600, 8)] {
            let grid = compute_grid_layout(width as f32);
            assert_eq!(grid.cols, cols);
            assert!((grid.card_w + grid.gap) * cols as f32 - grid.gap <= width as f32 + 0.01);
        }
        assert_eq!(
            MediaCardData::build_meta_line(Some(1998), Some(26), MediaFormat::Tv),
            "1998 · 26 эп. · ТВ"
        );
        assert_eq!(
            MediaCardData::format_score(Score100::try_from(87u8).ok()).as_deref(),
            Some("8.7")
        );
        assert_ne!(
            ApplePalette::for_skin(ThemeSkin::Dark).canvas,
            ApplePalette::for_skin(ThemeSkin::Amoled).canvas
        );
    }

    #[test]
    fn clips_both_axes_without_losing_partial_rows() {
        assert_eq!(visible_items(930.0, 300.0, 10_000, 0.0, 860.0), 0..0);
        assert_eq!(visible_items(-300.0, 300.0, 10_000, 0.0, 600.0), 1..3);
        assert_eq!(visible_items(-301.0, 300.0, 10_000, 0.0, 600.0), 1..4);
        assert_eq!(visible_items(-899.0, 180.0, 6, 0.0, 1360.0), 4..6);
        assert_eq!(visible_items(-1080.0, 180.0, 6, 0.0, 1360.0), 6..6);
    }

    #[test]
    fn large_grid_reports_only_visible_rows_and_two_ahead() {
        let table = MediaCardTable::from_cards((1..=10_000u32).map(|id| MediaCard {
            id: MediaId::try_from(id).unwrap(),
            mal_id: None,
            title: "Test".into(),
            thumb_url: None,
            cover_url: None,
            genres: Default::default(),
            episodes: None,
            year: None,
            score: None,
            format: MediaFormat::Tv,
            watch_status: None,
        }));
        let mut grid = CardGrid::default();
        grid.append(&table, None);
        grid.append(&table, None);
        assert_eq!(grid.shown.len(), 10_000);
        let hidden = HashSet::from([table.ids[0]]);
        grid.refilter(Some(&hidden));
        assert_eq!(grid.first_id(), Some(table.ids[1]));

        let path = std::env::temp_dir().join(format!("aniwatch-grid-{}", std::process::id()));
        let bridge = CoreBridge::start_for_test(&path).unwrap();
        let mut cache = L1ImageCache::with_defaults();
        let mut prefetched = HashSet::new();
        let mut renderer = CardRenderer {
            cache: &mut cache,
            bridge: &bridge,
            pal: ApplePalette::for_skin(ThemeSkin::Dark),
            upscale: false,
            prefer_russian: true,
            prefetched: &mut prefetched,
        };
        let mut ctx = Context::new();
        let layout = compute_grid_layout(880.0);
        let stride = layout.row_height + 16.0;
        ctx.begin_frame(vec2(880.0, 600.0), 1.0, 0.0, &[]);
        let screen = ctx.screen;
        region(&mut ctx, "grid-test", screen, |ui| {
            ui.clip = screen;
            ui.cursor.y = -1000.0 * stride;
            let (_, near_end) = grid.show(ui, 2, &mut renderer);
            assert!(!near_end);
        });
        ctx.end_frame();
        let range = grid.last_viewport.unwrap();
        assert_eq!(range.visible_start, 5000);
        assert_eq!(range.visible_end, 5010);
        assert_eq!(range.preload_end, 5020);
        grid.refilter(None);
        assert!(grid.last_viewport.is_none());
        assert_eq!(grid.first_id(), Some(table.ids[0]));
    }
}
