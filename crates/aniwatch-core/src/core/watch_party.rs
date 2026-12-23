#[cfg(feature = "watch-party")]
mod enabled {
    use std::collections::{HashMap, VecDeque};
    use std::sync::Arc;
    use std::time::Duration;

    use aniwatch_net::watch_party::{
        bind_party_endpoint, constant_time_eq_16, detect_connection_path,
        endpoint_addr_from_invite, invite_from_endpoint, random_room_secret, recv_party_msg,
        send_party_msg, short_peer_id, PartyConnection, PartyConnectionError, PartyEndpoint,
        PartyEndpointConfig, PartyWireMsg, MAX_PARTY_FRAME_BYTES, WATCH_PARTY_ALPN,
        WATCH_PARTY_PROTOCOL_VERSION,
    };
    use aniwatch_net::NetError;
    use aniwatch_types::{
        CreateWatchPartyRequest, JoinWatchPartyRequest, PartyChatMessage, PartyConnectionPath,
        PartyConnectionState, PartyControlMode, PartyMember, PartyPlaybackAction,
        PartyPlaybackState, PartyRole, PartySyncDirective, WatchPartyInvite, WatchPartySnapshot,
        MAX_PARTY_CHAT_BYTES, MAX_PARTY_CHAT_MESSAGES, MAX_PARTY_MEMBERS,
        MAX_PARTY_NICKNAME_BYTES,
    };
    use parking_lot::Mutex;
    use smol_str::SmolStr;
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;

    use crate::core::{now_unix_ms, AppCore, CoreHandle};
    use crate::error::CoreError;
    use crate::events::CoreEvent;
    use crate::links::encode_watch_party_magic_link;

    const HOST_PEER_ID: &str = "host";
    const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
    const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
    const BUFFERING_WATCHDOG_MS: u64 = 15_000;
    const RESUME_LEAD_MS: i64 = 250;
    const PEER_TX_CAPACITY: usize = 64;

    struct HostMemberEntry {
        info: PartyMember,
        tx: mpsc::Sender<PartyWireMsg>,
        buffering_since_ms: Option<u64>,
    }

    struct HostState {
        self_nick: SmolStr,
        base_invite: WatchPartyInvite,
        invite_url: Box<str>,
        room_secret: [u8; 16],
        control_mode: PartyControlMode,
        playback: PartyPlaybackState,
        host_buffering: bool,
        host_buffering_since_ms: Option<u64>,
        members: HashMap<SmolStr, HostMemberEntry>,
        messages: VecDeque<PartyChatMessage>,
        next_msg_id: u64,
        local_only: bool,
    }

    impl HostState {
        fn members_list(&self, for_peer_id: &str) -> Vec<PartyMember> {
            let mut out = Vec::with_capacity(self.members.len() + 1);
            out.push(PartyMember {
                peer_id: SmolStr::new_static(HOST_PEER_ID),
                nickname: self.self_nick.clone(),
                role: PartyRole::Host,
                buffering: self.host_buffering,
                rtt_ms: None,
                is_self: for_peer_id == HOST_PEER_ID,
            });
            for entry in self.members.values() {
                let mut m = entry.info.clone();
                m.is_self = m.peer_id.as_str() == for_peer_id;
                out.push(m);
            }
            out.sort_by(|a, b| match (a.role, b.role) {
                (PartyRole::Host, PartyRole::Guest) => std::cmp::Ordering::Less,
                (PartyRole::Guest, PartyRole::Host) => std::cmp::Ordering::Greater,
                _ => a.nickname.cmp(&b.nickname),
            });
            out
        }

        fn push_message(&mut self, sender_id: &str, sender_name: &str, text: SmolStr, system: bool) -> PartyChatMessage {
            let id = self.next_msg_id;
            self.next_msg_id = self.next_msg_id.saturating_add(1);
            let msg = PartyChatMessage {
                id,
                sender_id: SmolStr::from(sender_id),
                sender_name: SmolStr::from(sender_name),
                text,
                timestamp_ms: now_unix_ms(),
                system,
            };
            if self.messages.len() >= MAX_PARTY_CHAT_MESSAGES {
                self.messages.pop_front();
            }
            self.messages.push_back(msg.clone());
            msg
        }

        fn snapshot(&self) -> WatchPartySnapshot {
            WatchPartySnapshot {
                active: true,
                role: PartyRole::Host,
                state: PartyConnectionState::Connected,
                path: if self.local_only {
                    PartyConnectionPath::Local
                } else {
                    PartyConnectionPath::Direct
                },
                control_mode: self.control_mode,
                invite_url: Some(self.invite_url.clone()),
                self_nickname: self.self_nick.clone(),
                clock_offset_ms: 0,
                playback: self.playback.clone(),
                members: self.members_list(HOST_PEER_ID).into_boxed_slice(),
                messages: self.messages.iter().cloned().collect::<Vec<_>>().into_boxed_slice(),
                last_error: None,
            }
        }

        fn first_buffering_nick(&self) -> Option<SmolStr> {
            if self.host_buffering {
                return Some(self.self_nick.clone());
            }
            self.members
                .values()
                .find(|m| m.info.buffering)
                .map(|m| m.info.nickname.clone())
        }

        fn apply_action(
            &mut self,
            actor_name: &str,
            action: &PartyPlaybackAction,
            now_ms: i64,
        ) -> (bool, SmolStr, PartyChatMessage) {
            self.playback.seq = self.playback.seq.saturating_add(1);
            let (force_seek, reason, chat_text) = match action {
                PartyPlaybackAction::Play { pos_ms } => {
                    self.playback.playing = true;
                    self.playback.waiting_for_peer = None;
                    self.playback.anchor_pos_ms = *pos_ms;
                    self.playback.anchor_room_ms = now_ms;
                    (
                        false,
                        SmolStr::new_static("play"),
                        format!("{actor_name} продолжил просмотр"),
                    )
                }
                PartyPlaybackAction::Pause { pos_ms } => {
                    self.playback.playing = false;
                    self.playback.anchor_pos_ms = *pos_ms;
                    self.playback.anchor_room_ms = now_ms;
                    (
                        false,
                        SmolStr::new_static("pause"),
                        format!("{actor_name} поставил на паузу"),
                    )
                }
                PartyPlaybackAction::Seek { pos_ms } => {
                    self.playback.anchor_pos_ms = *pos_ms;
                    self.playback.anchor_room_ms = now_ms;
                    (
                        true,
                        SmolStr::new_static("seek"),
                        format!("{actor_name} перемотал на {}", fmt_mm_ss(*pos_ms)),
                    )
                }
                PartyPlaybackAction::SetSpeed { speed_x100, pos_ms } => {
                    let clamped = (*speed_x100).clamp(25, 300);
                    self.playback.speed_x100 = clamped;
                    self.playback.anchor_pos_ms = *pos_ms;
                    self.playback.anchor_room_ms = now_ms;
                    (
                        false,
                        SmolStr::new_static("speed"),
                        format!(
                            "{actor_name} изменил скорость на {:.2}×",
                            f32::from(clamped) / 100.0
                        ),
                    )
                }
                PartyPlaybackAction::SwitchMedia {
                    media,
                    pos_ms,
                    playing,
                } => {
                    let ep = media.episode;
                    self.playback.media = Some((**media).clone());
                    update_invite_media(&mut self.base_invite, &self.playback);
                    if let Ok(updated_url) = encode_watch_party_magic_link(&self.base_invite) {
                        self.invite_url = updated_url.into_boxed_str();
                    }
                    self.playback.anchor_pos_ms = *pos_ms;
                    self.playback.anchor_room_ms = now_ms;
                    self.playback.playing = *playing;
                    self.playback.waiting_for_peer = None;
                    (
                        true,
                        SmolStr::new_static("media"),
                        format!("{actor_name} переключил на серию {ep}"),
                    )
                }
            };
            let msg = self.push_message("system", "Лобби", SmolStr::from(chat_text), true);
            (force_seek, reason, msg)
        }

        fn make_directive(&self, now_ms: i64, force_seek: bool, reason: SmolStr) -> PartySyncDirective {
            PartySyncDirective {
                seq: self.playback.seq,
                media: self.playback.media.clone(),
                should_play: self.playback.playing && self.playback.waiting_for_peer.is_none(),
                target_pos_ms: self.playback.expected_position_ms(now_ms),
                speed_x100: self.playback.speed_x100,
                force_seek,
                reason,
            }
        }

        fn collect_state_broadcasts(
            &self,
            now_ms: i64,
            force_seek: bool,
            reason: &SmolStr,
        ) -> Vec<(mpsc::Sender<PartyWireMsg>, PartyWireMsg)> {
            self.members
                .values()
                .map(|entry| {
                    let msg = PartyWireMsg::StateSync {
                        control_mode: self.control_mode,
                        playback: self.playback.clone(),
                        members: self.members_list(entry.info.peer_id.as_str()),
                        host_now_ms: now_ms,
                        force_seek,
                        reason: reason.clone(),
                    };
                    (entry.tx.clone(), msg)
                })
                .collect()
        }

        fn collect_chat_broadcasts(&self) -> Vec<mpsc::Sender<PartyWireMsg>> {
            self.members.values().map(|e| e.tx.clone()).collect()
        }
    }

    struct GuestState {
        snap: WatchPartySnapshot,
        rtt_samples: VecDeque<(i64, i64)>,
    }

    impl GuestState {
        fn record_pong(&mut self, client_send_ms: i64, host_now_ms: i64, recv_ms: i64) {
            let rtt = recv_ms.saturating_sub(client_send_ms).max(0);
            let offset = host_now_ms.saturating_sub(client_send_ms.saturating_add(rtt / 2));
            if self.rtt_samples.len() >= 5 {
                self.rtt_samples.pop_front();
            }
            self.rtt_samples.push_back((rtt, offset));
            if let Some((best_rtt, best_offset)) = self.rtt_samples.iter().min_by_key(|(r, _)| *r) {
                self.snap.clock_offset_ms = *best_offset;
                let rtt_u32 = u32::try_from((*best_rtt).max(0)).unwrap_or(u32::MAX);
                let mut members = self.snap.members.to_vec();
                for m in &mut members {
                    if m.is_self {
                        m.rtt_ms = Some(rtt_u32);
                    }
                }
                self.snap.members = members.into_boxed_slice();
            }
        }
    }

    enum RuntimeRole {
        Pending(Arc<WatchPartySnapshot>),
        Host {
            state: Arc<Mutex<HostState>>,
        },
        Guest {
            state: Arc<Mutex<GuestState>>,
            tx: mpsc::Sender<PartyWireMsg>,
        },
    }

    pub(crate) struct WatchPartyRuntime {
        shutdown: CancellationToken,
        endpoint: Option<PartyEndpoint>,
        role: RuntimeRole,
    }

    impl Drop for WatchPartyRuntime {
        fn drop(&mut self) {
            self.shutdown.cancel();
            if let (Some(ep), Ok(rt)) = (self.endpoint.take(), tokio::runtime::Handle::try_current()) {
                rt.spawn(async move {
                    ep.close().await;
                });
            }
        }
    }

    // A pending operation owns the slot until it succeeds, fails, or is replaced.
    // Dropping its future must also clear the UI's Connecting/Starting state.
    struct PendingParty<'a> {
        core: &'a AppCore,
        cancel: CancellationToken,
    }

    impl<'a> PendingParty<'a> {
        fn start(core: &'a AppCore, snapshot: WatchPartySnapshot) -> Self {
            let cancel = CancellationToken::new();
            let snap = Arc::new(snapshot);
            let mut slot = core.watch_party.lock();
            *slot = Some(WatchPartyRuntime {
                shutdown: cancel.clone(),
                endpoint: None,
                role: RuntimeRole::Pending(Arc::clone(&snap)),
            });
            core.emit(CoreEvent::WatchPartyUpdated(snap));
            Self { core, cancel }
        }

        fn connect(
            &self,
            runtime: WatchPartyRuntime,
            snapshot: &WatchPartySnapshot,
            directive: Option<PartySyncDirective>,
        ) -> Result<(), CoreError> {
            let mut slot = self.core.watch_party.lock();
            if self.cancel.is_cancelled() {
                return Err(CoreError::Cancelled);
            }
            // Replacing the pending runtime cancels its token, disarming Drop.
            *slot = Some(runtime);
            publish_snapshot(self.core, snapshot.clone(), directive);
            Ok(())
        }
    }

    impl Drop for PendingParty<'_> {
        fn drop(&mut self) {
            let mut slot = self.core.watch_party.lock();
            if !self.cancel.is_cancelled() {
                *slot = None;
                self.core.emit(CoreEvent::WatchPartyUpdated(Arc::default()));
            }
        }
    }

    fn sanitize_utf8(raw: &str, max_bytes: usize, fallback: &'static str) -> SmolStr {
        let mut out = String::with_capacity(raw.len().min(max_bytes));
        for ch in raw.chars() {
            if ch.is_control() && ch != '\n' {
                continue;
            }
            if out.len() + ch.len_utf8() > max_bytes {
                break;
            }
            out.push(ch);
        }
        let trimmed = out.trim();
        if trimmed.is_empty() {
            SmolStr::new_static(fallback)
        } else {
            SmolStr::from(trimmed)
        }
    }

    fn update_invite_media(invite: &mut WatchPartyInvite, playback: &PartyPlaybackState) {
        let media = playback.media.as_ref();
        invite.media_id = media.map(|m| m.media_id);
        invite.mal_id = media.and_then(|m| m.mal_id);
        invite.episode = media.map(|m| m.episode);
    }

    fn fmt_mm_ss(pos_ms: u64) -> String {
        let sec = pos_ms / 1000;
        let m = sec / 60;
        let s = sec % 60;
        format!("{m:02}:{s:02}")
    }

    // Keep the newest messages without raising the protocol's frame limit.
    // Removing entries can only shrink postcard's vector length prefix.
    fn trim_welcome_history(welcome: &mut PartyWireMsg) {
        let Ok(mut size) = postcard::experimental::serialized_size(welcome) else {
            return;
        };
        let PartyWireMsg::Welcome { recent_messages, .. } = welcome else {
            return;
        };
        let mut skip = 0;
        for msg in recent_messages.iter() {
            if size <= MAX_PARTY_FRAME_BYTES {
                break;
            }
            size = size.saturating_sub(postcard::experimental::serialized_size(msg).unwrap_or(0));
            skip += 1;
        }
        recent_messages.drain(..skip);
    }

    // Serialize publication with leave/replacement. A finishing task from an old
    // lobby must never reactivate it or move the new lobby's player.
    fn emit_host_snapshot(
        core: &AppCore,
        state: &Arc<Mutex<HostState>>,
        directive: Option<PartySyncDirective>,
    ) {
        let slot = core.watch_party.lock();
        if matches!(slot.as_ref().map(|rt| &rt.role),
            Some(RuntimeRole::Host { state: current }) if Arc::ptr_eq(current, state))
        {
            let snap = state.lock().snapshot();
            publish_snapshot(core, snap, directive);
        }
    }

    fn emit_guest_snapshot(
        core: &AppCore,
        state: &Arc<Mutex<GuestState>>,
        directive: Option<PartySyncDirective>,
    ) {
        let slot = core.watch_party.lock();
        if matches!(slot.as_ref().map(|rt| &rt.role),
            Some(RuntimeRole::Guest { state: current, .. }) if Arc::ptr_eq(current, state))
        {
            let snap = state.lock().snap.clone();
            publish_snapshot(core, snap, directive);
        }
    }

    fn publish_snapshot(
        core: &AppCore,
        snap: WatchPartySnapshot,
        directive: Option<PartySyncDirective>,
    ) {
        let seq = snap.playback.seq;
        core.emit(CoreEvent::WatchPartyUpdated(Arc::new(snap)));
        if let Some(dir) = directive.filter(|dir| dir.seq == seq) {
            core.emit(CoreEvent::WatchPartyPlaybackSync(Box::new(dir)));
        }
    }

    fn send_to_many(targets: Vec<(mpsc::Sender<PartyWireMsg>, PartyWireMsg)>) {
        for (tx, msg) in targets {
            let _ = tx.try_send(msg);
        }
    }

    fn broadcast_chat(targets: Vec<mpsc::Sender<PartyWireMsg>>, msg: &PartyChatMessage) {
        for tx in targets {
            let _ = tx.try_send(PartyWireMsg::ChatBroadcast(msg.clone()));
        }
    }

    async fn handle_host_incoming(
        core: Arc<AppCore>,
        state: Arc<Mutex<HostState>>,
        conn: PartyConnection,
        shutdown: CancellationToken,
    ) {
        let remote_id = short_peer_id(&conn.remote_id());
        let Ok((mut send, mut recv)) = tokio::time::timeout(HELLO_TIMEOUT, conn.accept_bi())
            .await
            .unwrap_or_else(|_| Err(PartyConnectionError::TimedOut))
        else {
            return;
        };

        let first_msg = tokio::time::timeout(HELLO_TIMEOUT, recv_party_msg(&mut recv)).await;
        let (nick, secret, version) = match first_msg {
            Ok(Ok(Some(PartyWireMsg::Hello {
                version,
                room_secret,
                nickname,
            }))) => (
                sanitize_utf8(nickname.as_str(), MAX_PARTY_NICKNAME_BYTES, "Гость"),
                room_secret,
                version,
            ),
            _ => return,
        };

        let (peer_tx, mut peer_rx) = mpsc::channel::<PartyWireMsg>(PEER_TX_CAPACITY);
        let now_ms = now_unix_ms() as i64;
        // Reserve a slot under the same lock as the capacity and identity checks.
        let admission = (|| {
            let mut st = state.lock();
            if version != WATCH_PARTY_PROTOCOL_VERSION {
                return Err("Несовместимая версия протокола");
            }
            if !constant_time_eq_16(&secret, &st.room_secret) {
                return Err("Неверный ключ лобби");
            }
            if st.members.contains_key(&remote_id) {
                return Err("Участник уже в лобби");
            }
            if st.members.len() + 1 >= MAX_PARTY_MEMBERS {
                return Err("Лобби заполнено");
            }
            let chat_targets = st.collect_chat_broadcasts();
            st.members.insert(
                remote_id.clone(),
                HostMemberEntry {
                    info: PartyMember {
                        peer_id: remote_id.clone(),
                        nickname: nick.clone(),
                        role: PartyRole::Guest,
                        buffering: false,
                        rtt_ms: None,
                        is_self: false,
                    },
                    tx: peer_tx.clone(),
                    buffering_since_ms: None,
                },
            );
            let join_msg = st.push_message(
                "system",
                "Лобби",
                SmolStr::from(format!("{nick} присоединился к лобби")),
                true,
            );
            let welcome = PartyWireMsg::Welcome {
                peer_id: remote_id.clone(),
                control_mode: st.control_mode,
                playback: st.playback.clone(),
                members: st.members_list(remote_id.as_str()),
                recent_messages: st.messages.iter().cloned().collect(),
                host_now_ms: now_ms,
            };
            Ok((welcome, chat_targets, join_msg))
        })();

        let (mut welcome, chat_targets, join_msg) = match admission {
            Ok(admitted) => admitted,
            Err(reason) => {
                let _ = send_party_msg(
                    &mut send,
                    &PartyWireMsg::Rejected { reason: SmolStr::new_static(reason) },
                )
                .await;
                let _ = send.finish();
                let _ = tokio::time::timeout(Duration::from_millis(500), conn.closed()).await;
                return;
            }
        };
        trim_welcome_history(&mut welcome);
        if send_party_msg(&mut send, &welcome).await.is_err() {
            let mut st = state.lock();
            st.members.remove(&remote_id);
            st.messages.retain(|m| m.id != join_msg.id);
            return;
        }

        // Welcome already includes this member's join message and initial state.
        let mut updates = state.lock().collect_state_broadcasts(
            now_unix_ms() as i64, false, &SmolStr::new_static("join"),
        );
        updates.retain(|(tx, _)| !tx.same_channel(&peer_tx));
        emit_host_snapshot(&core, &state, None);
        send_to_many(updates);
        broadcast_chat(chat_targets, &join_msg);

        let writer_cancel = shutdown.clone();
        let writer = tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = writer_cancel.cancelled() => {
                        let _ = send_party_msg(&mut send, &PartyWireMsg::Leave).await;
                        let _ = send.finish();
                        break;
                    }
                    maybe = peer_rx.recv() => {
                        let Some(msg) = maybe else {
                            let _ = send.finish();
                            break;
                        };
                        if send_party_msg(&mut send, &msg).await.is_err() {
                            break;
                        }
                    }
                }
            }
        });

        loop {
            let next_msg = tokio::select! {
                () = shutdown.cancelled() => break,
                res = recv_party_msg(&mut recv) => res,
            };
            match next_msg {
                Ok(Some(PartyWireMsg::Ping { client_send_ms })) => {
                    let _ = peer_tx.try_send(PartyWireMsg::Pong {
                        client_send_ms,
                        host_now_ms: now_unix_ms() as i64,
                    });
                }
                Ok(Some(PartyWireMsg::ChatSend { text })) => {
                    let clean = sanitize_utf8(text.as_str(), MAX_PARTY_CHAT_BYTES, "");
                    if clean.is_empty() {
                        continue;
                    }
                    let (msg, targets) = {
                        let mut st = state.lock();
                        let msg = st.push_message(remote_id.as_str(), nick.as_str(), clean, false);
                        let targets = st.collect_chat_broadcasts();
                        (msg, targets)
                    };
                    emit_host_snapshot(&core, &state, None);
                    broadcast_chat(targets, &msg);
                }
                Ok(Some(PartyWireMsg::PlaybackAction(action))) => {
                    let now_i64 = now_unix_ms() as i64;
                    let update = {
                        let mut st = state.lock();
                        if st.control_mode != PartyControlMode::Everyone {
                            None
                        } else {
                            let (force_seek, reason, chat_msg) =
                                st.apply_action(nick.as_str(), &action, now_i64);
                            let directive = st.make_directive(now_i64, force_seek, reason.clone());
                            let sb = st.collect_state_broadcasts(now_i64, force_seek, &reason);
                            let ct = st.collect_chat_broadcasts();
                            Some((directive, sb, ct, chat_msg))
                        }
                    };
                    if let Some((directive, sb, ct, chat_msg)) = update {
                        emit_host_snapshot(&core, &state, Some(directive));
                        send_to_many(sb);
                        broadcast_chat(ct, &chat_msg);
                    }
                }
                Ok(Some(PartyWireMsg::Buffering { buffering })) => {
                    let now_u64 = now_unix_ms();
                    let now_i64 = now_u64 as i64;
                    let (directive, sb) = {
                        let mut st = state.lock();
                        if let Some(entry) = st.members.get_mut(&remote_id) {
                            if entry.info.buffering == buffering {
                                continue;
                            }
                            entry.info.buffering = buffering;
                            entry.buffering_since_ms = buffering.then_some(now_u64);
                        }
                        let dir = reconcile_buffering_barrier(&mut st, now_i64);
                        let reason = if dir.is_some() {
                            SmolStr::new_static("buffering")
                        } else {
                            SmolStr::new_static("member")
                        };
                        let sb = st.collect_state_broadcasts(now_i64, false, &reason);
                        (dir, sb)
                    };
                    emit_host_snapshot(&core, &state, directive);
                    send_to_many(sb);
                }
                Ok(Some(PartyWireMsg::Leave)) | Ok(None) | Err(_) => break,
                Ok(Some(_)) => {}
            }
        }

        writer.abort();
        if shutdown.is_cancelled() {
            return;
        }
        let now_i64 = now_unix_ms() as i64;
        let (leave_msg, directive, sb, ct) = {
            let mut st = state.lock();
            st.members.remove(&remote_id);
            let leave_msg = st.push_message(
                "system",
                "Лобби",
                SmolStr::from(format!("{nick} покинул лобби")),
                true,
            );
            let dir = reconcile_buffering_barrier(&mut st, now_i64);
            let sb = st.collect_state_broadcasts(now_i64, false, &SmolStr::new_static("leave"));
            let ct = st.collect_chat_broadcasts();
            (leave_msg, dir, sb, ct)
        };
        emit_host_snapshot(&core, &state, directive);
        send_to_many(sb);
        broadcast_chat(ct, &leave_msg);
    }

    fn reconcile_buffering_barrier(
        st: &mut HostState,
        now_i64: i64,
    ) -> Option<PartySyncDirective> {
        let waiter = st.first_buffering_nick();
        if let Some(name) = waiter {
            if st.playback.playing && st.playback.waiting_for_peer.as_deref() != Some(name.as_str())
            {
                st.playback.anchor_pos_ms = st.playback.expected_position_ms(now_i64);
                st.playback.anchor_room_ms = now_i64;
                st.playback.waiting_for_peer = Some(name);
                st.playback.seq = st.playback.seq.saturating_add(1);
                return Some(st.make_directive(
                    now_i64,
                    false,
                    SmolStr::new_static("buffering"),
                ));
            }
        } else if st.playback.waiting_for_peer.is_some() {
            st.playback.waiting_for_peer = None;
            st.playback.anchor_room_ms = now_i64.saturating_add(RESUME_LEAD_MS);
            st.playback.seq = st.playback.seq.saturating_add(1);
            return Some(st.make_directive(
                now_i64,
                false,
                SmolStr::new_static("buffering_done"),
            ));
        }
        None
    }

    impl CoreHandle {
        /// Returns an immutable snapshot of the current Watch Party lobby.
        #[must_use]
        pub fn get_watch_party_snapshot(&self) -> WatchPartySnapshot {
            let guard = self.0.watch_party.lock();
            let Some(rt) = guard.as_ref() else {
                return WatchPartySnapshot::default();
            };
            match &rt.role {
                RuntimeRole::Pending(snap) => (**snap).clone(),
                RuntimeRole::Host { state } => state.lock().snapshot(),
                RuntimeRole::Guest { state, .. } => state.lock().snap.clone(),
            }
        }

        /// Creates and hosts a new `iroh` Watch Party lobby.
        pub async fn create_watch_party(
            &self,
            req: CreateWatchPartyRequest,
        ) -> Result<WatchPartySnapshot, CoreError> {
            self.create_watch_party_with_cfg(req, PartyEndpointConfig::default())
                .await
        }

        pub(crate) async fn create_watch_party_with_cfg(
            &self,
            req: CreateWatchPartyRequest,
            cfg: PartyEndpointConfig,
        ) -> Result<WatchPartySnapshot, CoreError> {
            let self_nick = sanitize_utf8(req.nickname.as_str(), MAX_PARTY_NICKNAME_BYTES, "Хост");
            let pending = PendingParty::start(&self.0, WatchPartySnapshot {
                active: true,
                role: PartyRole::Host,
                state: PartyConnectionState::Starting,
                self_nickname: self_nick.clone(),
                ..WatchPartySnapshot::default()
            });

            let secret = random_room_secret()?;

            let endpoint = tokio::select! {
                () = pending.cancel.cancelled() => return Err(CoreError::Cancelled),
                result = bind_party_endpoint(&cfg) => result?,
            };
            let invite = invite_from_endpoint(
                &endpoint,
                secret,
                req.initial_media.as_ref(),
                cfg.local_only,
            );
            let invite_url: Box<str> = encode_watch_party_magic_link(&invite)?.into_boxed_str();
            let now_i64 = now_unix_ms() as i64;

            let mut messages = VecDeque::with_capacity(16);
            messages.push_back(PartyChatMessage {
                id: 1,
                sender_id: SmolStr::new_static("system"),
                sender_name: SmolStr::new_static("Лобби"),
                text: SmolStr::new_static("Лобби создано. Отправьте ссылку другу, чтобы смотреть вместе."),
                timestamp_ms: now_unix_ms(),
                system: true,
            });

            let state = Arc::new(Mutex::new(HostState {
                self_nick,
                base_invite: invite,
                invite_url,
                room_secret: secret,
                control_mode: req.control_mode,
                playback: PartyPlaybackState {
                    seq: 1,
                    media: req.initial_media,
                    playing: req.initial_playing,
                    anchor_pos_ms: req.initial_pos_ms,
                    anchor_room_ms: now_i64,
                    speed_x100: req.speed_x100.clamp(25, 300),
                    waiting_for_peer: None,
                },
                host_buffering: false,
                host_buffering_since_ms: None,
                members: HashMap::new(),
                messages,
                next_msg_id: 2,
                local_only: cfg.local_only,
            }));

            let shutdown = CancellationToken::new();
            let snap = state.lock().snapshot();
            pending.connect(
                WatchPartyRuntime {
                    shutdown: shutdown.clone(),
                    endpoint: Some(endpoint.clone()),
                    role: RuntimeRole::Host {
                        state: Arc::clone(&state),
                    },
                },
                &snap,
                None,
            )?;

            // Accept incoming peer connections.
            let accept_ep = endpoint;
            let accept_core = Arc::clone(&self.0);
            let accept_state = Arc::clone(&state);
            let accept_cancel = shutdown.clone();
            tokio::spawn(async move {
                loop {
                    let incoming = tokio::select! {
                        () = accept_cancel.cancelled() => break,
                        inc = accept_ep.accept() => inc,
                    };
                    let Some(incoming) = incoming else {
                        break;
                    };
                    let core_c = Arc::clone(&accept_core);
                    let st_c = Arc::clone(&accept_state);
                    let cancel_c = accept_cancel.clone();
                    tokio::spawn(async move {
                        if let Ok(conn) = incoming.await {
                            handle_host_incoming(core_c, st_c, conn, cancel_c).await;
                        }
                    });
                }
            });

            // Buffering watchdog so a stalled client cannot freeze the room forever.
            let wd_core = Arc::clone(&self.0);
            let wd_state = Arc::clone(&state);
            let wd_cancel = shutdown;
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(2));
                loop {
                    tokio::select! {
                        () = wd_cancel.cancelled() => break,
                        _ = tick.tick() => {
                            let now_u64 = now_unix_ms();
                            let now_i64 = now_u64 as i64;
                            let update = {
                                let mut st = wd_state.lock();
                                let mut changed = false;
                                if let Some(since) = st.host_buffering_since_ms {
                                    if now_u64.saturating_sub(since) >= BUFFERING_WATCHDOG_MS {
                                        st.host_buffering = false;
                                        st.host_buffering_since_ms = None;
                                        changed = true;
                                    }
                                }
                                for entry in st.members.values_mut() {
                                    if let Some(since) = entry.buffering_since_ms {
                                        if now_u64.saturating_sub(since) >= BUFFERING_WATCHDOG_MS {
                                            entry.info.buffering = false;
                                            entry.buffering_since_ms = None;
                                            changed = true;
                                        }
                                    }
                                }
                                if changed {
                                    let dir = reconcile_buffering_barrier(&mut st, now_i64);
                                    let sb = st.collect_state_broadcasts(
                                        now_i64,
                                        false,
                                        &SmolStr::new_static("watchdog"),
                                    );
                                    Some((dir, sb))
                                } else {
                                    None
                                }
                            };
                            if let Some((dir, sb)) = update {
                                emit_host_snapshot(&wd_core, &wd_state, dir);
                                send_to_many(sb);
                            }
                        }
                    }
                }
            });

            Ok(snap)
        }

        /// Joins an existing `iroh` Watch Party lobby using a decoded invite.
        pub async fn join_watch_party(
            &self,
            req: JoinWatchPartyRequest,
        ) -> Result<WatchPartySnapshot, CoreError> {
            self.join_watch_party_with_cfg(req, PartyEndpointConfig::default())
                .await
        }

        pub(crate) async fn join_watch_party_with_cfg(
            &self,
            req: JoinWatchPartyRequest,
            cfg: PartyEndpointConfig,
        ) -> Result<WatchPartySnapshot, CoreError> {
            let self_nick = sanitize_utf8(req.nickname.as_str(), MAX_PARTY_NICKNAME_BYTES, "Гость");

            let connecting_snap = WatchPartySnapshot {
                active: true,
                role: PartyRole::Guest,
                state: PartyConnectionState::Connecting,
                self_nickname: self_nick.clone(),
                ..WatchPartySnapshot::default()
            };
            let pending = PendingParty::start(&self.0, connecting_snap);

            let addr = endpoint_addr_from_invite(&req.invite)?;
            let endpoint = tokio::select! {
                () = pending.cancel.cancelled() => return Err(CoreError::Cancelled),
                result = bind_party_endpoint(&cfg) => result?,
            };
            let conn = tokio::select! {
                () = pending.cancel.cancelled() => return Err(CoreError::Cancelled),
                result = tokio::time::timeout(CONNECT_TIMEOUT, endpoint.connect(addr, WATCH_PARTY_ALPN)) => result,
            }
                .map_err(|_| {
                    CoreError::Net(NetError::Transport(SmolStr::new_static(
                        "превышено время подключения к лобби",
                    )))
                })?
                .map_err(|e| {
                    CoreError::Net(NetError::Transport(SmolStr::from(format!(
                        "не удалось подключиться к лобби: {e}"
                    ))))
                })?;

            let (mut send, mut recv) = conn.open_bi().await.map_err(|e| {
                CoreError::Net(NetError::Transport(SmolStr::from(format!(
                    "не удалось открыть канал: {e}"
                ))))
            })?;

            send_party_msg(
                &mut send,
                &PartyWireMsg::Hello {
                    version: WATCH_PARTY_PROTOCOL_VERSION,
                    room_secret: req.invite.room_secret,
                    nickname: self_nick.clone(),
                },
            )
            .await?;

            let reply = tokio::select! {
                () = pending.cancel.cancelled() => return Err(CoreError::Cancelled),
                result = tokio::time::timeout(HELLO_TIMEOUT, recv_party_msg(&mut recv)) => result,
            }
                .map_err(|_| {
                    CoreError::Net(NetError::Transport(SmolStr::new_static(
                        "хост не ответил на рукопожатие",
                    )))
                })??;

            let (peer_id, control_mode, playback, members, recent_messages, host_now_ms) =
                match reply {
                    Some(PartyWireMsg::Welcome {
                        peer_id,
                        control_mode,
                        playback,
                        members,
                        recent_messages,
                        host_now_ms,
                    }) => (
                        peer_id,
                        control_mode,
                        playback,
                        members,
                        recent_messages,
                        host_now_ms,
                    ),
                    Some(PartyWireMsg::Rejected { reason }) => {
                        endpoint.close().await;
                        return Err(CoreError::Net(NetError::Transport(reason)));
                    }
                    _ => {
                        endpoint.close().await;
                        return Err(CoreError::Net(NetError::Transport(SmolStr::new_static(
                            "некорректный ответ хоста",
                        ))));
                    }
                };

            let recv_ms = now_unix_ms() as i64;
            let initial_offset = host_now_ms.saturating_sub(recv_ms);
            let path = detect_connection_path(&conn);
            let mut invite = req.invite;
            update_invite_media(&mut invite, &playback);
            let invite_url = encode_watch_party_magic_link(&invite)
                .ok()
                .map(String::into_boxed_str);
            let _ = peer_id;

            let snap = WatchPartySnapshot {
                active: true,
                role: PartyRole::Guest,
                state: PartyConnectionState::Connected,
                path,
                control_mode,
                invite_url,
                self_nickname: self_nick,
                clock_offset_ms: initial_offset,
                playback: playback.clone(),
                members: members.into_boxed_slice(),
                messages: recent_messages.into_boxed_slice(),
                last_error: None,
            };

            let initial_directive = PartySyncDirective {
                seq: playback.seq,
                media: playback.media.clone(),
                should_play: playback.playing && playback.waiting_for_peer.is_none(),
                target_pos_ms: playback.expected_position_ms(recv_ms.saturating_add(initial_offset)),
                speed_x100: playback.speed_x100,
                force_seek: true,
                reason: SmolStr::new_static("welcome"),
            };

            let state = Arc::new(Mutex::new(GuestState {
                snap: snap.clone(),
                rtt_samples: VecDeque::with_capacity(5),
            }));
            let (tx, mut rx) = mpsc::channel::<PartyWireMsg>(PEER_TX_CAPACITY);
            let shutdown = CancellationToken::new();

            pending.connect(
                WatchPartyRuntime {
                    shutdown: shutdown.clone(),
                    endpoint: Some(endpoint.clone()),
                    role: RuntimeRole::Guest {
                        state: Arc::clone(&state),
                        tx: tx.clone(),
                    },
                },
                &snap,
                Some(initial_directive),
            )?;

            // Writer task.
            let writer_cancel = shutdown.clone();
            let writer = tokio::spawn(async move {
                loop {
                    tokio::select! {
                        () = writer_cancel.cancelled() => {
                            let _ = send_party_msg(&mut send, &PartyWireMsg::Leave).await;
                            let _ = send.finish();
                            break;
                        }
                        maybe = rx.recv() => {
                            let Some(msg) = maybe else {
                                let _ = send.finish();
                                break;
                            };
                            if send_party_msg(&mut send, &msg).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            });

            // Clock sync ping task (3 fast initial samples, then every 8s).
            let ping_cancel = shutdown.clone();
            let ping_tx = tx;
            tokio::spawn(async move {
                for _ in 0..3 {
                    if ping_cancel.is_cancelled() {
                        return;
                    }
                    let _ = ping_tx.try_send(PartyWireMsg::Ping {
                        client_send_ms: now_unix_ms() as i64,
                    });
                    tokio::select! {
                        () = ping_cancel.cancelled() => return,
                        () = tokio::time::sleep(Duration::from_millis(150)) => {}
                    }
                }
                let mut interval = tokio::time::interval(Duration::from_secs(8));
                loop {
                    tokio::select! {
                        () = ping_cancel.cancelled() => break,
                        _ = interval.tick() => {
                            let _ = ping_tx.try_send(PartyWireMsg::Ping {
                                client_send_ms: now_unix_ms() as i64,
                            });
                        }
                    }
                }
            });

            // Reader task.
            let read_core = Arc::clone(&self.0);
            let read_state = Arc::clone(&state);
            let read_cancel = shutdown;
            let read_conn = conn;
            tokio::spawn(async move {
                loop {
                    let next = tokio::select! {
                        () = read_cancel.cancelled() => {
                            writer.abort();
                            return;
                        }
                        res = recv_party_msg(&mut recv) => res,
                    };
                    match next {
                        Ok(Some(PartyWireMsg::StateSync {
                            control_mode,
                            playback,
                            members,
                            host_now_ms: _,
                            force_seek,
                            reason,
                        })) => {
                            let directive = {
                                let mut st = read_state.lock();
                                if playback.seq < st.snap.playback.seq {
                                    continue;
                                }
                                if playback.media != st.snap.playback.media {
                                    update_invite_media(&mut invite, &playback);
                                    st.snap.invite_url = encode_watch_party_magic_link(&invite)
                                        .ok().map(String::into_boxed_str);
                                }
                                st.snap.control_mode = control_mode;
                                st.snap.playback = playback.clone();
                                st.snap.members = members.into_boxed_slice();
                                st.snap.path = match detect_connection_path(&read_conn) {
                                    PartyConnectionPath::Unknown => st.snap.path,
                                    p => p,
                                };
                                let room_now = (now_unix_ms() as i64).saturating_add(st.snap.clock_offset_ms);
                                PartySyncDirective {
                                    seq: playback.seq,
                                    media: playback.media.clone(),
                                    should_play: playback.playing && playback.waiting_for_peer.is_none(),
                                    target_pos_ms: playback.expected_position_ms(room_now),
                                    speed_x100: playback.speed_x100,
                                    force_seek,
                                    reason,
                                }
                            };
                            emit_guest_snapshot(&read_core, &read_state, Some(directive));
                        }
                        Ok(Some(PartyWireMsg::ChatBroadcast(msg))) => {
                            {
                                let mut st = read_state.lock();
                                // Older hosts also broadcast the join event included in Welcome.
                                if st.snap.messages.iter().any(|m| m.id == msg.id) {
                                    continue;
                                }
                                let mut msgs = st.snap.messages.to_vec();
                                if msgs.len() >= MAX_PARTY_CHAT_MESSAGES {
                                    msgs.remove(0);
                                }
                                msgs.push(msg);
                                st.snap.messages = msgs.into_boxed_slice();
                            }
                            emit_guest_snapshot(&read_core, &read_state, None);
                        }
                        Ok(Some(PartyWireMsg::Pong {
                            client_send_ms,
                            host_now_ms,
                        })) => {
                            let now_i64 = now_unix_ms() as i64;
                            {
                                let mut st = read_state.lock();
                                st.record_pong(client_send_ms, host_now_ms, now_i64);
                                st.snap.path = match detect_connection_path(&read_conn) {
                                    PartyConnectionPath::Unknown => st.snap.path,
                                    p => p,
                                };
                            }
                            emit_guest_snapshot(&read_core, &read_state, None);
                        }
                        Ok(Some(PartyWireMsg::Leave)) | Ok(None) | Err(_) => {
                            writer.abort();
                            if !read_cancel.is_cancelled() {
                                read_cancel.cancel();
                                {
                                    let mut st = read_state.lock();
                                    st.snap.state = PartyConnectionState::Error;
                                    st.snap.last_error = Some(SmolStr::new_static(
                                        "Соединение с хостом потеряно",
                                    ));
                                }
                                emit_guest_snapshot(&read_core, &read_state, None);
                            }
                            break;
                        }
                        Ok(Some(_)) => {}
                    }
                }
            });

            Ok(snap)
        }

        /// Leaves or closes the active Watch Party lobby.
        pub fn leave_watch_party(&self) {
            let mut slot = self.0.watch_party.lock();
            if slot.take().is_some() {
                self.0
                    .emit(CoreEvent::WatchPartyUpdated(Arc::new(WatchPartySnapshot::default())));
            }
        }

        /// Updates playback control permissions (Host only).
        pub fn set_watch_party_control_mode(&self, mode: PartyControlMode) -> Result<(), CoreError> {
            let now_i64 = now_unix_ms() as i64;
            let update = {
                let guard = self.0.watch_party.lock();
                let Some(rt) = guard.as_ref() else {
                    return Ok(());
                };
                match &rt.role {
                    RuntimeRole::Pending(_) => return Ok(()),
                    RuntimeRole::Host { state } => {
                        let mut st = state.lock();
                        st.control_mode = mode;
                        let sb = st.collect_state_broadcasts(
                            now_i64,
                            false,
                            &SmolStr::new_static("control_mode"),
                        );
                        Some((Arc::clone(state), sb))
                    }
                    RuntimeRole::Guest { .. } => {
                        return Err(CoreError::Net(NetError::Transport(SmolStr::new_static(
                            "менять права может только хост",
                        ))));
                    }
                }
            };
            if let Some((state, sb)) = update {
                emit_host_snapshot(&self.0, &state, None);
                send_to_many(sb);
            }
            Ok(())
        }

        /// Sends a chat message into the active Watch Party lobby.
        pub fn send_watch_party_chat(&self, text: &str) -> Result<(), CoreError> {
            let clean = sanitize_utf8(text, MAX_PARTY_CHAT_BYTES, "");
            if clean.is_empty() {
                return Ok(());
            }
            let host_update = {
                let guard = self.0.watch_party.lock();
                let Some(rt) = guard.as_ref() else {
                    return Ok(());
                };
                match &rt.role {
                    RuntimeRole::Pending(_) => return Ok(()),
                    RuntimeRole::Host { state } => {
                        let mut st = state.lock();
                        let name = st.self_nick.clone();
                        let msg = st.push_message(HOST_PEER_ID, name.as_str(), clean, false);
                        let targets = st.collect_chat_broadcasts();
                        Some((Arc::clone(state), msg, targets))
                    }
                    RuntimeRole::Guest { tx, .. } => {
                        let _ = tx.try_send(PartyWireMsg::ChatSend { text: clean });
                        None
                    }
                }
            };
            if let Some((state, msg, targets)) = host_update {
                emit_host_snapshot(&self.0, &state, None);
                broadcast_chat(targets, &msg);
            }
            Ok(())
        }

        /// Broadcasts or forwards a local playback action to the Watch Party host.
        pub fn watch_party_action(&self, action: PartyPlaybackAction) -> Result<(), CoreError> {
            let now_i64 = now_unix_ms() as i64;
            let host_update = {
                let guard = self.0.watch_party.lock();
                let Some(rt) = guard.as_ref() else {
                    return Ok(());
                };
                match &rt.role {
                    RuntimeRole::Pending(_) => return Ok(()),
                    RuntimeRole::Host { state } => {
                        let mut st = state.lock();
                        let name = st.self_nick.clone();
                        let (force_seek, reason, chat_msg) =
                            st.apply_action(name.as_str(), &action, now_i64);
                        let sb = st.collect_state_broadcasts(now_i64, force_seek, &reason);
                        let ct = st.collect_chat_broadcasts();
                        Some((Arc::clone(state), sb, ct, chat_msg))
                    }
                    RuntimeRole::Guest { tx, state } => {
                        let allowed = state.lock().snap.control_mode == PartyControlMode::Everyone;
                        if !allowed {
                            return Err(CoreError::Net(NetError::Transport(SmolStr::new_static(
                                "управлять воспроизведением может только хост",
                            ))));
                        }
                        let _ = tx.try_send(PartyWireMsg::PlaybackAction(action));
                        None
                    }
                }
            };
            if let Some((state, sb, ct, chat_msg)) = host_update {
                emit_host_snapshot(&self.0, &state, None);
                send_to_many(sb);
                broadcast_chat(ct, &chat_msg);
            }
            Ok(())
        }

        /// Reports local player buffering state to synchronize pause/resume across all peers.
        pub fn watch_party_buffering(&self, buffering: bool) {
            let now_u64 = now_unix_ms();
            let now_i64 = now_u64 as i64;
            let host_update = {
                let guard = self.0.watch_party.lock();
                let Some(rt) = guard.as_ref() else {
                    return;
                };
                match &rt.role {
                    RuntimeRole::Pending(_) => return,
                    RuntimeRole::Host { state } => {
                        let mut st = state.lock();
                        if st.host_buffering == buffering {
                            return;
                        }
                        st.host_buffering = buffering;
                        st.host_buffering_since_ms = buffering.then_some(now_u64);
                        let dir = reconcile_buffering_barrier(&mut st, now_i64);
                        let sb = st.collect_state_broadcasts(
                            now_i64,
                            false,
                            &SmolStr::new_static("buffering"),
                        );
                        Some((Arc::clone(state), dir, sb))
                    }
                    RuntimeRole::Guest { tx, .. } => {
                        let _ = tx.try_send(PartyWireMsg::Buffering { buffering });
                        None
                    }
                }
            };
            if let Some((state, dir, sb)) = host_update {
                emit_host_snapshot(&self.0, &state, dir);
                send_to_many(sb);
            }
        }
    }

    pub(crate) use self::WatchPartyRuntime as Runtime;

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::core::{recv_event_timeout, CoreConfig};
        use crate::links::parse_magic_link;
        use aniwatch_types::{JoinWatchPartyRequest, MagicLink};
        use tempfile::tempdir;

        fn make_test_core() -> (tempfile::TempDir, CoreHandle) {
            let dir = tempdir().unwrap();
            let cfg = CoreConfig::in_memory(dir.path().join("blobs"));
            let core = CoreHandle::new(&cfg).unwrap();
            (dir, core)
        }

        async fn wait_for_sync(
            rx: &mut tokio::sync::broadcast::Receiver<CoreEvent>,
            pred: impl Fn(&PartySyncDirective) -> bool,
        ) -> PartySyncDirective {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while tokio::time::Instant::now() < deadline {
                if let Some(CoreEvent::WatchPartyPlaybackSync(dir)) =
                    recv_event_timeout(rx, Duration::from_millis(500)).await
                {
                    if pred(&dir) {
                        return *dir;
                    }
                }
            }
            panic!("timed out waiting for matching WatchPartyPlaybackSync");
        }

        async fn wait_for_snap(
            rx: &mut tokio::sync::broadcast::Receiver<CoreEvent>,
            pred: impl Fn(&WatchPartySnapshot) -> bool,
        ) -> WatchPartySnapshot {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while tokio::time::Instant::now() < deadline {
                if let Some(CoreEvent::WatchPartyUpdated(snap)) =
                    recv_event_timeout(rx, Duration::from_millis(500)).await
                {
                    if pred(&snap) {
                        return (*snap).clone();
                    }
                }
            }
            panic!("timed out waiting for matching WatchPartyUpdated");
        }

        #[tokio::test]
        async fn leaving_cancels_pending_join_without_reopening_the_lobby() {
            let (_dir, core) = make_test_core();
            let mut events = core.subscribe();
            let cfg = PartyEndpointConfig { local_only: true, ..Default::default() };
            // Keep a valid endpoint alive but never answer the handshake.
            let endpoint = bind_party_endpoint(&cfg).await.unwrap();
            let invite = invite_from_endpoint(&endpoint, [0; 16], None, true);
            let guest = core.clone();
            let join = tokio::spawn(async move {
                guest.join_watch_party_with_cfg(
                    JoinWatchPartyRequest {
                        invite,
                        nickname: SmolStr::new_static("Гость"),
                    },
                    cfg,
                ).await
            });
            wait_for_snap(&mut events, |s| s.state == PartyConnectionState::Connecting).await;
            core.leave_watch_party();
            assert!(matches!(join.await.unwrap(), Err(CoreError::Cancelled)));
            assert!(!core.get_watch_party_snapshot().active);
        }

        #[tokio::test]
        async fn host_and_two_guests_sync_play_pause_seek_buffering_and_chat() {
            let (_d0, host) = make_test_core();
            let (_d1, g1) = make_test_core();
            let (_d2, g2) = make_test_core();
            let (_d3, bad_guest) = make_test_core();

            let mut g1_rx = g1.subscribe();
            let mut g2_rx = g2.subscribe();

            let local_cfg = PartyEndpointConfig {
                local_only: true,
                online_timeout: Duration::from_secs(2),
            };

            let host_snap = host
                .create_watch_party_with_cfg(
                    CreateWatchPartyRequest {
                        nickname: SmolStr::new_static("Хост"),
                        control_mode: PartyControlMode::Everyone,
                        initial_media: None,
                        initial_pos_ms: 10_000,
                        initial_playing: true,
                        speed_x100: 100,
                    },
                    local_cfg,
                )
                .await
                .unwrap();
            let invite_url = host_snap.invite_url.clone().unwrap();
            let MagicLink::WatchParty(invite) = parse_magic_link(&invite_url).unwrap() else {
                panic!("expected WatchParty magic link");
            };

            // Wrong secret must be rejected cleanly.
            let mut bad_rx = bad_guest.subscribe();
            let mut bad_invite = invite.clone();
            bad_invite.room_secret[0] ^= 0xff;
            assert!(bad_guest
                .join_watch_party_with_cfg(
                    JoinWatchPartyRequest {
                        invite: bad_invite,
                        nickname: SmolStr::new_static("Злоумышленник"),
                    },
                    local_cfg,
                )
                .await
                .is_err());

            wait_for_snap(&mut bad_rx, |s| s.state == PartyConnectionState::Connecting).await;
            wait_for_snap(&mut bad_rx, |s| !s.active).await;

            // A full chat history may exceed a single Welcome frame.
            let long_message = "x".repeat(MAX_PARTY_CHAT_BYTES);
            for _ in 0..MAX_PARTY_CHAT_MESSAGES {
                host.send_watch_party_chat(&long_message).unwrap();
            }
            let mut host_rx = host.subscribe();

            // Join Guest 1 & Guest 2.
            g1.join_watch_party_with_cfg(
                JoinWatchPartyRequest {
                    invite: invite.clone(),
                    nickname: SmolStr::new_static("Друг1"),
                },
                local_cfg,
            )
            .await
            .unwrap();
            g2.join_watch_party_with_cfg(
                JoinWatchPartyRequest {
                    invite,
                    nickname: SmolStr::new_static("Друг2"),
                },
                local_cfg,
            )
            .await
            .unwrap();

            let snap = wait_for_snap(&mut host_rx, |s| s.members.len() == 3).await;
            assert_eq!(snap.members.len(), 3);

            // Guest 1 pauses -> Host & Guest 2 receive pause sync.
            g1.watch_party_action(PartyPlaybackAction::Pause { pos_ms: 12_000 })
                .unwrap();
            let dir_h = wait_for_sync(&mut host_rx, |d| !d.should_play).await;
            assert_eq!(dir_h.target_pos_ms, 12_000);
            let dir_g2 = wait_for_sync(&mut g2_rx, |d| !d.should_play).await;
            assert_eq!(dir_g2.target_pos_ms, 12_000);

            let history = g2.get_watch_party_snapshot().messages;
            assert!(history.iter().any(|m| m.text == long_message));
            assert_eq!(history.iter().filter(|m| m.text.contains("Друг2 присоединился")).count(), 1);

            // Guest 2 seeks -> Host & Guest 1 receive force seek.
            g2.watch_party_action(PartyPlaybackAction::Seek { pos_ms: 45_000 })
                .unwrap();
            let seek_h =
                wait_for_sync(&mut host_rx, |d| d.force_seek && d.target_pos_ms == 45_000).await;
            assert!(seek_h.force_seek);
            let seek_g1 =
                wait_for_sync(&mut g1_rx, |d| d.force_seek && d.target_pos_ms == 45_000).await;
            assert!(seek_g1.force_seek);

            // Host switches to HostOnly -> Guest 1 play is rejected locally.
            host.set_watch_party_control_mode(PartyControlMode::HostOnly)
                .unwrap();
            wait_for_snap(&mut g1_rx, |s| s.control_mode == PartyControlMode::HostOnly).await;
            assert!(g1
                .watch_party_action(PartyPlaybackAction::Play { pos_ms: 45_000 })
                .is_err());

            // Host switches anime from empty lobby -> guests get media directive & invite URL updates.
            let target = aniwatch_types::PartyMediaTarget {
                media_id: aniwatch_types::MediaId::try_from(154587u32).unwrap(),
                mal_id: Some(aniwatch_types::MalId::try_from(52991u32).unwrap()),
                title: SmolStr::new_static("Фрирен"),
                episode: 3,
                source: aniwatch_types::VideoSourceKind::Aniliberty,
                translation_id: SmolStr::new_static("aniliberty"),
                translation_name: SmolStr::new_static("AniLiberty"),
            };
            host.watch_party_action(PartyPlaybackAction::SwitchMedia {
                media: Box::new(target.clone()),
                pos_ms: 0,
                playing: true,
            })
            .unwrap();
            let sw_g1 = wait_for_sync(&mut g1_rx, |d| {
                d.should_play && d.media.as_ref() == Some(&target)
            })
            .await;
            assert_eq!(sw_g1.media.as_ref().map(|m| m.episode), Some(3));
            let sw_g2 = wait_for_sync(&mut g2_rx, |d| {
                d.should_play && d.media.as_ref() == Some(&target)
            })
            .await;
            assert_eq!(sw_g2.media.as_ref().map(|m| m.episode), Some(3));
            let updated_url = host.get_watch_party_snapshot().invite_url.unwrap();
            assert_eq!(g1.get_watch_party_snapshot().invite_url.as_ref(), Some(&updated_url));
            let MagicLink::WatchParty(updated_invite) = parse_magic_link(&updated_url).unwrap()
            else {
                panic!("expected updated WatchParty invite");
            };
            assert_eq!(updated_invite.media_id, Some(target.media_id));
            assert_eq!(updated_invite.episode, Some(3));

            // Host plays -> everyone starts playing.
            host.watch_party_action(PartyPlaybackAction::Play { pos_ms: 45_000 })
                .unwrap();
            wait_for_sync(&mut g1_rx, |d| d.should_play).await;
            wait_for_sync(&mut g2_rx, |d| d.should_play).await;

            // Buffering barrier pauses everyone and resumes when cleared.
            g1.watch_party_buffering(true);
            wait_for_snap(&mut host_rx, |s| s.playback.waiting_for_peer.is_some()).await;
            wait_for_sync(&mut g2_rx, |d| !d.should_play).await;
            g1.watch_party_buffering(false);
            wait_for_snap(&mut host_rx, |s| s.playback.waiting_for_peer.is_none()).await;
            wait_for_sync(&mut g2_rx, |d| d.should_play).await;

            // Chat message propagates to Host & Guest 2.
            g1.send_watch_party_chat("Привет всем!").unwrap();
            let chat_snap = wait_for_snap(&mut g2_rx, |s| {
                s.messages.iter().any(|m| m.text.as_str() == "Привет всем!")
            })
            .await;
            assert!(chat_snap
                .messages
                .iter()
                .any(|m| !m.system && m.sender_name.as_str() == "Друг1"));

            // Leaving updates member count.
            g1.leave_watch_party();
            wait_for_snap(&mut host_rx, |s| s.members.len() == 2).await;

            g2.leave_watch_party();
            host.leave_watch_party();
        }
    }
}

#[cfg(feature = "watch-party")]
pub(crate) use enabled::Runtime as WatchPartyRuntime;

#[cfg(not(feature = "watch-party"))]
pub(crate) struct WatchPartyRuntime;

#[cfg(not(feature = "watch-party"))]
impl crate::core::CoreHandle {
    #[must_use]
    pub fn get_watch_party_snapshot(&self) -> aniwatch_types::WatchPartySnapshot {
        aniwatch_types::WatchPartySnapshot::default()
    }

    pub async fn create_watch_party(
        &self,
        _req: aniwatch_types::CreateWatchPartyRequest,
    ) -> Result<aniwatch_types::WatchPartySnapshot, crate::error::CoreError> {
        Err(crate::error::CoreError::Net(aniwatch_net::NetError::Transport(
            smol_str::SmolStr::new_static("функция watch-party отключена при сборке"),
        )))
    }

    pub async fn join_watch_party(
        &self,
        _req: aniwatch_types::JoinWatchPartyRequest,
    ) -> Result<aniwatch_types::WatchPartySnapshot, crate::error::CoreError> {
        Err(crate::error::CoreError::Net(aniwatch_net::NetError::Transport(
            smol_str::SmolStr::new_static("функция watch-party отключена при сборке"),
        )))
    }

    pub fn leave_watch_party(&self) {}

    pub fn set_watch_party_control_mode(
        &self,
        _mode: aniwatch_types::PartyControlMode,
    ) -> Result<(), crate::error::CoreError> {
        Err(crate::error::CoreError::Net(aniwatch_net::NetError::Transport(
            smol_str::SmolStr::new_static("функция watch-party отключена при сборке"),
        )))
    }

    pub fn send_watch_party_chat(&self, _text: &str) -> Result<(), crate::error::CoreError> {
        Err(crate::error::CoreError::Net(aniwatch_net::NetError::Transport(
            smol_str::SmolStr::new_static("функция watch-party отключена при сборке"),
        )))
    }

    pub fn watch_party_action(
        &self,
        _action: aniwatch_types::PartyPlaybackAction,
    ) -> Result<(), crate::error::CoreError> {
        Err(crate::error::CoreError::Net(aniwatch_net::NetError::Transport(
            smol_str::SmolStr::new_static("функция watch-party отключена при сборке"),
        )))
    }

    pub fn watch_party_buffering(&self, _buffering: bool) {}
}
