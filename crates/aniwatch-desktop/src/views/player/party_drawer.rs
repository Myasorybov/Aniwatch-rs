use aniwatch_core::CoreCommand;
use aniwatch_types::{
    CreateWatchPartyRequest, JoinWatchPartyRequest, MagicLink, PartyConnectionPath,
    PartyConnectionState, PartyControlMode, PartyMediaTarget, PartyRole, WatchPartySnapshot,
};
use rust_glass::input::Key;
use rust_glass::prelude::*;
use smol_str::SmolStr;

use crate::runtime::CoreBridge;
use crate::theme::{ApplePalette, AppleType, SPACE_SM, SPACE_XS, truncate_text};

use super::PlayerView;

fn default_media_target(view: &PlayerView) -> Option<PartyMediaTarget> {
    let s = view.session.as_ref()?;
    if s.is_theme {
        return None;
    }
    Some(PartyMediaTarget {
        media_id: s.media_id,
        mal_id: s.mal_id,
        title: s.title.clone(),
        episode: s.episode,
        source: s.source,
        translation_id: s.translation_id.clone(),
        translation_name: s.translation_name.clone(),
    })
}

fn path_badge(state: PartyConnectionState, path: PartyConnectionPath) -> (&'static str, bool) {
    match state {
        PartyConnectionState::Idle => ("Не активно", false),
        PartyConnectionState::Starting => ("Запуск…", false),
        PartyConnectionState::Connecting => ("Подключение…", false),
        PartyConnectionState::Reconnecting => ("Переподключение…", false),
        PartyConnectionState::Error => ("Ошибка", false),
        PartyConnectionState::Connected => match path {
            PartyConnectionPath::Direct => ("P2P", true),
            PartyConnectionPath::Relay => ("Релей", true),
            PartyConnectionPath::Local => ("Локально", true),
            PartyConnectionPath::Unknown => ("В сети", true),
        },
    }
}

fn fmt_hh_mm(timestamp_ms: u64) -> String {
    let secs = (timestamp_ms / 1000) % 86_400;
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    format!("{h:02}:{m:02}")
}

fn draw_inactive_lobby(
    view: &mut PlayerView,
    ui: &mut Ui,
    ctx_toast: &mut Option<(Icon, String)>,
    bridge: &CoreBridge,
    pal: ApplePalette,
) {
    let fg = ui.surface.text_color();
    let full_w = ui.available_width();

    ui.styled_text("Ваш ник", AppleType::caption_strong(), pal.ink_muted);
    ui.space(4.0);
    ui.add(
        TextEdit::new(&mut view.party_nick_input)
            .hint("Зритель")
            .width(full_w),
    );
    ui.space(SPACE_SM);

    ui.horizontal(|ui| {
        ui.styled_text("Только хост управляет", AppleType::caption(), fg);
        ui.horizontal_right(|ui| {
            ui.add(Toggle::new(&mut view.party_host_only_draft));
        });
    });
    ui.space(SPACE_SM);

    if ui
        .add(
            Button::new("Создать лобби")
                .icon(Icon::User)
                .prominent()
                .width(full_w),
        )
        .clicked()
    {
        let nick = view.party_nick_input.trim();
        let nickname = if nick.is_empty() {
            SmolStr::new_static("Хост")
        } else {
            SmolStr::from(nick)
        };
        let control_mode = if view.party_host_only_draft {
            PartyControlMode::HostOnly
        } else {
            PartyControlMode::Everyone
        };
        let (pos_ms, playing, speed_x100) = view.current_playback_tuple();
        let req = CreateWatchPartyRequest {
            nickname,
            control_mode,
            initial_media: default_media_target(view),
            initial_pos_ms: pos_ms,
            initial_playing: playing,
            speed_x100,
        };
        bridge.dispatch(CoreCommand::CreateWatchParty(Box::new(req)));
        *ctx_toast = Some((Icon::Wifi, "Создаём лобби…".to_owned()));
    }

    ui.space(SPACE_SM);
    ui.separator();
    ui.space(SPACE_SM);

    ui.styled_text(
        "Присоединиться по ссылке",
        AppleType::caption_strong(),
        pal.ink_muted,
    );
    ui.space(4.0);
    ui.add(
        TextEdit::new(&mut view.party_join_input)
            .hint("aniwatch://party?p=... или https://...")
            .width(full_w),
    );
    ui.space(SPACE_XS);
    if ui
        .add(Button::new("Войти").icon(Icon::Link).width(full_w))
        .clicked()
    {
        let raw = view.party_join_input.trim();
        match aniwatch_core::parse_magic_link(raw) {
            Ok(MagicLink::WatchParty(invite)) => {
                let nick = view.party_nick_input.trim();
                let nickname = if nick.is_empty() {
                    SmolStr::new_static("Гость")
                } else {
                    SmolStr::from(nick)
                };
                bridge.dispatch(CoreCommand::JoinWatchParty(Box::new(
                    JoinWatchPartyRequest { invite, nickname },
                )));
                view.party_join_input.clear();
                *ctx_toast = Some((Icon::Wifi, "Подключение к лобби…".to_owned()));
            }
            Ok(_) => {
                *ctx_toast = Some((
                    Icon::Warning,
                    "Это не ссылка-приглашение в лобби".to_owned(),
                ));
            }
            Err(err) => {
                *ctx_toast = Some((Icon::Warning, format!("Неверная ссылка: {err}")));
            }
        }
    }
}

fn draw_active_lobby(
    view: &mut PlayerView,
    snap: &WatchPartySnapshot,
    ui: &mut Ui,
    ctx_toast: &mut Option<(Icon, String)>,
    bridge: &CoreBridge,
    pal: ApplePalette,
) {
    let fg = ui.surface.text_color();
    let full_w = ui.available_width();
    let (badge_lbl, ok) = path_badge(snap.state, snap.path);
    let badge_color = if ok { pal.green } else { pal.gold };

    ui.horizontal(|ui| {
        ui.styled_text(badge_lbl, AppleType::caption_strong(), badge_color);
        ui.horizontal_right(|ui| {
            let count_txt = format!("Участники: {}", snap.members.len());
            ui.styled_text(&count_txt, AppleType::caption(), pal.ink_muted);
        });
    });
    ui.space(SPACE_XS);

    if let Some(ref err) = snap.last_error {
        ui.styled_text(err.as_str(), AppleType::fine_print(), pal.red);
        ui.space(SPACE_XS);
    }

    if let Some(ref url) = snap.invite_url {
        if ui
            .add(
                Button::new("Скопировать ссылку")
                    .icon(Icon::Copy)
                    .small()
                    .width(full_w),
            )
            .clicked()
        {
            ui.ctx.copy_text(url.to_string());
            *ctx_toast = Some((Icon::Check, "Ссылка на лобби скопирована".to_owned()));
        }
        ui.space(SPACE_XS);
    }

    if snap.role == PartyRole::Host {
        let mut host_only = snap.control_mode == PartyControlMode::HostOnly;
        let prev = host_only;
        ui.horizontal(|ui| {
            ui.styled_text("Только хост управляет", AppleType::caption(), fg);
            ui.horizontal_right(|ui| {
                ui.add(Toggle::new(&mut host_only));
            });
        });
        if host_only != prev {
            let next_mode = if host_only {
                PartyControlMode::HostOnly
            } else {
                PartyControlMode::Everyone
            };
            bridge.dispatch(CoreCommand::SetWatchPartyControlMode(next_mode));
        }
        ui.space(SPACE_XS);
    }

    // Members compact list
    ScrollArea::new()
        .id("player-party-members")
        .show(ui, |ui| {
            for member in snap.members.iter().take(6) {
                let role_tag = if member.role == PartyRole::Host {
                    " · Хост"
                } else {
                    ""
                };
                let rtt_tag = member
                    .rtt_ms
                    .map_or_else(String::new, |ms| format!(" · {ms} мс"));
                let buf_tag = if member.buffering {
                    " · буфер…"
                } else {
                    ""
                };
                let label = format!(
                    "{}{role_tag}{rtt_tag}{buf_tag}",
                    truncate_text(member.nickname.as_str(), 16)
                );
                let color = if member.buffering {
                    pal.gold
                } else if member.role == PartyRole::Host {
                    pal.accent
                } else {
                    fg
                };
                ui.styled_text(&label, AppleType::fine_print(), color);
            }
        });

    ui.space(SPACE_XS);
    ui.separator();
    ui.space(SPACE_XS);

    // Chat history
    let chat_h = (ui.available().height() - 104.0).max(120.0);
    let chat_rect = Rect::from_min_size(ui.cursor, vec2(full_w, chat_h));
    ui.in_rect("player-party-chat-box", chat_rect, |ui| {
        ScrollArea::new()
            .id("player-party-chat")
            .show(ui, |ui| {
                if snap.messages.is_empty() {
                    ui.styled_text(
                        "Сообщений пока нет",
                        AppleType::caption(),
                        pal.ink_muted,
                    );
                } else {
                    for msg in snap.messages.iter() {
                        if msg.system {
                            ui.styled_text(
                                msg.text.as_str(),
                                AppleType::fine_print(),
                                pal.ink_muted,
                            );
                        } else {
                            let header = format!(
                                "{} · {}",
                                msg.sender_name,
                                fmt_hh_mm(msg.timestamp_ms)
                            );
                            ui.styled_text(&header, AppleType::fine_print(), pal.accent);
                            ui.styled_text(msg.text.as_str(), AppleType::caption(), fg);
                        }
                        ui.space(4.0);
                    }
                }
            });
    });

    ui.space(chat_h + SPACE_XS);

    let mut send_now = false;
    ui.horizontal(|ui| {
        ui.spacing = 6.0;
        let input_w = (full_w - 42.0).max(120.0);
        ui.add(
            TextEdit::new(&mut view.party_chat_input)
                .hint("Сообщение…")
                .width(input_w),
        );
        if ui
            .add(Button::icon_only(Icon::ChevronRight).small().prominent())
            .clicked()
        {
            send_now = true;
        }
    });
    if ui.ctx.input.take_key(Key::Enter) && !view.party_chat_input.trim().is_empty() {
        send_now = true;
    }
    if send_now {
        let txt = view.party_chat_input.trim().to_owned();
        if !txt.is_empty() {
            bridge.dispatch(CoreCommand::SendWatchPartyChat(txt.into_boxed_str()));
            view.party_chat_input.clear();
        }
    }

    ui.space(SPACE_XS);
    let leave_label = if snap.role == PartyRole::Host {
        "Закрыть лобби"
    } else {
        "Выйти из лобби"
    };
    if ui
        .add(Button::new(leave_label).small().width(full_w))
        .clicked()
    {
        bridge.dispatch(CoreCommand::LeaveWatchParty);
    }
}

pub(super) fn draw_party_drawer(
    view: &mut PlayerView,
    ctx: &mut Context,
    bridge: &CoreBridge,
    pal: ApplePalette,
) -> Rect {
    let screen = ctx.screen;
    let drawer_rect = rect(
        screen.max.x - 356.0,
        74.0,
        336.0,
        (screen.height() - 190.0).max(320.0),
    );
    let mut pending_toast: Option<(Icon, String)> = None;
    let active_snap = view.party.clone().filter(|s| s.active);

    Panel::new("player-party-drawer", drawer_rect)
        .corner(20.0)
        .material(Material::THICK)
        .padding(14.0)
        .show(ctx, |ui| {
            let fg = ui.surface.text_color();
            ui.horizontal(|ui| {
                ui.styled_text("Совместный просмотр", AppleType::body_strong(), fg);
                ui.horizontal_right(|ui| {
                    if ui
                        .add(Button::icon_only(Icon::Close).small().plain())
                        .clicked()
                    {
                        view.party_drawer_open = false;
                    }
                });
            });
            ui.space(SPACE_SM);

            if let Some(ref snap) = active_snap {
                draw_active_lobby(view, snap, ui, &mut pending_toast, bridge, pal);
            } else {
                draw_inactive_lobby(view, ui, &mut pending_toast, bridge, pal);
            }
        });

    if let Some((icon, msg)) = pending_toast {
        ctx.toast(Some(icon), msg);
    }

    drawer_rect
}
