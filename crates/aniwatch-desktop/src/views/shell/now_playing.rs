use rust_glass::prelude::*;

use crate::player::PlayerState;
use crate::runtime::CoreBridge;
use crate::theme::{ApplePalette, AppleType, truncate_text};

pub enum NowPlayingAction {
    None,
    OpenPlayer,
    TogglePause,
}

pub(super) fn draw_now_playing_capsule(
    state: &PlayerState,
    ctx: &mut Context,
    bridge: &CoreBridge,
    pal: ApplePalette,
    center: Vec2,
) -> NowPlayingAction {
    let (title, pos_sec, dur_sec, paused, launching) = match state {
        PlayerState::Launching => ("Запуск плеера…", 0, 0, false, true),
        PlayerState::Playing {
            title,
            position_sec,
            duration_sec,
            ..
        } => (title.as_str(), *position_sec, *duration_sec, false, false),
        PlayerState::Paused {
            title,
            position_sec,
            duration_sec,
            ..
        } => (title.as_str(), *position_sec, *duration_sec, true, false),
        PlayerState::Idle | PlayerState::Finished { .. } | PlayerState::Error(_) => {
            return NowPlayingAction::None;
        }
    };

    let mut action = NowPlayingAction::None;
    let bar_rect = Rect::from_center_size(center, vec2(440.0, 52.0));
    let label = truncate_text(title, 34);
    let time_s = if dur_sec > 0 {
        format!(
            "{:02}:{:02} / {:02}:{:02}",
            pos_sec / 60,
            pos_sec % 60,
            dur_sec / 60,
            dur_sec % 60
        )
    } else {
        String::new()
    };

    Panel::new("now-playing-capsule", bar_rect)
        .corner(Corner::Capsule)
        .material(Material::REGULAR)
        .adaptive()
        .padding(8.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.spacing = 10.0;
                if launching {
                    ui.spinner();
                } else {
                    let icon = if paused { Icon::Play } else { Icon::Pause };
                    if ui.add(Button::icon_only(icon).small().prominent()).clicked() {
                        action = NowPlayingAction::TogglePause;
                    }
                }

                let open_w = (ui.available_width() - 44.0).max(120.0);
                let open_rect = ui.allocate(vec2(open_w, 34.0));
                let resp = ui.interact(Id::new("now-playing-open"), open_rect, Sense::Click);
                if resp.clicked() {
                    action = NowPlayingAction::OpenPlayer;
                }

                let title_l = ui.layout_text(&label, &AppleType::caption_strong());
                let time_l = if time_s.is_empty() {
                    None
                } else {
                    Some(ui.layout_text(&time_s, &AppleType::fine_print()))
                };

                let text_col = ui.surface.text_color();
                let muted_col = text_col.alpha(0.70);
                let fill_col = ui.surface.fill_color();

                {
                    let mut p = ui.painter();
                    p.text(vec2(open_rect.min.x, open_rect.min.y + 3.0), &title_l, text_col);
                    if let Some(ref tl) = time_l {
                        p.text(
                            vec2(open_rect.max.x - tl.size.x, open_rect.min.y + 4.0),
                            tl,
                            muted_col,
                        );
                    }
                    if dur_sec > 0 {
                        let frac = (pos_sec as f32 / dur_sec as f32).clamp(0.0, 1.0);
                        let track = Rect::from_min_size(
                            vec2(open_rect.min.x, open_rect.max.y - 6.0),
                            vec2(open_rect.width(), 3.0),
                        );
                        p.fill(track, Corner::Capsule, fill_col);
                        p.fill(
                            Rect::from_min_size(track.min, vec2((track.width() * frac).max(3.0), 3.0)),
                            Corner::Capsule,
                            pal.accent,
                        );
                    }
                }

                if ui.add(Button::icon_only(Icon::Close).small().plain()).clicked() {
                    bridge.stop_player();
                }
            });
        });

    action
}
