// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The operations of the backend on the REST API v4: conversations, messages, sending, editing,
//! reactions, pins, read state, mute, presence, people and teams (as spaces).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use serde_json::json;
use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    AccountId, Conversation, ConversationId, DataCategory, Error, ErrorKind, Message, MessageId,
    MuteSetting, OutgoingMessage, Person, Presence, ReactionAction, Result, Space, SpaceChildKind,
    SpaceRoom,
};

use crate::api::{self, Channel, Ctx, Member, Post, PostList, Status, Team, User, valid_id};
use crate::client::{ChannelInfo, Inner, Req, Session, lock};
use crate::emoji;
use crate::rich;

/// The most posts of one page the server gives.
const PAGE: usize = 200;
/// The most posts of one page of a channel's history: a page of posts that each hold the
/// longest text the server takes, escaped, still stays below the largest answer read.
const POST_PAGE: usize = 50;
/// The most messages `messages` returns, however many are asked for.
const MAX_MESSAGES: usize = 1000;
/// How often a send is repeated after a failed connection (the server takes a repeat of the
/// same `pending_post_id` for the same post, within `Timing::send_window`).
const SEND_TRIES: u32 = 3;

/// The wait before the repeat of a send after `attempt` tries.
fn pause(attempt: u32) -> Duration {
    Duration::from_millis(300 * u64::from(attempt))
}

fn bad_id(what: &'static str) -> Error {
    Error::new(ErrorKind::NotFound, format!("No such {what}"))
}

pub fn check(id: &str, what: &'static str) -> Result<()> {
    if valid_id(id) {
        Ok(())
    } else {
        Err(bad_id(what))
    }
}

/// The names the cache knows, as `message_from` wants them.
pub struct Names {
    pub display: HashMap<String, String>,
    /// User id by user name in lower case.
    pub by_username: HashMap<String, String>,
}

impl Names {
    pub fn ctx<'a>(&'a self, own: &'a str, f: &'a dyn Fn(&str) -> Option<String>) -> Ctx<'a> {
        Ctx {
            own,
            names: f,
            usernames: &self.by_username,
        }
    }
}

impl Inner {
    pub fn names(&self) -> Names {
        let st = lock(&self.state);
        Names {
            display: st.cache.names.clone(),
            by_username: st
                .cache
                .usernames
                .iter()
                .map(|(id, name)| (name.to_ascii_lowercase(), id.clone()))
                .collect(),
        }
    }

    /// Reads the display and user names of `ids` that the cache lacks. A person the server does
    /// not know any more is remembered as unknown, so it is not asked for again.
    pub async fn ensure_users(&self, ids: &[String]) -> Result<()> {
        let missing: Vec<String> = {
            let st = lock(&self.state);
            let mut seen = HashSet::new();
            ids.iter()
                .filter(|i| valid_id(i) && !st.cache.names.contains_key(*i) && seen.insert(*i))
                .cloned()
                .collect()
        };
        for chunk in missing.chunks(100) {
            let users: Vec<User> = self
                .fetch(
                    Req::post("/users/ids", "messages", DataCategory::Contacts).json(json!(chunk)),
                )
                .await?;
            let mut st = lock(&self.state);
            for id in chunk {
                st.cache
                    .names
                    .entry(id.clone())
                    .or_insert_with(|| "Unknown user".to_string());
            }
            for u in users {
                if !u.username.is_empty() {
                    st.cache.usernames.insert(u.id.clone(), u.username.clone());
                }
                st.cache.names.insert(u.id.clone(), u.display());
            }
        }
        Ok(())
    }

    // ---- conversations ----

    /// The channels of the account on every team, and its direct and group channels, newest first.
    pub async fn conversations(&self, s: &Session, limit: usize) -> Result<Vec<Conversation>> {
        let cat = DataCategory::Messages;
        let teams: Vec<Team> = self
            .fetch(Req::get("/users/me/teams", "messages", cat))
            .await?;
        let teams: Vec<Team> = teams
            .into_iter()
            .filter(|t| t.delete_at == 0 && valid_id(&t.id))
            .collect();
        let channels: Vec<Channel> = self
            .fetch(Req::get("/users/me/channels", "messages", cat))
            .await?;
        // The read state: per team (the call without a page limit), or for all at once.
        let mut members: Vec<Member> = Vec::new();
        for t in &teams {
            let m: Vec<Member> = self
                .fetch(Req::get(
                    &format!("/users/me/teams/{}/channels/members", t.id),
                    "messages",
                    cat,
                ))
                .await?;
            members.extend(m);
        }
        if teams.is_empty() {
            members = self
                .fetch(
                    Req::get("/users/me/channel_members", "messages", cat).query("per_page", PAGE),
                )
                .await?;
        }
        let member_of: HashMap<&str, &Member> =
            members.iter().map(|m| (m.channel_id.as_str(), m)).collect();
        let others: Vec<String> = channels
            .iter()
            .filter(|c| c.kind == "D")
            .filter_map(|c| api::other_of_direct(&c.name, &s.user_id).map(str::to_string))
            .collect();
        self.ensure_users(&others).await?;
        let team_name: HashMap<&str, &str> = teams
            .iter()
            .map(|t| (t.id.as_str(), t.display_name.as_str()))
            .collect();
        let several = teams.len() > 1;
        let names = self.names();
        let lookup = |id: &str| names.display.get(id).cloned();
        let mut out: Vec<Conversation> = Vec::new();
        let mut infos: HashMap<String, ChannelInfo> = HashMap::new();
        for c in &channels {
            let team = (several && !c.team_id.is_empty())
                .then(|| team_name.get(c.team_id.as_str()).copied())
                .flatten();
            let member = member_of.get(c.id.as_str()).copied();
            if let Some(conv) = api::conversation_from(c, member, &s.user_id, &lookup, team) {
                infos.insert(
                    c.id.clone(),
                    ChannelInfo {
                        kind: conv.kind,
                        unread: conv.unread,
                        last_post_at: c.last_post_at,
                        team_id: c.team_id.clone(),
                    },
                );
                out.push(conv);
            }
        }
        {
            let mut st = lock(&self.state);
            st.cache.channels = infos;
            st.cache.teams = teams
                .iter()
                .map(|t| (t.id.clone(), api::clean(&t.display_name)))
                .collect();
        }
        out.sort_by(|a, b| {
            b.last_activity_ms
                .cmp(&a.last_activity_ms)
                .then_with(|| a.title.cmp(&b.title))
        });
        out.truncate(limit);
        Ok(out)
    }

    // ---- messages ----

    /// The latest `limit` messages of a channel, oldest first.
    pub async fn messages(
        &self,
        s: &Session,
        channel: &ConversationId,
        limit: usize,
    ) -> Result<Vec<Message>> {
        check(&channel.0, "conversation")?;
        let want = limit.clamp(1, MAX_MESSAGES);
        let mut posts: Vec<Post> = Vec::new();
        let mut page = 0usize;
        // The same page size for every page: the server counts the offset in pages.
        let per = want.min(POST_PAGE);
        while posts.len() < want {
            let list: PostList = self
                .fetch(
                    Req::get(
                        &format!("/channels/{}/posts", channel.0),
                        "messages",
                        DataCategory::Messages,
                    )
                    .query("page", page)
                    .query("per_page", per),
                )
                .await?;
            let got = list.order.len();
            let before = posts.len();
            posts.extend(list.listed().into_iter().cloned());
            // (A page whose listed posts are all missing would otherwise be asked for forever.)
            if got < per || posts.len() == before {
                break;
            }
            page += 1;
        }
        posts.truncate(want);
        self.posts_to_messages(s, posts).await
    }

    /// Posts (any order) as messages, oldest first.
    pub async fn posts_to_messages(
        &self,
        s: &Session,
        mut posts: Vec<Post>,
    ) -> Result<Vec<Message>> {
        posts.sort_by(|a, b| (a.create_at, &a.id).cmp(&(b.create_at, &b.id)));
        posts.dedup_by(|a, b| a.id == b.id);
        let senders: Vec<String> = posts.iter().map(|p| p.user_id.clone()).collect();
        self.ensure_users(&senders).await?;
        let names = self.names();
        let lookup = |id: &str| names.display.get(id).cloned();
        let ctx = names.ctx(&s.user_id, &lookup);
        Ok(posts
            .iter()
            .map(|p| api::message_from(p, &ctx, false))
            .collect())
    }

    /// Creates a post. The client's `pending_post_id` makes a repeat after a broken connection
    /// the same post: nothing is sent twice.
    pub async fn create_post(
        &self,
        s: &Session,
        channel: &str,
        message: &str,
        root: Option<&str>,
        files: &[String],
    ) -> Result<Post> {
        check(channel, "conversation")?;
        if let Some(r) = root {
            check(r, "message")?;
        }
        if message.trim().is_empty() && files.is_empty() {
            return Err(Error::new(ErrorKind::InvalidInput, "The message is empty"));
        }
        let mut random = [0u8; 8];
        getrandom::fill(&mut random)
            .map_err(|_| Error::new(ErrorKind::Service, "No random numbers"))?;
        let pending = format!(
            "{}:{}",
            s.user_id,
            random
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let body = json!({
            "channel_id": channel,
            "message": message,
            "root_id": root.unwrap_or_default(),
            "file_ids": files,
            "pending_post_id": pending,
        });
        let started = Instant::now();
        let mut attempt = 0;
        loop {
            attempt += 1;
            let sent = self
                .send(Req::post("/posts", "messages", DataCategory::Messages).json(body.clone()))
                .await;
            match sent {
                Ok(r) => return r.ok()?.parse(),
                // A connection that broke: the server may or may not have the post. Sending the
                // same `pending_post_id` again is safe either way, while the server remembers it
                // (a timeout comes late).
                Err(e)
                    if e.kind() == ErrorKind::Network
                        && attempt < SEND_TRIES
                        && started.elapsed() + pause(attempt) < self.env.timing.send_window =>
                {
                    tokio::time::sleep(pause(attempt)).await;
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// The text to send for `msg`, with the user names of its mentions looked up.
    async fn wire(&self, msg: &OutgoingMessage) -> Result<String> {
        self.ensure_users(&rich::mentioned(msg)).await?;
        let names = lock(&self.state).cache.usernames.clone();
        rich::wire_message(msg, &names)
    }

    pub async fn send_text(&self, s: &Session, channel: &ConversationId, text: &str) -> Result<()> {
        self.create_post(s, &channel.0, text, None, &[])
            .await
            .map(drop)
    }

    pub async fn send_with(
        &self,
        s: &Session,
        channel: &ConversationId,
        msg: &OutgoingMessage,
        root: Option<&MessageId>,
    ) -> Result<()> {
        if root.is_none() && msg.reply_to.is_some() {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "Mattermost has no quotes; answer in the thread",
            ));
        }
        let text = self.wire(msg).await?;
        self.create_post(s, &channel.0, &text, root.map(|r| r.0.as_str()), &[])
            .await
            .map(drop)
    }

    pub async fn edit(&self, message: &MessageId, msg: &OutgoingMessage) -> Result<()> {
        check(&message.0, "message")?;
        if !self.privacy().feature_enabled(feature::EDIT) {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "Editing is switched off",
            ));
        }
        let text = self.wire(msg).await?;
        if text.trim().is_empty() {
            return Err(Error::new(ErrorKind::InvalidInput, "The message is empty"));
        }
        self.send(
            Req::put(
                &format!("/posts/{}/patch", message.0),
                feature::EDIT,
                DataCategory::Messages,
            )
            .json(json!({"message": text})),
        )
        .await?
        .ok()
        .map(drop)
    }

    pub async fn delete(&self, message: &MessageId) -> Result<()> {
        check(&message.0, "message")?;
        if !self.privacy().feature_enabled(feature::EDIT) {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "Deleting is switched off",
            ));
        }
        self.send(Req::delete(
            &format!("/posts/{}", message.0),
            feature::EDIT,
            DataCategory::Messages,
        ))
        .await?
        .ok()
        .map(drop)
    }

    pub async fn react(
        &self,
        s: &Session,
        message: &MessageId,
        glyph: &str,
        action: ReactionAction,
    ) -> Result<()> {
        check(&message.0, "message")?;
        if !self.privacy().feature_enabled(feature::REACTIONS) {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "Reactions are switched off",
            ));
        }
        let name = emoji::name_of(glyph)
            .map(str::to_string)
            .or_else(|| {
                // `:name:` as shown for a custom emoji of the server.
                glyph
                    .strip_prefix(':')
                    .and_then(|g| g.strip_suffix(':'))
                    .filter(|n| emoji::valid_name(n))
                    .map(str::to_string)
            })
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::InvalidInput,
                    "This emoji is not available on the server",
                )
            })?;
        let cat = DataCategory::Messages;
        match action {
            ReactionAction::Add => self
                .send(
                    Req::post("/reactions", feature::REACTIONS, cat).json(
                        json!({"user_id": s.user_id, "post_id": message.0, "emoji_name": name}),
                    ),
                )
                .await?
                .ok()
                .map(drop),
            ReactionAction::Remove => self
                .send(Req::delete(
                    &format!(
                        "/users/{}/posts/{}/reactions/{}",
                        s.user_id, message.0, name
                    ),
                    feature::REACTIONS,
                    cat,
                ))
                .await?
                .ok()
                .map(drop),
            _ => Err(Error::new(
                ErrorKind::Unsupported,
                "Unknown reaction action",
            )),
        }
    }

    /// One post, read again (reactions, edits, pins).
    pub async fn post(&self, id: &str) -> Result<Post> {
        check(id, "message")?;
        self.fetch(Req::get(
            &format!("/posts/{id}"),
            "messages",
            DataCategory::Messages,
        ))
        .await
    }

    // ---- pins ----

    pub async fn pin(&self, message: &MessageId, pinned: bool) -> Result<()> {
        check(&message.0, "message")?;
        let verb = if pinned { "pin" } else { "unpin" };
        self.send(Req::post(
            &format!("/posts/{}/{verb}", message.0),
            "messages",
            DataCategory::Messages,
        ))
        .await?
        .ok()
        .map(drop)
    }

    pub async fn list_pinned(&self, s: &Session, channel: &ConversationId) -> Result<Vec<Message>> {
        check(&channel.0, "conversation")?;
        let list: PostList = self
            .fetch(Req::get(
                &format!("/channels/{}/pinned", channel.0),
                "messages",
                DataCategory::Messages,
            ))
            .await?;
        let posts: Vec<Post> = list
            .posts
            .into_values()
            .filter(|p| p.delete_at == 0)
            .collect();
        let messages = self.posts_to_messages(s, posts).await?;
        // What the events compare a pin change with.
        let ids = messages.iter().map(|m| m.id.0.clone()).collect();
        lock(&self.state).cache.pins.insert(channel.0.clone(), ids);
        Ok(messages)
    }

    // ---- read state and mute ----

    /// Tells the server the channel was read; with read receipts switched off the read state
    /// stays here (the channel stays unread on the server).
    pub async fn mark_read(&self, channel: &ConversationId) -> Result<()> {
        check(&channel.0, "conversation")?;
        if !self.privacy().read_receipts {
            if let Some(c) = lock(&self.state).cache.channels.get_mut(&channel.0) {
                c.unread = 0;
            }
            return Ok(());
        }
        self.send(
            Req::post(
                "/channels/members/me/view",
                feature::READ_RECEIPTS,
                DataCategory::Presence,
            )
            .json(json!({"channel_id": channel.0})),
        )
        .await?
        .ok()?;
        if let Some(c) = lock(&self.state).cache.channels.get_mut(&channel.0) {
            c.unread = 0;
        }
        Ok(())
    }

    /// Marks the channel as unread from its latest message on, or as read again.
    pub async fn mark_unread(&self, channel: &ConversationId, unread: bool) -> Result<()> {
        if !unread {
            return self.mark_read(channel).await;
        }
        check(&channel.0, "conversation")?;
        let list: PostList = self
            .fetch(
                Req::get(
                    &format!("/channels/{}/posts", channel.0),
                    "messages",
                    DataCategory::Messages,
                )
                .query("per_page", 1),
            )
            .await?;
        let latest = list.listed().first().map(|p| p.id.clone()).ok_or_else(|| {
            Error::new(
                ErrorKind::InvalidInput,
                "There is no message to mark as unread",
            )
        })?;
        // Asked for by the person, not a read receipt: it tells nobody else anything.
        self.send(Req::post(
            &format!("/users/me/posts/{latest}/set_unread"),
            "messages",
            DataCategory::Presence,
        ))
        .await?
        .ok()
        .map(drop)
    }

    /// Mute is Mattermost's own: the channel notifies for mentions only. The server has no
    /// time for it; `Until` mutes for good and the caller takes the mute back at the time.
    pub async fn set_muted(
        &self,
        s: &Session,
        channel: &ConversationId,
        mute: MuteSetting,
    ) -> Result<()> {
        check(&channel.0, "conversation")?;
        let level = match mute {
            MuteSetting::Off => "all",
            _ => "mention",
        };
        self.send(
            Req::put(
                &format!("/channels/{}/members/{}/notify_props", channel.0, s.user_id),
                "messages",
                DataCategory::Presence,
            )
            .json(json!({"mark_unread": level})),
        )
        .await?
        .ok()
        .map(drop)
    }

    /// The account's read state of one channel, read from the server: `(unread, muted)`.
    pub async fn channel_state(&self, channel: &str) -> Result<(u32, bool)> {
        check(channel, "conversation")?;
        let cat = DataCategory::Messages;
        let ch: Channel = self
            .fetch(Req::get(&format!("/channels/{channel}"), "messages", cat))
            .await?;
        let m: Member = self
            .fetch(Req::get(
                &format!("/channels/{channel}/members/me"),
                "messages",
                cat,
            ))
            .await?;
        let unread = u32::try_from((ch.total_msg_count - m.msg_count).max(0)).unwrap_or(u32::MAX);
        if let Some(c) = lock(&self.state).cache.channels.get_mut(channel) {
            c.unread = unread;
        }
        Ok((unread, m.muted()))
    }

    // ---- presence and people ----

    pub async fn presence(&self) -> Result<Presence> {
        // (Switched off: the server is not asked.)
        if !self.privacy().feature_enabled(feature::PRESENCE) {
            return Ok(Presence::Unknown);
        }
        let st: Status = self
            .fetch(Req::get(
                "/users/me/status",
                feature::PRESENCE,
                DataCategory::Presence,
            ))
            .await?;
        Ok(api::presence_of(&st.status))
    }

    /// Sets the status. `None` hands the choice back as far as the server allows: it sets
    /// `online`, which the server then keeps until the next change (it has no call that
    /// returns to automatic).
    pub async fn set_presence(&self, s: &Session, presence: Option<Presence>) -> Result<()> {
        if !self.privacy().feature_enabled(feature::PRESENCE) {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "Presence is switched off",
            ));
        }
        let status = match presence {
            None => "online",
            Some(p) => api::status_of(p).ok_or_else(|| {
                Error::new(ErrorKind::InvalidInput, "The server has no such status")
            })?,
        };
        self.send(
            Req::put(
                "/users/me/status",
                feature::PRESENCE,
                DataCategory::Presence,
            )
            .json(json!({"user_id": s.user_id, "status": status})),
        )
        .await?
        .ok()
        .map(drop)
    }

    pub async fn search_people(
        &self,
        s: &Session,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Person>> {
        let term = query.trim().trim_start_matches('@');
        if term.is_empty() {
            return Ok(Vec::new());
        }
        let users: Vec<User> = self
            .fetch(
                Req::post("/users/search", "messages", DataCategory::Contacts)
                    .json(json!({"term": term, "limit": limit.clamp(1, 100)})),
            )
            .await?;
        let mut st = lock(&self.state);
        let mut out = Vec::new();
        for u in users
            .into_iter()
            .filter(|u| u.delete_at == 0 && valid_id(&u.id))
        {
            st.cache.usernames.insert(u.id.clone(), u.username.clone());
            st.cache.names.insert(u.id.clone(), u.display());
            if u.id != s.user_id {
                out.push(Person {
                    id: AccountId(u.id.clone()),
                    display_name: u.display(),
                    detail: Some(format!("@{}", api::clean(&u.username))),
                });
            }
        }
        out.truncate(limit);
        Ok(out)
    }

    // ---- teams as spaces ----

    /// The teams of the account, each with the channels of it the account is in.
    pub async fn spaces(&self, s: &Session) -> Result<Vec<Space>> {
        if lock(&self.state).cache.channels.is_empty() {
            self.conversations(s, usize::MAX).await?;
        }
        let st = lock(&self.state);
        Ok(st
            .cache
            .teams
            .iter()
            .map(|(id, name)| Space {
                id: ConversationId(id.clone()),
                name: name.clone(),
                parents: Vec::new(),
                children: st
                    .cache
                    .channels
                    .iter()
                    .filter(|(_, c)| c.team_id == *id)
                    .map(|(cid, _)| ConversationId(cid.clone()))
                    .collect(),
                invited: false,
            })
            .collect())
    }

    /// The public channels of a team, the ones the account has not joined included.
    pub async fn space_hierarchy(
        &self,
        space: &ConversationId,
        limit: usize,
    ) -> Result<Vec<SpaceRoom>> {
        check(&space.0, "team")?;
        let list: Vec<Channel> = self
            .fetch(
                Req::get(
                    &format!("/teams/{}/channels", space.0),
                    "messages",
                    DataCategory::Messages,
                )
                .query("per_page", limit.clamp(1, PAGE)),
            )
            .await?;
        let st = lock(&self.state);
        let mut out: Vec<SpaceRoom> = list
            .into_iter()
            .filter(|c| c.delete_at == 0 && valid_id(&c.id))
            .map(|c| SpaceRoom {
                joined: st.cache.channels.contains_key(&c.id),
                id: ConversationId(c.id),
                name: api::clean(if c.display_name.is_empty() {
                    &c.name
                } else {
                    &c.display_name
                }),
                topic: Some(api::clean(&c.purpose)).filter(|t| !t.is_empty()),
                kind: SpaceChildKind::Room,
                joined_members: 0,
                suggested: false,
                via: Vec::new(),
            })
            .collect();
        out.truncate(limit);
        Ok(out)
    }

    pub async fn join_channel(&self, s: &Session, channel: &ConversationId) -> Result<()> {
        check(&channel.0, "conversation")?;
        self.send(
            Req::post(
                &format!("/channels/{}/members", channel.0),
                "messages",
                DataCategory::Messages,
            )
            .json(json!({"user_id": s.user_id})),
        )
        .await?
        .ok()
        .map(drop)
    }
}
