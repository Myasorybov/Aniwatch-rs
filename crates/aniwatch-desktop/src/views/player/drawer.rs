use rust_glass::prelude::*;

use crate::theme::{ApplePalette, AppleType, SPACE_SM, SPACE_XS};

use super::PlayerView;

const BLOCK_SIZE: usize = 50;

pub(super) fn draw_episodes_drawer(
    view: &mut PlayerView,
    ctx: &mut Context,
    pal: ApplePalette,
) -> Option<u16> {
    let screen = ctx.screen;
    let drawer_rect = rect(
        screen.max.x - 320.0,
        74.0,
        300.0,
        (screen.height() - 190.0).max(220.0),
    );
    let mut pick_ep = None;

    Panel::new("player-episodes-drawer", drawer_rect)
        .corner(20.0)
        .material(Material::THICK)
        .padding(14.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.styled_text("Серии", AppleType::body_strong(), ui.surface.text_color());
                ui.horizontal_right(|ui| {
                    if ui.add(Button::icon_only(Icon::Close).small().plain()).clicked() {
                        view.drawer_open = false;
                    }
                });
            });
            ui.space(SPACE_SM);
            pick_ep = draw_episodes_panel(view, ui, pal);
        });

    pick_ep
}

fn draw_episodes_panel(view: &mut PlayerView, ui: &mut Ui, pal: ApplePalette) -> Option<u16> {
    let Some(ref session) = view.session else {
        ui.styled_text(
            "Список серий доступен при онлайн-просмотре",
            AppleType::caption(),
            pal.ink_muted,
        );
        return None;
    };

    let numbers = &session.episodes.numbers;
    let watched = &session.episodes.watched;
    let titles = &session.episodes.titles;
    let active_ep = session.episode;
    let count = numbers.len();
    if count == 0 {
        ui.styled_text("Серии отсутствуют", AppleType::caption(), pal.ink_muted);
        return None;
    }

    let mut ordered: Vec<usize> = (0..count).collect();
    if view.ep_reverse {
        ordered.reverse();
    }
    let q = view.ep_query.trim().to_lowercase();
    let filtered: Vec<usize> = if q.is_empty() {
        ordered
    } else {
        ordered
            .into_iter()
            .filter(|&i| {
                numbers[i].to_string().contains(&q)
                    || titles.get(i).is_some_and(|t| t.to_lowercase().contains(&q))
            })
            .collect()
    };

    let mut visible: Vec<usize> = Vec::new();
    if count > 12 {
        ui.horizontal(|ui| {
            ui.spacing = 6.0;
            ui.add(
                TextEdit::new(&mut view.ep_query)
                    .search()
                    .hint("№ серии…")
                    .width(104.0),
            );

            if q.is_empty() && filtered.len() > BLOCK_SIZE {
                let block_count = filtered.len().div_ceil(BLOCK_SIZE);
                if view.ep_block >= block_count {
                    view.ep_block = 0;
                }
                let labels: Vec<String> = (0..block_count)
                    .map(|b| {
                        let s = b * BLOCK_SIZE;
                        let e = ((b + 1) * BLOCK_SIZE).min(filtered.len()) - 1;
                        format!("{}–{}", numbers[filtered[s]], numbers[filtered[e]])
                    })
                    .collect();
                let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                ComboBox::new(&mut view.ep_block, &refs)
                    .width(98.0)
                    .show(ui);
                let s = view.ep_block * BLOCK_SIZE;
                let e = (s + BLOCK_SIZE).min(filtered.len());
                visible.extend_from_slice(&filtered[s..e]);
            } else {
                visible = filtered;
            }

            if ui
                .add(
                    Button::icon_only(Icon::ChevronsUpDown)
                        .small()
                        .selected(view.ep_reverse),
                )
                .clicked()
            {
                view.ep_reverse = !view.ep_reverse;
                view.ep_block = 0;
            }
        });
        ui.space(SPACE_XS);
    } else {
        visible = filtered;
    }

    let mut picked = None;
    ScrollArea::new()
        .id("player-drawer-list")
        .show_rows(ui, 38.0, visible.len(), |ui, range| {
            let row_w = ui.available_width();
            for pos in range {
                let i = visible[pos];
                let ep = numbers[i];
                let is_cur = ep == active_ep;
                let is_w = watched.get(i).copied().unwrap_or(false);
                let label = if is_w {
                    format!("Серия {ep}  ✓")
                } else {
                    format!("Серия {ep}")
                };
                if ui
                    .add(Button::new(&label).width(row_w).selected(is_cur))
                    .clicked()
                {
                    picked = Some(ep);
                }
            }
        });
    picked
}