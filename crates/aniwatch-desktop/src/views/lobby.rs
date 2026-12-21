use aniwatch_core::CoreCommand;
use aniwatch_types::{
    CreateWatchPartyRequest, JoinWatchPartyRequest, MagicLink, PartyConnectionPath,
    PartyConnectionState, PartyControlMode, PartyMediaTarget, PartyRole, WatchPartySnapshot,
};
use rust_glass::input::Key;
use rust_glass::prelude::*;
use smol_str::SmolStr;

use crate::runtime::CoreBridge;
use crate::theme::{
    ApplePalette, AppleType, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS, truncate_text,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LobbyAction {
    None,
    OpenCatalog,
    OpenLibrary,
    OpenPlayer,
    OpenPartyMedia(PartyMediaTarget),
}

pub struct LobbyView {
    party: Option<WatchPartySnapshot>,
    nick_input: String,
    join_input: String,
    chat_input: String,
    host_only_draft: bool,
    unread_count: u32,
    last_seen_msg_id: u64,
}

impl LobbyView {
    #[must_use]
    pub fn new(bridge: &CoreBridge) -> Self {
        let initial_nick = bridge
            .core()
            .auth_status()
            .ok()
            .and_then(|s| s.anilist.or(s.shikimori))
            .map(|p| p.username.to_string())
            .unwrap_or_default();
        Self {
            party: None,
            nick_input: initial_nick,
            join_input: String::new(),
            chat_input: String::new(),
            host_only_draft: false,
            unread_count: 0,
            last_seen_msg_id: 0,
        }
    }

    pub fn apply_party_snapshot(&mut self, snap: WatchPartySnapshot, on_lobby_tab: bool) {
        if !snap.active {
            self.unread_count = 0;
            self.last_seen_msg_id = 0;
        } else {
            let max_id = snap.messages.last().map_or(0, |m| m.id);
            if on_lobby_tab {
                self.unread_count = 0;
                self.last_seen_msg_id = max_id;
            } else if max_id > self.last_seen_msg_id {
                let new_msgs = snap
                    .messages
                    .iter()
                    .filter(|m| m.id > self.last_seen_msg_id && !m.system)
                    .count() as u32;
                self.unread_count = self.unread_count.saturating_add(new_msgs);
                self.last_seen_msg_id = max_id;
            }
        }
        self.party = Some(snap);
    }

    pub fn clear_unread(&mut self) {
        self.unread_count = 0;
        if let Some(ref snap) = self.party {
            self.last_seen_msg_id = snap.messages.last().map_or(0, |m| m.id);
        }
    }

    #[must_use]
    pub fn active_member_count(&self) -> Option<usize> {
        self.party
            .as_ref()
            .filter(|p| p.active)
            .map(|p| p.members.len())
    }

    #[must_use]
    pub const fn unread_count(&self) -> u32 {
        self.unread_count
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        bridge: &CoreBridge,
        pal: ApplePalette,
    ) -> LobbyAction {
        self.clear_unread();
        let mut action = LobbyAction::None;
        let mut pending_toast: Option<(Icon, String)> = None;

        let active_snap = self.party.clone().filter(|p| p.active);

        ScrollArea::new().id("lobby-page-scroll").show(ui, |ui| {
            let full_w = ui.available_width();
            let content_w = full_w.min(1040.0);
            let pad_x = ((full_w - content_w) * 0.5).max(24.0);
            ui.padded(vec2(pad_x, 22.0), |ui| {
                if let Some(ref snap) = active_snap {
                    self.draw_active(ui, snap, bridge, pal, &mut action, &mut pending_toast);
                } else {
                    self.draw_inactive(ui, bridge, pal, &mut pending_toast);
                }
            });
        });

        if let Some((icon, msg)) = pending_toast {
            ui.ctx.toast(Some(icon), msg);
        }

        action
    }

    fn draw_inactive(
        &mut self,
        ui: &mut Ui,
        bridge: &CoreBridge,
        pal: ApplePalette,
        toast: &mut Option<(Icon, String)>,
    ) {
        ui.styled_text("Лобби", AppleType::display_lg(), pal.ink);
        ui.space(6.0);
        ui.styled_text(
            "Смотрите аниме вместе с полной синхронизацией и чатом — без своего сервера (P2P через iroh)",
            AppleType::body(),
            pal.ink_secondary,
        );
        ui.space(SPACE_LG);

        let avail_w = ui.available_width();
        let wide = avail_w >= 760.0;
        let gap = 18.0;
        let card_w = if wide {
            ((avail_w - gap) * 0.5).max(300.0)
        } else {
            avail_w
        };

        if wide {
            ui.horizontal(|ui| {
                ui.spacing = gap;
                let left_rect = Rect::from_min_size(ui.cursor, vec2(card_w, 290.0));
                ui.in_rect("lobby-create-col", left_rect, |ui| {
                    self.draw_create_card(ui, bridge, pal, toast);
                });
                let right_rect =
                    Rect::from_min_size(ui.cursor + vec2(card_w + gap, 0.0), vec2(card_w, 290.0));
                ui.in_rect("lobby-join-col", right_rect, |ui| {
                    self.draw_join_card(ui, bridge, pal, toast);
                });
            });
            ui.space(290.0 + SPACE_MD);
        } else {
            self.draw_create_card(ui, bridge, pal, toast);
            ui.space(SPACE_MD);
            self.draw_join_card(ui, bridge, pal, toast);
        }
    }

    fn draw_create_card(
        &mut self,
        ui: &mut Ui,
        bridge: &CoreBridge,
        pal: ApplePalette,
        toast: &mut Option<(Icon, String)>,
    ) {
        ui.card(|ui| {
            ui.padded(vec2(20.0, 18.0), |ui| {
                let w = ui.available_width();
                ui.styled_text("Создать лобби", AppleType::tagline(), pal.ink);
                ui.space(SPACE_XS);
                ui.styled_text(
                    "Создайте комнату, отправьте ссылку другу, а затем просто выберите любое аниме — оно автоматически откроется у всех участников.",
                    AppleType::caption(),
                    pal.ink_secondary,
                );
                ui.space(SPACE_MD);
                ui.styled_text("Ваш ник", AppleType::caption_strong(), pal.ink_muted);
                ui.space(4.0);
                ui.add(
                    TextEdit::new(&mut self.nick_input)
                        .hint("Зритель")
                        .width(w),
                );
                ui.space(SPACE_SM);
                ui.horizontal(|ui| {
                    ui.styled_text(
                        "Только хост управляет воспроизведением",
                        AppleType::caption(),
                        pal.ink,
                    );
                    ui.horizontal_right(|ui| {
                        ui.add(Toggle::new(&mut self.host_only_draft));
                    });
                });
                ui.space(SPACE_MD);
                if ui
                    .add(
                        Button::new("Создать лобби")
                            .icon(Icon::User)
                            .prominent()
                            .width(w),
                    )
                    .clicked()
                {
                    let nick = self.nick_input.trim();
                    let nickname = if nick.is_empty() {
                        SmolStr::new_static("Хост")
                    } else {
                        SmolStr::from(nick)
                    };
                    let control_mode = if self.host_only_draft {
                        PartyControlMode::HostOnly
                    } else {
                        PartyControlMode::Everyone
                    };
                    let req = CreateWatchPartyRequest {
                        nickname,
                        control_mode,
                        initial_media: None,
                        initial_pos_ms: 0,
                        initial_playing: false,
                        speed_x100: 100,
                    };
                    bridge.dispatch(CoreCommand::CreateWatchParty(Box::new(req)));
                    *toast = Some((Icon::Wifi, "Создаём лобби…".to_owned()));
                }
            });
        });
    }

    fn draw_join_card(
        &mut self,
        ui: &mut Ui,
        bridge: &CoreBridge,
        pal: ApplePalette,
        toast: &mut Option<(Icon, String)>,
    ) {
        ui.card(|ui| {
            ui.padded(vec2(20.0, 18.0), |ui| {
                let w = ui.available_width();
                ui.styled_text("Присоединиться по ссылке", AppleType::tagline(), pal.ink);
                ui.space(SPACE_XS);
                ui.styled_text(
                    "Вставьте ссылку-приглашение от друга (aniwatch://party?p=... или https://…). Лобби и плеер откроются автоматически.",
                    AppleType::caption(),
                    pal.ink_secondary,
                );
                ui.space(SPACE_MD);
                ui.styled_text("Ссылка-приглашение", AppleType::caption_strong(), pal.ink_muted);
                ui.space(4.0);
                let resp = ui.add(
                    TextEdit::new(&mut self.join_input)
                        .hint("https://myasorybov.github.io/Aniwatch-rs/open/?p=…")
                        .width(w),
                );
                let enter =
                    ui.ctx.shows_focus(resp.id) && ui.ctx.input.take_key(Key::Enter);
                ui.space(SPACE_MD);
                if enter
                    || ui
                        .add(Button::new("Подключиться").icon(Icon::Link).width(w))
                        .clicked()
                {
                    let raw = self.join_input.trim();
                    match aniwatch_core::parse_magic_link(raw) {
                        Ok(MagicLink::WatchParty(invite)) => {
                            let nick = self.nick_input.trim();
                            let nickname = if nick.is_empty() {
                                SmolStr::new_static("Гость")
                            } else {
                                SmolStr::from(nick)
                            };
                            bridge.dispatch(CoreCommand::JoinWatchParty(Box::new(
                                JoinWatchPartyRequest { invite, nickname },
                            )));
                            self.join_input.clear();
                            *toast = Some((Icon::Wifi, "Подключение к лобби…".to_owned()));
                        }
                        Ok(_) => {
                            *toast = Some((
                                Icon::Warning,
                                "Это не ссылка-приглашение в лобби".to_owned(),
                            ));
                        }
                        Err(err) => {
                            *toast = Some((Icon::Warning, format!("Неверная ссылка: {err}")));
                        }
                    }
                }
            });
        });
    }

    fn draw_active(
        &mut self,
        ui: &mut Ui,
        snap: &WatchPartySnapshot,
        bridge: &CoreBridge,
        pal: ApplePalette,
        action: &mut LobbyAction,
        toast: &mut Option<(Icon, String)>,
    ) {
        let (path_lbl, is_ok) = path_badge(snap.state, snap.path);
        let role_lbl = if snap.role == PartyRole::Host {
            "Хост"
        } else {
            "Гость"
        };
        let can_control =
            snap.role == PartyRole::Host || snap.control_mode == PartyControlMode::Everyone;

        // Top summary card
        ui.card(|ui| {
            ui.padded(vec2(20.0, 14.0), |ui| {
                ui.horizontal(|ui| {
                    ui.spacing = 12.0;
                    ui.styled_text("Лобби", AppleType::tagline(), pal.ink);
                    ui.styled_text(
                        path_lbl,
                        AppleType::caption_strong(),
                        if is_ok { pal.green } else { pal.gold },
                    );
                    let meta = format!("{} · Участники: {}", role_lbl, snap.members.len());
                    ui.styled_text(&meta, AppleType::caption(), pal.ink_secondary);
                    ui.horizontal_right(|ui| {
                        ui.spacing = 8.0;
                        if let Some(ref url) = snap.invite_url {
                            if ui
                                .add(
                                    Button::new("Скопировать ссылку")
                                        .icon(Icon::Copy)
                                        .small()
                                        .prominent(),
                                )
                                .clicked()
                            {
                                ui.ctx.copy_text(url.to_string());
                                *toast = Some((
                                    Icon::Check,
                                    "Ссылка на лобби скопирована".to_owned(),
                                ));
                            }
                        }
                        let leave_lbl = if snap.role == PartyRole::Host {
                            "Закрыть лобби"
                        } else {
                            "Выйти"
                        };
                        if ui.add(Button::new(leave_lbl).small()).clicked() {
                            bridge.dispatch(CoreCommand::LeaveWatchParty);
                        }
                    });
                });
                if let Some(ref err) = snap.last_error {
                    ui.space(SPACE_XS);
                    ui.styled_text(err.as_str(), AppleType::caption(), pal.red);
                }
                if snap.role == PartyRole::Host {
                    ui.space(SPACE_XS);
                    let mut host_only = snap.control_mode == PartyControlMode::HostOnly;
                    let prev = host_only;
                    ui.horizontal(|ui| {
                        ui.styled_text(
                            "Только хост управляет воспроизведением",
                            AppleType::caption(),
                            pal.ink_secondary,
                        );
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
                }
            });
        });

        ui.space(SPACE_MD);

        let avail_w = ui.available_width();
        let wide = avail_w >= 760.0;
        let gap = 18.0;
        let left_w = if wide {
            ((avail_w - gap) * 0.45).max(300.0)
        } else {
            avail_w
        };
        let right_w = if wide {
            (avail_w - gap - left_w).max(320.0)
        } else {
            avail_w
        };
        let col_h = 460.0;

        if wide {
            let base = ui.cursor;
            let left_rect = Rect::from_min_size(base, vec2(left_w, col_h));
            ui.in_rect("lobby-left-col", left_rect, |ui| {
                self.draw_now_watching_card(ui, snap, can_control, pal, action);
                ui.space(SPACE_MD);
                self.draw_members_card(ui, snap, pal);
            });
            let right_rect = Rect::from_min_size(base + vec2(left_w + gap, 0.0), vec2(right_w, col_h));
            ui.in_rect("lobby-chat-col", right_rect, |ui| {
                self.draw_chat_card(ui, snap, bridge, pal, col_h);
            });
            ui.space(col_h + SPACE_MD);
        } else {
            self.draw_now_watching_card(ui, snap, can_control, pal, action);
            ui.space(SPACE_MD);
            self.draw_members_card(ui, snap, pal);
            ui.space(SPACE_MD);
            self.draw_chat_card(ui, snap, bridge, pal, 380.0);
        }
    }

    fn draw_now_watching_card(
        &self,
        ui: &mut Ui,
        snap: &WatchPartySnapshot,
        can_control: bool,
        pal: ApplePalette,
        action: &mut LobbyAction,
    ) {
        ui.card(|ui| {
            ui.padded(vec2(18.0, 16.0), |ui| {
                let w = ui.available_width();
                ui.styled_text("Сейчас в лобби", AppleType::body_strong(), pal.ink);
                ui.space(SPACE_SM);

                if let Some(ref target) = snap.playback.media {
                    let title = truncate_text(target.title.as_str(), 44);
                    ui.styled_text(&title, AppleType::tagline(), pal.ink);
                    ui.space(4.0);
                    let ep_info = format!(
                        "Серия {} · {}",
                        target.episode, target.translation_name
                    );
                    ui.styled_text(&ep_info, AppleType::caption(), pal.ink_secondary);
                    ui.space(6.0);
                    let status_txt = if let Some(ref waiter) = snap.playback.waiting_for_peer {
                        format!("Буферизация: {waiter}…")
                    } else if snap.playback.playing {
                        "Идёт просмотр".to_owned()
                    } else {
                        "На паузе".to_owned()
                    };
                    let time_txt = fmt_mm_ss(snap.playback.anchor_pos_ms);
                    let line = format!("{status_txt} · {time_txt}");
                    ui.styled_text(
                        &line,
                        AppleType::caption_strong(),
                        if snap.playback.waiting_for_peer.is_some() {
                            pal.gold
                        } else if snap.playback.playing {
                            pal.green
                        } else {
                            pal.ink_muted
                        },
                    );
                    ui.space(SPACE_MD);
                    if ui
                        .add(
                            Button::new("Открыть плеер")
                                .icon(Icon::Play)
                                .prominent()
                                .width(w),
                        )
                        .clicked()
                    {
                        *action = LobbyAction::OpenPartyMedia(target.clone());
                    }
                    if can_control {
                        ui.space(SPACE_XS);
                        if ui
                            .add(
                                Button::new("Выбрать другое аниме")
                                    .icon(Icon::Search)
                                    .small()
                                    .width(w),
                            )
                            .clicked()
                        {
                            *action = LobbyAction::OpenCatalog;
                        }
                    }
                } else if can_control {
                    ui.styled_text(
                        "Аниме ещё не выбрано. Откройте любой тайтл и нажмите «Смотреть» — он сразу запустится у всех в лобби.",
                        AppleType::caption(),
                        pal.ink_secondary,
                    );
                    ui.space(SPACE_MD);
                    if ui
                        .add(
                            Button::new("Открыть каталог")
                                .icon(Icon::Search)
                                .prominent()
                                .width(w),
                        )
                        .clicked()
                    {
                        *action = LobbyAction::OpenCatalog;
                    }
                    ui.space(SPACE_XS);
                    if ui
                        .add(
                            Button::new("Библиотека")
                                .icon(Icon::Layers)
                                .small()
                                .width(w),
                        )
                        .clicked()
                    {
                        *action = LobbyAction::OpenLibrary;
                    }
                } else {
                    ui.horizontal(|ui| {
                        ui.spacing = 10.0;
                        ui.spinner();
                        ui.styled_text(
                            "Ожидаем, пока хост выберет аниме… Плеер откроется автоматически.",
                            AppleType::caption(),
                            pal.ink_secondary,
                        );
                    });
                }
            });
        });
    }

    fn draw_members_card(
        &self,
        ui: &mut Ui,
        snap: &WatchPartySnapshot,
        pal: ApplePalette,
    ) {
        ui.card(|ui| {
            ui.padded(vec2(18.0, 14.0), |ui| {
                ui.styled_text("Участники", AppleType::body_strong(), pal.ink);
                ui.space(SPACE_XS);
                for member in snap.members.iter() {
                    ui.horizontal(|ui| {
                        ui.spacing = 8.0;
                        let name_color = if member.role == PartyRole::Host {
                            pal.accent
                        } else {
                            pal.ink
                        };
                        let name = truncate_text(member.nickname.as_str(), 20);
                        ui.styled_text(&name, AppleType::caption_strong(), name_color);
                        if member.role == PartyRole::Host {
                            ui.styled_text("Хост", AppleType::fine_print(), pal.accent);
                        }
                        if member.buffering {
                            ui.styled_text("буфер…", AppleType::fine_print(), pal.gold);
                        }
                        ui.horizontal_right(|ui| {
                            if let Some(rtt) = member.rtt_ms {
                                let txt = format!("{rtt} мс");
                                ui.styled_text(&txt, AppleType::fine_print(), pal.ink_muted);
                            }
                        });
                    });
                    ui.space(4.0);
                }
            });
        });
    }

    fn draw_chat_card(
        &mut self,
        ui: &mut Ui,
        snap: &WatchPartySnapshot,
        bridge: &CoreBridge,
        pal: ApplePalette,
        card_h: f32,
    ) {
        ui.card(|ui| {
            ui.padded(vec2(18.0, 16.0), |ui| {
                let w = ui.available_width();
                ui.styled_text("Чат лобби", AppleType::body_strong(), pal.ink);
                ui.space(SPACE_SM);

                let msgs_h = (card_h - 118.0).max(160.0);
                let msgs_rect = Rect::from_min_size(ui.cursor, vec2(w, msgs_h));
                ui.in_rect("lobby-chat-scroll-box", msgs_rect, |ui| {
                    ScrollArea::new().id("lobby-chat-scroll").show(ui, |ui| {
                        if snap.messages.is_empty() {
                            ui.styled_text(
                                "Сообщений пока нет — напишите что-нибудь!",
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
                                    let head = format!(
                                        "{} · {}",
                                        msg.sender_name,
                                        fmt_hh_mm(msg.timestamp_ms)
                                    );
                                    ui.styled_text(&head, AppleType::fine_print(), pal.accent);
                                    ui.styled_text(msg.text.as_str(), AppleType::caption(), pal.ink);
                                }
                                ui.space(5.0);
                            }
                        }
                    });
                });
                ui.space(msgs_h + SPACE_SM);

                let mut send_now = false;
                ui.horizontal(|ui| {
                    ui.spacing = 8.0;
                    let input_w = (w - 46.0).max(120.0);
                    let resp = ui.add(
                        TextEdit::new(&mut self.chat_input)
                            .hint("Сообщение в чат лобби…")
                            .width(input_w),
                    );
                    if ui.ctx.shows_focus(resp.id) && ui.ctx.input.take_key(Key::Enter) {
                        send_now = true;
                    }
                    if ui
                        .add(Button::icon_only(Icon::ChevronRight).small().prominent())
                        .clicked()
                    {
                        send_now = true;
                    }
                });
                if send_now {
                    let txt = self.chat_input.trim().to_owned();
                    if !txt.is_empty() {
                        bridge.dispatch(CoreCommand::SendWatchPartyChat(txt.into_boxed_str()));
                        self.chat_input.clear();
                    }
                }
            });
        });
    }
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

fn fmt_mm_ss(pos_ms: u64) -> String {
    let sec = pos_ms / 1000;
    let m = sec / 60;
    let s = sec % 60;
    format!("{m:02}:{s:02}")
}

fn fmt_hh_mm(timestamp_ms: u64) -> String {
    let secs = (timestamp_ms / 1000) % 86_400;
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    format!("{h:02}:{m:02}")
}
