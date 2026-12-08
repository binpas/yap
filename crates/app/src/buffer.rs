//! One conversation: the server log, a channel or a query.

use std::collections::VecDeque;
use std::ops::Range;

use chrono::{DateTime, Local};
use gpui_kit::component::message_scroller::MessageScrollerState;
use gpui_kit::{AppContext as _, Context, Entity, SharedString};
use indexmap::IndexMap;
use url::Url;
use yap_core::casemap::CaseMapping;
use yap_core::format::{self, Span};
use yap_core::isupport::Isupport;

use crate::media::MediaId;

/// (network id, folded target; "" is the server buffer).
pub type BufferId = (usize, String);

pub const MAX_LINES: usize = 5000;
const MAX_HISTORY: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferKind {
    Server,
    Channel,
    Query,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub nick: SharedString,
    pub prefixes: String,
    pub user_host: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Msg,
    Action,
    Notice,
    Join,
    Part,
    Quit,
    Kick,
    Nick,
    Mode,
    Topic,
    Info,
    Error,
}

impl LineKind {
    /// Join/part/quit/nick/mode noise, drawn dimmed.
    pub fn is_status(self) -> bool {
        matches!(
            self,
            LineKind::Join
                | LineKind::Part
                | LineKind::Quit
                | LineKind::Kick
                | LineKind::Nick
                | LineKind::Mode
        )
    }

    pub fn is_message(self) -> bool {
        matches!(self, LineKind::Msg | LineKind::Action | LineKind::Notice)
    }
}

#[derive(Clone, Debug)]
pub struct Line {
    pub time: DateTime<Local>,
    pub kind: LineKind,
    pub nick: Option<SharedString>,
    pub text: SharedString,
    pub spans: Vec<Span>,
    pub links: Vec<(Range<usize>, Url)>,
    pub media: Vec<MediaId>,
    pub highlight: bool,
}

impl Line {
    /// A line from IRC text: formatting codes stripped into spans, links found.
    pub fn new(kind: LineKind, nick: Option<&str>, raw: &str, time: DateTime<Local>) -> Line {
        let (text, spans) = format::parse(raw);
        let links = format::links(&text);
        Line {
            time,
            kind,
            nick: nick.map(|n| SharedString::from(n.to_string())),
            text: text.into(),
            spans,
            links,
            media: Vec::new(),
            highlight: false,
        }
    }

    pub fn info(kind: LineKind, text: impl Into<String>) -> Line {
        Line::new(kind, None, &text.into(), Local::now())
    }
}

pub struct Buffer {
    pub id: BufferId,
    pub display_name: SharedString,
    pub kind: BufferKind,
    pub lines: VecDeque<Line>,
    pub members: IndexMap<String, Member>,
    pending_names: Option<IndexMap<String, Member>>,
    pub topic: Option<SharedString>,
    pub unread: u32,
    pub highlights: u32,
    pub history: Vec<String>,
    pub scroller: Entity<MessageScrollerState>,
    /// A channel you left (or were kicked from); kept so its log stays readable.
    pub parted: bool,
    pub active: bool,
}

impl Buffer {
    pub fn new(
        id: BufferId,
        display_name: &str,
        kind: BufferKind,
        cx: &mut Context<Self>,
    ) -> Buffer {
        Buffer {
            id,
            display_name: display_name.to_string().into(),
            kind,
            lines: VecDeque::new(),
            members: IndexMap::new(),
            pending_names: None,
            topic: None,
            unread: 0,
            highlights: 0,
            history: Vec::new(),
            scroller: cx.new(|cx| MessageScrollerState::new(0, cx)),
            parted: false,
            active: false,
        }
    }

    pub fn push_line(&mut self, line: Line, cx: &mut Context<Self>) {
        if !self.active && line.kind.is_message() {
            self.unread += 1;
            if line.highlight || self.kind == BufferKind::Query {
                self.highlights += 1;
            }
        }
        self.lines.push_back(line);
        let trim = self.lines.len() > MAX_LINES;
        if trim {
            self.lines.pop_front();
        }
        self.scroller.update(cx, |scroller, cx| {
            if trim {
                scroller.splice(0..1, 0, cx);
            }
            scroller.append(1, cx);
        });
        cx.notify();
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        if active {
            self.unread = 0;
            self.highlights = 0;
        }
        cx.notify();
    }

    pub fn push_history(&mut self, text: &str) {
        if self.history.last().map(String::as_str) != Some(text) {
            self.history.push(text.to_string());
            if self.history.len() > MAX_HISTORY {
                self.history.remove(0);
            }
        }
    }

    pub fn add_member(
        &mut self,
        cm: CaseMapping,
        nick: &str,
        prefixes: &str,
        user_host: Option<String>,
    ) {
        let member = Member {
            nick: nick.to_string().into(),
            prefixes: prefixes.to_string(),
            user_host,
        };
        self.members.insert(cm.fold(nick), member);
    }

    pub fn remove_member(&mut self, cm: CaseMapping, nick: &str) -> bool {
        self.members.shift_remove(&cm.fold(nick)).is_some()
    }
    pub fn rename_member(&mut self, cm: CaseMapping, old: &str, new: &str) -> bool {
        match self.members.shift_remove(&cm.fold(old)) {
            Some(mut member) => {
                member.nick = new.to_string().into();
                self.members.insert(cm.fold(new), member);
                true
            }
            None => false,
        }
    }

    /// One 353 reply; members are replaced when the list ends (366).
    pub fn names_chunk(&mut self, cm: CaseMapping, members: &[(String, String)]) {
        let pending = self.pending_names.get_or_insert_with(IndexMap::new);
        for (prefixes, nick) in members {
            let user_host = self
                .members
                .get(&cm.fold(nick))
                .and_then(|m| m.user_host.clone());
            pending.insert(
                cm.fold(nick),
                Member {
                    nick: nick.clone().into(),
                    prefixes: prefixes.clone(),
                    user_host,
                },
            );
        }
    }

    pub fn names_end(&mut self) {
        if let Some(pending) = self.pending_names.take() {
            self.members = pending;
        }
    }

    /// Applies +o/-v style changes to member prefixes.
    pub fn apply_modes(&mut self, is: &Isupport, modes: &str, args: &[String]) {
        let mut adding = true;
        let mut args = args.iter();
        for mode in modes.chars() {
            match mode {
                '+' => adding = true,
                '-' => adding = false,
                _ => {
                    if !is.mode_takes_arg(mode, adding) {
                        continue;
                    }
                    let Some(arg) = args.next() else { break };
                    let Some(symbol) = is.symbol_for_mode(mode) else {
                        continue;
                    };
                    if let Some(member) = self.members.get_mut(&is.casemapping.fold(arg)) {
                        member.prefixes.retain(|c| c != symbol);
                        if adding {
                            member.prefixes.push(symbol);
                            let mut chars: Vec<char> = member.prefixes.chars().collect();
                            chars.sort_by_key(|c| is.rank(*c));
                            member.prefixes = chars.into_iter().collect();
                        }
                    }
                }
            }
        }
    }
}
