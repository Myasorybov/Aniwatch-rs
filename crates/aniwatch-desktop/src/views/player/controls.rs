use std::time::{Duration, Instant};

use aniwatch_types::PlayerUpscaleMode;
use rust_glass::context::{Cursor, Order};
use rust_glass::prelude::*;
use rust_glass::widgets::popup::tooltip;

use crate::player::{PlayerState, effective_upscale_mode, upscale_mode_label};
use crate::runtime::CoreBridge;
use crate::theme::{ApplePalette, AppleType, truncate_text};

use super::PlayerView;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct HudAction {
    pub go_back: bool,
    pub switch_episode: Option<u16>,
    pub toggle_fullscreen: bool,
}

pub(super) fn fmt_time(sec: u32) -> String {
    let h = sec / 3600;
    let m = (sec % 3600) / 60;
    let s = sec % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub(super) fn fmt_speed(speed_x100: u16) -> String {
    match speed_x100 {
        100 => "1×".to_owned(),
        125 => "1.25×".to_owned(),
        150 => "1.5×".to_owned(),
        200 => "2×".to_owned(),
        75 => "0.75×".to_owned(),
        other => format!("{:.2}×", f32::from(other) / 100.0),
    }
}

fn hud_icon_btn(
    ui: &mut Ui,
    id_key: impl std::hash::Hash,
    rect: Rect,
    icon: Icon,
    enabled: bool,
    tip: &str,
) -> bool {
    let id = ui.make_id(id_key);
    let sense = if enabled { Sense::Click } else { Sense::Hover };
    let r = ui.interact(id, rect, sense);
    if enabled && r.hovered {
        ui.ctx.cursor = Cursor::Pointer;
    }
    if r.hovered && !tip.is_empty() {
        tooltip(ui.ctx, id, rect, tip);
    }

    let bg = if !enabled {
        Color::TRANSPARENT
    } else if r.held {
        Color::white(0.24)
    } else if r.hovered {
        Color::white(0.14)
    } else {
        Color::TRANSPARENT
    };
    let fg = if enabled {
        Color::WHITE
    } else {
        Color::white(0.28)
    };
    let mut p = ui.painter();
    if bg.a > 0.0 {
        p.fill(rect, Corner::Capsule, bg);
    }
    p.icon(rect.center(), 17.0, icon, fg);
    enabled && r.clicked()
}

fn hud_step_ep_btn(
    ui: &mut Ui,
    id_key: impl std::hash::Hash,
    rect: Rect,
    is_next: bool,
    enabled: bool,
    tip: &str,
) -> bool {
    let id = ui.make_id(id_key);
    let sense = if enabled { Sense::Click } else { Sense::Hover };
    let r = ui.interact(id, rect, sense);
    if enabled && r.hovered {
        ui.ctx.cursor = Cursor::Pointer;
    }
    if r.hovered && !tip.is_empty() {
        tooltip(ui.ctx, id, rect, tip);
    }

    let bg = if !enabled {
        Color::TRANSPARENT
    } else if r.held {
        Color::white(0.24)
    } else if r.hovered {
        Color::white(0.14)
    } else {
        Color::TRANSPARENT
    };
    let fg = if enabled {
        Color::WHITE
    } else {
        Color::white(0.28)
    };
    let c = rect.center();
    let mut p = ui.painter();
    if bg.a > 0.0 {
        p.fill(rect, Corner::Capsule, bg);
    }
    if is_next {
        p.icon(c - vec2(2.5, 0.0), 16.0, Icon::ChevronRight, fg);
        p.line(c + vec2(4.5, -5.5), c + vec2(4.5, 5.5), 2.0, fg);
    } else {
        p.line(c + vec2(-4.5, -5.5), c + vec2(-4.5, 5.5), 2.0, fg);
        p.icon(c + vec2(2.5, 0.0), 16.0, Icon::ChevronLeft, fg);
    }
    enabled && r.clicked()
}

fn hud_pill_btn(
    ui: &mut Ui,
    id_key: impl std::hash::Hash,
    rect: Rect,
    icon: Option<Icon>,
    label: &str,
    selected: bool,
    accent: Color,
) -> bool {
    let id = ui.make_id(id_key);
    let r = ui.interact(id, rect, Sense::Click);
    if r.hovered {
        ui.ctx.cursor = Cursor::Pointer;
    }

    let bg = if selected {
        accent
    } else if r.held {
        Color::white(0.26)
    } else if r.hovered {
        Color::white(0.16)
    } else {
        Color::white(0.10)
    };
    let text_lay = ui.layout_text(label, &AppleType::caption_strong());
    let icon_w = if icon.is_some() { 15.0 } else { 0.0 };
    let gap = if icon.is_some() && !label.is_empty() {
        6.0
    } else {
        0.0
    };
    let total_w = icon_w + gap + text_lay.size.x;
    let start_x = rect.center().x - total_w * 0.5;
    let cy = rect.center().y;

    let mut p = ui.painter();
    p.fill(rect, Corner::Capsule, bg);
    if let Some(ic) = icon {
        p.icon(vec2(start_x + icon_w * 0.5, cy), 15.0, ic, Color::WHITE);
    }
    p.text(
        vec2(start_x + icon_w + gap, cy - text_lay.size.y * 0.5),
        &text_lay,
        Color::WHITE,
    );
    r.clicked()
}

pub(super) fn draw_player_hud(
    view: &mut PlayerView,
    ctx: &mut Context,
    bridge: &CoreBridge,
    pal: ApplePalette,
    hud_alpha: f32,
    suppress_skip_pill: bool,
) -> HudAction {
    let mut action = HudAction::default();
    if hud_alpha < 0.02 {
        view.pointer_over_hud = false;
        return action;
    }

    let screen = ctx.screen;
    let now = Instant::now();
    let prev_ep = view.prev_episode();
    let next_ep = view.next_episode();
    let has_session = view.session.is_some();
    let show_episodes_btn = view
        .session
        .as_ref()
        .is_some_and(|s| s.episodes.len() > 1);

    let (
        title_text,
        pos_sec,
        dur_sec,
        buffered_sec,
        paused,
        muted,
        speed_x100,
        in_opening,
        opening_end,
        in_ending,
        ending_end,
        is_offline,
    ) = match &view.player_state {
        PlayerState::Playing {
            title,
            position_sec,
            duration_sec,
            buffered_sec,
            muted,
            speed_x100,
            in_opening,
            opening_end_sec,
            in_ending,
            ending_end_sec,
            is_offline,
            ..
        } => (
            title.to_string(),
            *position_sec,
            *duration_sec,
            *buffered_sec,
            false,
            *muted,
            *speed_x100,
            *in_opening,
            *opening_end_sec,
            *in_ending,
            *ending_end_sec,
            *is_offline,
        ),
        PlayerState::Paused {
            title,
            position_sec,
            duration_sec,
            buffered_sec,
            muted,
            speed_x100,
            in_opening,
            opening_end_sec,
            in_ending,
            ending_end_sec,
            is_offline,
            ..
        } => (
            title.to_string(),
            *position_sec,
            *duration_sec,
            *buffered_sec,
            true,
            *muted,
            *speed_x100,
            *in_opening,
            *opening_end_sec,
            *in_ending,
            *ending_end_sec,
            *is_offline,
        ),
        _ => (
            view.session
                .as_ref()
                .map(|s| format!("{} — Серия {}", s.title, s.episode))
                .unwrap_or_else(|| "Aniwatch Плеер".to_owned()),
            0,
            0,
            0,
            false,
            false,
            100,
            false,
            None,
            false,
            None,
            false,
        ),
    };

    let op_seg = view.opening_skip;
    let ed_seg = view.ending_skip;
    let top_rect = rect(0.0, 0.0, screen.width(), 68.0);
    let bot_rect = rect(0.0, screen.max.y - 104.0, screen.width(), 104.0);
    let skip_rect = (!suppress_skip_pill
        && ((in_opening && opening_end.is_some()) || (in_ending && ending_end.is_some())))
    .then(|| {
        Rect::from_min_size(
            vec2(screen.max.x - 246.0, bot_rect.min.y - 50.0),
            vec2(222.0, 38.0),
        )
    });

    view.pointer_over_hud = view.hud_visible
        && ctx.input.pointer.is_some_and(|p| {
            top_rect.contains(p) || bot_rect.contains(p) || skip_rect.is_some_and(|r| r.contains(p))
        });

    // Top minimal scrim + header
    let top_id = Id::new("player-hud-top");
    let top_layer = ctx.layer(top_id, Order::Bar);
    if view.hud_visible {
        ctx.interact(
            top_id.with("block"),
            top_rect,
            Rect::EVERYTHING,
            top_layer,
            Sense::Hover,
        );
    }
    {
        let mut ui = Ui::new(ctx, top_layer, top_id, top_rect);
        ui.opacity = hud_alpha;
        ui.enabled = view.hud_visible;
        ui.painter().gradient(
            rect(0.0, 0.0, screen.width(), 88.0),
            0.0,
            Color::black(0.72),
            Color::black(0.0),
            vec2(0.0, 1.0),
        );

        let pad_x = 20.0;
        let row_y = 16.0;
        let back_rect = rect(pad_x, row_y, 92.0, 34.0);
        if hud_pill_btn(
            &mut ui,
            "back",
            back_rect,
            Some(Icon::ChevronLeft),
            "Назад",
            false,
            pal.accent,
        ) {
            action.go_back = true;
        }

        let fs_btn_w = 34.0;
        let ep_btn_w = 98.0;
        let party_label = match view.party.as_ref().filter(|p| p.active) {
            Some(p) if view.party_unread_count > 0 => {
                format!("Лобби · {} ({})", p.members.len(), view.party_unread_count)
            }
            Some(p) => format!("Лобби · {}", p.members.len()),
            None => "Лобби".to_owned(),
        };
        let party_btn_w = (ui.layout_text(&party_label, &AppleType::caption_strong()).size.x + 36.0)
            .max(88.0);
        let right_reserve = fs_btn_w
            + 10.0
            + party_btn_w
            + 8.0
            + if show_episodes_btn {
                ep_btn_w + 8.0
            } else {
                0.0
            };
        let op_pill_w = op_seg.map_or(0.0, |_| 132.0);
        let title_x = back_rect.max.x + 14.0;
        let title_max_w =
            (screen.width() - title_x - right_reserve - op_pill_w - pad_x - 16.0).max(80.0);
        let max_chars = ((title_max_w / 9.5) as usize).clamp(16, 72);
        let title_short = truncate_text(&title_text, max_chars);
        let title_lay = ui.layout_text(&title_short, &AppleType::body_strong());
        let title_y = row_y + (34.0 - title_lay.size.y) * 0.5;
        ui.painter()
            .text(vec2(title_x, title_y), &title_lay, Color::WHITE);

        let mut after_title_x = title_x + title_lay.size.x + 12.0;
        if is_offline {
            let status_x = after_title_x.min(screen.width() - right_reserve - 72.0);
            let off_lay = ui.layout_text("Офлайн", &AppleType::caption_strong());
            ui.painter().text(
                vec2(status_x, row_y + (34.0 - off_lay.size.y) * 0.5),
                &off_lay,
                pal.green,
            );
            after_title_x = status_x + off_lay.size.x + 12.0;
        }
        if let Some(op) = op_seg {
            let op_lbl = format!("OP {}–{}", fmt_time(op.start_sec), fmt_time(op.end_sec));
            let op_lay_w =
                (ui.layout_text(&op_lbl, &AppleType::caption_strong()).size.x + 20.0).max(112.0);
            let op_max_x = screen.width() - pad_x - right_reserve - 8.0;
            if after_title_x + op_lay_w < op_max_x {
                let op_rect = rect(after_title_x, row_y + 3.0, op_lay_w, 28.0);
                let op_id = ui.make_id("top-op-jump");
                let r = ui.interact(op_id, op_rect, Sense::Click);
                if r.hovered {
                    ui.ctx.cursor = Cursor::Pointer;
                    tooltip(
                        ui.ctx,
                        op_id,
                        op_rect,
                        &format!("Серия начинается с {} — нажмите для пропуска", fmt_time(op.end_sec)),
                    );
                }
                if hud_pill_btn(&mut ui, "top-op-pill", op_rect, None, &op_lbl, in_opening, pal.gold)
                {
                    bridge.seek_to(op.end_sec);
                    view.reveal_hud();
                }
            }
        }

        let fs_rect = rect(screen.width() - pad_x - fs_btn_w, row_y, fs_btn_w, 34.0);
        if hud_fullscreen_btn(&mut ui, fs_rect, view.fullscreen) {
            action.toggle_fullscreen = true;
        }

        let party_rect = rect(fs_rect.min.x - 8.0 - party_btn_w, row_y, party_btn_w, 34.0);
        let party_active_color = if view.party.as_ref().is_some_and(|p| p.active) {
            pal.green
        } else {
            pal.accent
        };
        if hud_pill_btn(
            &mut ui,
            "watch-party",
            party_rect,
            Some(Icon::User),
            &party_label,
            view.party_drawer_open || view.party.as_ref().is_some_and(|p| p.active),
            party_active_color,
        ) {
            view.party_drawer_open = !view.party_drawer_open;
            if view.party_drawer_open {
                view.party_unread_count = 0;
                view.drawer_open = false;
                view.settings_open = false;
                view.shortcuts_open = false;
            }
            view.reveal_hud();
        }

        if show_episodes_btn {
            let ep_rect = rect(party_rect.min.x - 8.0 - ep_btn_w, row_y, ep_btn_w, 34.0);
            if hud_pill_btn(
                &mut ui,
                "episodes",
                ep_rect,
                Some(Icon::Layers),
                "Серии",
                view.drawer_open,
                pal.accent,
            ) {
                view.drawer_open = !view.drawer_open;
                if view.drawer_open {
                    view.settings_open = false;
                    view.shortcuts_open = false;
                }
                view.reveal_hud();
            }
        }
    }

    // Skip Opening / Ending floating pill with explicit end timecode
    if let Some(sr) = skip_rect {
        let skip_id = Id::new("player-skip-op");
        let skip_layer = ctx.layer(skip_id, Order::Bar);
        let mut ui = Ui::new(ctx, skip_layer, skip_id, sr);
        ui.opacity = hud_alpha;
        ui.enabled = view.hud_visible;
        {
            let mut p = ui.painter();
            p.fill(sr, Corner::Capsule, Color::black(0.72));
            p.stroke(sr, Corner::Capsule, 1.0, Color::white(0.18));
        }
        if in_opening {
            if let Some(end_sec) = opening_end {
                let lbl = format!("Пропустить OP → {}", fmt_time(u32::from(end_sec)));
                if hud_pill_btn(
                    &mut ui,
                    "skip-op",
                    sr,
                    Some(Icon::Forward),
                    &lbl,
                    true,
                    pal.accent,
                ) {
                    bridge.skip_opening(end_sec);
                    view.reveal_hud();
                }
            }
        } else if in_ending {
            if let Some(end_sec) = ending_end {
                let lbl = if let Some(next) = next_ep {
                    if dur_sec > 0 && u32::from(end_sec) + 20 >= dur_sec {
                        format!("Серия {next} →")
                    } else {
                        format!("Пропустить ED → {}", fmt_time(u32::from(end_sec)))
                    }
                } else {
                    format!("Пропустить ED → {}", fmt_time(u32::from(end_sec)))
                };
                if hud_pill_btn(
                    &mut ui,
                    "skip-ed",
                    sr,
                    Some(Icon::Forward),
                    &lbl,
                    true,
                    pal.accent,
                ) {
                    if let Some(next) = next_ep {
                        if dur_sec > 0 && u32::from(end_sec) + 20 >= dur_sec {
                            action.switch_episode = Some(next);
                        } else {
                            bridge.seek_to(u32::from(end_sec));
                        }
                    } else {
                        bridge.seek_to(u32::from(end_sec));
                    }
                    view.reveal_hud();
                }
            }
        }
    }

    // Bottom minimal scrim + scrubber + transport bar
    let bot_id = Id::new("player-hud-bottom");
    let bot_layer = ctx.layer(bot_id, Order::Bar);
    if view.hud_visible {
        ctx.interact(
            bot_id.with("block"),
            bot_rect,
            Rect::EVERYTHING,
            bot_layer,
            Sense::Hover,
        );
    }
    {
        let mut ui = Ui::new(ctx, bot_layer, bot_id, bot_rect);
        ui.opacity = hud_alpha;
        ui.enabled = view.hud_visible;
        ui.painter().gradient(
            rect(0.0, screen.max.y - 128.0, screen.width(), 128.0),
            0.0,
            Color::black(0.0),
            Color::black(0.80),
            vec2(0.0, 1.0),
        );

        let pad_x = 24.0;
        let inner_w = (screen.width() - pad_x * 2.0).max(240.0);

        // 1. Timeline Scrubber
        let scrub_rect = rect(pad_x, bot_rect.min.y + 18.0, inner_w, 24.0);
        let scrub_id = ui.make_id("scrubber");
        let scrub_resp = ui.interact(scrub_id, scrub_rect, Sense::Drag);
        if scrub_resp.hovered || scrub_resp.held {
            ui.ctx.cursor = Cursor::Pointer;
        }
        let track_h = if scrub_resp.hovered || scrub_resp.held {
            6.0
        } else {
            4.0
        };
        let track_rect = Rect::from_center_size(scrub_rect.center(), vec2(inner_w, track_h));

        if let Some(p) = scrub_resp.pointer {
            let frac = ((p.x - track_rect.min.x) / track_rect.width().max(1.0)).clamp(0.0, 1.0);
            if scrub_resp.held {
                view.seek_dragging = true;
                view.seek_pct = frac * 100.0;
                view.reveal_hud();
            } else if scrub_resp.released || scrub_resp.clicked() {
                view.seek_dragging = false;
                view.seek_pct = frac * 100.0;
                if dur_sec > 0 {
                    let target_ms = (frac * dur_sec as f32 * 1000.0).round() as u64;
                    view.seek_lock_until = Some(now + Duration::from_millis(900));
                    view.party_seek_to_ms(target_ms, ui.ctx, bridge);
                }
                view.reveal_hud();
            }
        }
        if view.seek_dragging && !scrub_resp.held && !scrub_resp.released {
            view.seek_dragging = false;
        }

        let played_frac = (view.seek_pct / 100.0).clamp(0.0, 1.0);
        let buf_frac = if dur_sec > 0 {
            (buffered_sec as f32 / dur_sec as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let op_range = if dur_sec > 0 {
            op_seg.map(|op| {
                (
                    (op.start_sec as f32 / dur_sec as f32).clamp(0.0, 1.0),
                    (op.end_sec as f32 / dur_sec as f32).clamp(0.0, 1.0),
                )
            })
        } else {
            None
        };
        let ed_range = if dur_sec > 0 {
            ed_seg.map(|ed| {
                (
                    (ed.start_sec as f32 / dur_sec as f32).clamp(0.0, 1.0),
                    (ed.end_sec as f32 / dur_sec as f32).clamp(0.0, 1.0),
                )
            })
        } else {
            None
        };

        let hover_preview = if scrub_resp.hovered && dur_sec > 0 {
            scrub_resp.pointer.map(|p| {
                let f = ((p.x - track_rect.min.x) / track_rect.width().max(1.0)).clamp(0.0, 1.0);
                let sec = (f * dur_sec as f32).round() as u32;
                let lbl = if let Some(op) = op_seg.filter(|seg| seg.contains(sec)) {
                    format!(
                        "{} · OP {}–{}",
                        fmt_time(sec),
                        fmt_time(op.start_sec),
                        fmt_time(op.end_sec)
                    )
                } else if let Some(ed) = ed_seg.filter(|seg| seg.contains(sec)) {
                    format!(
                        "{} · ED {}–{}",
                        fmt_time(sec),
                        fmt_time(ed.start_sec),
                        fmt_time(ed.end_sec)
                    )
                } else {
                    fmt_time(sec)
                };
                let lay = ui.layout_text(&lbl, &AppleType::fine_print());
                (p.x, lay)
            })
        } else {
            None
        };

        {
            let mut p = ui.painter();
            p.fill(track_rect, Corner::Capsule, Color::white(0.22));
            if buf_frac > 0.005 {
                p.fill(
                    Rect::from_min_size(
                        track_rect.min,
                        vec2((track_rect.width() * buf_frac).max(track_h), track_h),
                    ),
                    Corner::Capsule,
                    Color::white(0.32),
                );
            }
            if let Some((os_f, oe_f)) = op_range {
                let x0 = track_rect.min.x + track_rect.width() * os_f;
                let x1 = track_rect.min.x + track_rect.width() * oe_f;
                if x1 > x0 + 2.0 {
                    p.fill(
                        rect(x0, track_rect.min.y, x1 - x0, track_h),
                        Corner::Capsule,
                        pal.gold.alpha(0.75),
                    );
                }
            }
            if let Some((es_f, ee_f)) = ed_range {
                let x0 = track_rect.min.x + track_rect.width() * es_f;
                let x1 = track_rect.min.x + track_rect.width() * ee_f;
                if x1 > x0 + 2.0 {
                    p.fill(
                        rect(x0, track_rect.min.y, x1 - x0, track_h),
                        Corner::Capsule,
                        pal.green.alpha(0.65),
                    );
                }
            }
            if played_frac > 0.001 {
                p.fill(
                    Rect::from_min_size(
                        track_rect.min,
                        vec2((track_rect.width() * played_frac).max(track_h), track_h),
                    ),
                    Corner::Capsule,
                    pal.accent,
                );
            }
            if scrub_resp.hovered || scrub_resp.held {
                let thumb_x = track_rect.min.x + track_rect.width() * played_frac;
                let thumb = Rect::from_center_size(
                    vec2(thumb_x, track_rect.center().y),
                    Vec2::splat(13.0),
                );
                p.fill(thumb, Corner::Capsule, Color::WHITE);
            }
            if let Some((hx, ref lay)) = hover_preview {
                let pw = lay.size.x + 14.0;
                let tip_x = hx.clamp(track_rect.min.x + pw * 0.5, track_rect.max.x - pw * 0.5);
                let tip_r = Rect::from_center_size(
                    vec2(tip_x, track_rect.min.y - 16.0),
                    vec2(pw, 22.0),
                );
                p.fill(tip_r, Corner::Capsule, Color::black(0.84));
                p.text_centered(tip_r, lay, Color::WHITE, 1.0);
            }
        }

        // 2. Transport Row (left: episode/seek/play/time, right: mute/volume/speed)
        let row_rect = rect(pad_x, scrub_rect.max.y + 8.0, inner_w, 40.0);
        let cy = row_rect.center().y;
        let mut x = row_rect.min.x;

        if has_session {
            let prev_r = Rect::from_center_size(vec2(x + 16.0, cy), Vec2::splat(32.0));
            if hud_step_ep_btn(&mut ui, "prev-ep", prev_r, false, prev_ep.is_some(), "Предыдущая серия")
            {
                action.switch_episode = prev_ep;
                view.reveal_hud();
            }
            x += 36.0;
        }

        let back10_r = Rect::from_center_size(vec2(x + 16.0, cy), Vec2::splat(32.0));
        if hud_icon_btn(&mut ui, "seek-back", back10_r, Icon::Backward, true, "-10 сек") {
            view.party_seek_relative(-10, ui.ctx, bridge);
            view.reveal_hud();
        }
        x += 38.0;

        let play_r = Rect::from_center_size(vec2(x + 18.0, cy), Vec2::splat(36.0));
        {
            let play_id = ui.make_id("play-pause");
            let r = ui.interact(play_id, play_r, Sense::Click);
            if r.hovered {
                ui.ctx.cursor = Cursor::Pointer;
            }
            let bg = if r.held {
                Color::white(0.82)
            } else if r.hovered {
                Color::white(0.95)
            } else {
                Color::WHITE
            };
            let play_icon = if paused { Icon::Play } else { Icon::Pause };
            let mut p = ui.painter();
            p.fill(play_r, Corner::Capsule, bg);
            p.icon(play_r.center(), 17.0, play_icon, pal.void_black);
            if r.clicked() {
                view.party_toggle_pause(ui.ctx, bridge);
                view.reveal_hud();
            }
        }
        x += 42.0;

        let fwd10_r = Rect::from_center_size(vec2(x + 16.0, cy), Vec2::splat(32.0));
        if hud_icon_btn(&mut ui, "seek-fwd", fwd10_r, Icon::Forward, true, "+10 сек") {
            view.party_seek_relative(10, ui.ctx, bridge);
            view.reveal_hud();
        }
        x += 36.0;

        if has_session {
            let next_r = Rect::from_center_size(vec2(x + 16.0, cy), Vec2::splat(32.0));
            if hud_step_ep_btn(&mut ui, "next-ep", next_r, true, next_ep.is_some(), "Следующая серия")
            {
                action.switch_episode = next_ep;
                view.reveal_hud();
            }
            x += 38.0;
        }

        let shown_pos = if view.seek_dragging && dur_sec > 0 {
            ((view.seek_pct / 100.0) * dur_sec as f32).round() as u32
        } else {
            pos_sec
        };
        let time_str = format!("{} / {}", fmt_time(shown_pos), fmt_time(dur_sec));
        let time_lay = ui.layout_text(&time_str, &AppleType::caption());
        ui.painter().text(
            vec2(x + 8.0, cy - time_lay.size.y * 0.5),
            &time_lay,
            Color::white(0.90),
        );
        let skip85_x = x + 16.0 + time_lay.size.x;
        let skip85_r = Rect::from_center_size(vec2(skip85_x + 28.0, cy), vec2(56.0, 26.0));
        if skip85_r.max.x < row_rect.max.x - 360.0
            && hud_pill_btn(&mut ui, "skip-85", skip85_r, None, "+85 с", false, pal.accent)
        {
            view.party_seek_relative(85, ui.ctx, bridge);
            view.reveal_hud();
        }

        // Right-aligned group: Mute + Volume bar + Upscale + Speed + Hotkeys + Settings
        let gear_r = Rect::from_center_size(vec2(row_rect.max.x - 16.0, cy), Vec2::splat(32.0));
        if hud_icon_btn(&mut ui, "settings-gear", gear_r, Icon::Gear, true, "Настройки плеера") {
            view.settings_open = !view.settings_open;
            if view.settings_open {
                view.drawer_open = false;
                view.shortcuts_open = false;
            }
            view.reveal_hud();
        }
        if view.settings_open {
            ui.painter()
                .stroke(gear_r, Corner::Capsule, 1.5, pal.accent);
        }

        let help_r = Rect::from_center_size(vec2(gear_r.min.x - 20.0, cy), Vec2::splat(32.0));
        if hud_icon_btn(&mut ui, "shortcuts-help", help_r, Icon::Keyboard, true, "Горячие клавиши (?)") {
            view.shortcuts_open = !view.shortcuts_open;
            if view.shortcuts_open {
                view.settings_open = false;
                view.drawer_open = false;
            }
            view.reveal_hud();
        }

        let spd_label = fmt_speed(speed_x100);
        let spd_w = (ui.layout_text(&spd_label, &AppleType::caption_strong()).size.x + 20.0).max(44.0);
        let spd_r = Rect::from_center_size(
            vec2(help_r.min.x - 8.0 - spd_w * 0.5, cy),
            vec2(spd_w, 28.0),
        );
        if hud_pill_btn(&mut ui, "speed", spd_r, None, &spd_label, false, pal.accent) {
            view.cycle_speed(speed_x100, ui.ctx, bridge);
            view.reveal_hud();
        }

        let active_upscale = effective_upscale_mode(view.preferred_upscale);
        let up_label = upscale_mode_label(active_upscale);
        let up_w = (ui.layout_text(up_label, &AppleType::caption_strong()).size.x + 20.0).max(56.0);
        let up_r = Rect::from_center_size(
            vec2(spd_r.min.x - 8.0 - up_w * 0.5, cy),
            vec2(up_w, 28.0),
        );
        if hud_pill_btn(
            &mut ui,
            "upscale",
            up_r,
            None,
            up_label,
            active_upscale != PlayerUpscaleMode::Off,
            pal.accent,
        ) {
            view.cycle_upscale(bridge);
            view.reveal_hud();
        }

        let vol_w = 76.0;
        let vol_hit = Rect::from_center_size(
            vec2(up_r.min.x - 14.0 - vol_w * 0.5, cy),
            vec2(vol_w, 24.0),
        );
        let vol_id = ui.make_id("vol-bar");
        let vol_resp = ui.interact(vol_id, vol_hit, Sense::Drag);
        if vol_resp.hovered || vol_resp.held {
            ui.ctx.cursor = Cursor::Pointer;
        }
        view.volume_dragging = vol_resp.held;
        if let Some(p) = vol_resp.pointer {
            if vol_resp.held || vol_resp.clicked() {
                let frac = ((p.x - vol_hit.min.x) / vol_hit.width().max(1.0)).clamp(0.0, 1.0);
                let new_vol = (frac * 100.0).round() as u8;
                view.volume_pct = f32::from(new_vol);
                view.volume_lock_until = Some(now + Duration::from_millis(500));
                if new_vol != view.last_sent_volume {
                    view.last_sent_volume = new_vol;
                    bridge.set_volume(new_vol);
                }
                view.reveal_hud();
            }
        }
        let vol_frac = if muted {
            0.0
        } else {
            (view.volume_pct / 100.0).clamp(0.0, 1.0)
        };
        let vol_track = Rect::from_center_size(vol_hit.center(), vec2(vol_w, 4.0));
        {
            let mut p = ui.painter();
            p.fill(vol_track, Corner::Capsule, Color::white(0.22));
            if vol_frac > 0.01 {
                p.fill(
                    Rect::from_min_size(
                        vol_track.min,
                        vec2((vol_track.width() * vol_frac).max(4.0), 4.0),
                    ),
                    Corner::Capsule,
                    Color::WHITE,
                );
            }
            if vol_resp.hovered || vol_resp.held {
                let vx = vol_track.min.x + vol_track.width() * vol_frac;
                p.fill(
                    Rect::from_center_size(vec2(vx, cy), Vec2::splat(10.0)),
                    Corner::Capsule,
                    Color::WHITE,
                );
            }
        }

        let mute_r = Rect::from_center_size(vec2(vol_hit.min.x - 20.0, cy), Vec2::splat(32.0));
        if hud_icon_btn(&mut ui, "mute", mute_r, Icon::Volume, true, "Звук") {
            bridge.toggle_mute();
            view.reveal_hud();
        }
        if muted || view.volume_pct < 1.0 {
            let mut p = ui.painter();
            p.line(
                mute_r.center() + vec2(-6.0, 6.0),
                mute_r.center() + vec2(6.0, -6.0),
                2.0,
                pal.red,
            );
        }
    }

    action
}

pub(super) fn draw_ed_auto_next_pill(
    view: &mut PlayerView,
    ctx: &mut Context,
    pal: ApplePalette,
    hud_alpha: f32,
    next_ep: u16,
    secs_left: u64,
    running: bool,
) -> (bool, bool) {
    let screen = ctx.screen;
    let hidden_y = screen.max.y - 70.0;
    let shown_y = screen.max.y - 158.0;
    let pill_y = hidden_y + (shown_y - hidden_y) * hud_alpha.clamp(0.0, 1.0);
    let next_lbl = if running {
        format!("Серия {next_ep} ({secs_left} с)")
    } else {
        format!("Серия {next_ep} (пауза · {secs_left} с)")
    };

    let pill_id = Id::new("player-ed-auto-next");
    let pill_layer = ctx.layer(pill_id, Order::Bar);
    let mut ui = Ui::new(ctx, pill_layer, pill_id, screen);
    ui.opacity = 1.0;
    ui.enabled = true;

    let next_w = (ui.layout_text(&next_lbl, &AppleType::caption_strong()).size.x + 42.0).max(150.0);
    let cancel_w = (ui.layout_text("Отмена", &AppleType::caption_strong()).size.x + 28.0).max(74.0);
    let total_w = 6.0 + next_w + 6.0 + cancel_w + 6.0;
    let pill_rect = Rect::from_min_size(
        vec2(screen.max.x - 24.0 - total_w, pill_y),
        vec2(total_w, 42.0),
    );
    if view.hud_visible && ui.ctx.input.pointer.is_some_and(|p| pill_rect.contains(p)) {
        view.pointer_over_hud = true;
    }

    {
        let mut p = ui.painter();
        p.fill(pill_rect, Corner::Capsule, Color::black(0.76));
        p.stroke(pill_rect, Corner::Capsule, 1.0, Color::white(0.18));
    }

    let next_rect = rect(pill_rect.min.x + 6.0, pill_rect.min.y + 5.0, next_w, 32.0);
    let cancel_rect = rect(next_rect.max.x + 6.0, pill_rect.min.y + 5.0, cancel_w, 32.0);
    let switch_now = hud_pill_btn(
        &mut ui,
        "ed-next-now",
        next_rect,
        Some(Icon::Forward),
        &next_lbl,
        true,
        pal.accent,
    );
    let cancel_now = hud_pill_btn(
        &mut ui,
        "ed-next-cancel",
        cancel_rect,
        None,
        "Отмена",
        false,
        pal.accent,
    );
    (switch_now, cancel_now)
}

fn hud_fullscreen_btn(ui: &mut Ui, rect: Rect, is_fullscreen: bool) -> bool {
    let id = ui.make_id("fullscreen");
    let r = ui.interact(id, rect, Sense::Click);
    if r.hovered {
        ui.ctx.cursor = Cursor::Pointer;
        let tip = if is_fullscreen {
            "Выйти из полного экрана (F)"
        } else {
            "Полный экран (F)"
        };
        tooltip(ui.ctx, id, rect, tip);
    }
    let bg = if r.held {
        Color::white(0.26)
    } else if r.hovered {
        Color::white(0.16)
    } else {
        Color::white(0.10)
    };
    let c = rect.center();
    let d = 5.5_f32;
    let arm = 3.2_f32;
    let fg = Color::WHITE;
    let mut p = ui.painter();
    p.fill(rect, Corner::Capsule, bg);
    if is_fullscreen {
        // Inward corners (collapse)
        p.line(c + vec2(-d, -d + arm), c + vec2(-d + arm, -d + arm), 1.6, fg);
        p.line(c + vec2(-d + arm, -d), c + vec2(-d + arm, -d + arm), 1.6, fg);
        p.line(c + vec2(d, -d + arm), c + vec2(d - arm, -d + arm), 1.6, fg);
        p.line(c + vec2(d - arm, -d), c + vec2(d - arm, -d + arm), 1.6, fg);
        p.line(c + vec2(-d, d - arm), c + vec2(-d + arm, d - arm), 1.6, fg);
        p.line(c + vec2(-d + arm, d), c + vec2(-d + arm, d - arm), 1.6, fg);
        p.line(c + vec2(d, d - arm), c + vec2(d - arm, d - arm), 1.6, fg);
        p.line(c + vec2(d - arm, d), c + vec2(d - arm, d - arm), 1.6, fg);
    } else {
        // Outward corners (expand)
        p.line(c + vec2(-d, -d), c + vec2(-d + arm, -d), 1.6, fg);
        p.line(c + vec2(-d, -d), c + vec2(-d, -d + arm), 1.6, fg);
        p.line(c + vec2(d, -d), c + vec2(d - arm, -d), 1.6, fg);
        p.line(c + vec2(d, -d), c + vec2(d, -d + arm), 1.6, fg);
        p.line(c + vec2(-d, d), c + vec2(-d + arm, d), 1.6, fg);
        p.line(c + vec2(-d, d), c + vec2(-d, d - arm), 1.6, fg);
        p.line(c + vec2(d, d), c + vec2(d - arm, d), 1.6, fg);
        p.line(c + vec2(d, d), c + vec2(d, d - arm), 1.6, fg);
    }
    r.clicked()
}

#[cfg(test)]
mod tests {
    use super::{fmt_speed, fmt_time};

    #[test]
    fn formats_time_and_speed_cleanly() {
        assert_eq!(fmt_time(0), "00:00");
        assert_eq!(fmt_time(75), "01:15");
        assert_eq!(fmt_time(3661), "1:01:01");
        assert_eq!(fmt_speed(100), "1×");
        assert_eq!(fmt_speed(125), "1.25×");
        assert_eq!(fmt_speed(200), "2×");
    }
}