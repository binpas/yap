//! Composer input: slash commands and plain text.

use crate::isupport::Isupport;
use crate::proto::{Message, split_privmsg};

const MAX_LINE: usize = 400;
/// Bytes that `\x01ACTION ` and `\x01` add to a `/me` body.
const ACTION_OVERHEAD: usize = 9;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Send(Vec<Message>),
    OpenQuery(String),
    Close,
    Connect,
    Disconnect,
    /// `/quit`: the app sends this QUIT, then disconnects.
    Quit(Message),
    LoginDialog,
    Error(String),
}

/// `buffer_target` is the channel or query nick of the active buffer (`None` for a server buffer).
pub fn parse_input(input: &str, buffer_target: Option<&str>, isupport: &Isupport) -> Command {
    let input = input.trim_end_matches(['\r', '\n']);
    if input.starts_with("//") {
        return say(buffer_target, &input[1..]);
    }
    let Some(line) = input.strip_prefix('/') else {
        return say(buffer_target, input);
    };
    let (name, args) = word(line);
    let channel = buffer_target.filter(|t| isupport.is_channel(t));
    match name.to_ascii_lowercase().as_str() {
        "me" => match buffer_target {
            None => no_target(),
            Some(_) if args.is_empty() => usage("/me <action>"),
            Some(target) => Command::Send(
                split_privmsg(target, args, MAX_LINE - ACTION_OVERHEAD)
                    .into_iter()
                    .map(|chunk| Message::new("PRIVMSG", [target.to_string(), format!("\x01ACTION {chunk}\x01")]))
                    .collect(),
            ),
        },
        "join" => {
            let (chan, rest) = word(args);
            let (key, _) = word(rest);
            match (chan, key) {
                ("", _) => usage("/join <#channel> [key]"),
                (chan, "") => send(Message::new("JOIN", [chan])),
                (chan, key) => send(Message::new("JOIN", [chan, key])),
            }
        }
        "part" => {
            let (chan, reason) = channel_arg(args, channel, isupport);
            match (chan, reason) {
                (None, _) => usage("/part [#channel] [reason]"),
                (Some(chan), "") => send(Message::new("PART", [chan])),
                (Some(chan), reason) => send(Message::new("PART", [chan, reason])),
            }
        }
        "msg" => to_target("PRIVMSG", args, "/msg <target> <text>"),
        "notice" => to_target("NOTICE", args, "/notice <target> <text>"),
        "query" => match word(args).0 {
            "" => usage("/query <nick>"),
            nick => Command::OpenQuery(nick.to_string()),
        },
        "nick" => match word(args).0 {
            "" => usage("/nick <nick>"),
            nick => send(Message::new("NICK", [nick])),
        },
        "topic" => match channel_arg(args, channel, isupport) {
            (None, _) => usage("/topic [#channel] [text]"),
            (Some(chan), "") => send(Message::new("TOPIC", [chan])),
            (Some(chan), text) => send(Message::new("TOPIC", [chan, text])),
        },
        "whois" => match word(args).0 {
            "" => usage("/whois <nick>"),
            nick => send(Message::new("WHOIS", [nick])),
        },
        "mode" => {
            let words = args.split_whitespace();
            match channel {
                Some(chan) if args.is_empty() => send(Message::new("MODE", [chan])),
                Some(chan) if args.starts_with(['+', '-']) => {
                    send(Message::new("MODE", std::iter::once(chan).chain(words)))
                }
                _ if args.is_empty() => usage("/mode <target> [modes]"),
                _ => send(Message::new("MODE", words)),
            }
        }
        "kick" => {
            let (chan, rest) = channel_arg(args, channel, isupport);
            let (nick, reason) = word(rest);
            match (chan, nick, reason) {
                (None, ..) | (_, "", _) => usage("/kick <nick> [reason]"),
                (Some(chan), nick, "") => send(Message::new("KICK", [chan, nick])),
                (Some(chan), nick, reason) => send(Message::new("KICK", [chan, nick, reason])),
            }
        }
        "invite" => {
            let (nick, rest) = word(args);
            let chan = match word(rest).0 {
                "" => channel,
                chan => Some(chan),
            };
            match (nick, chan) {
                ("", _) | (_, None) => usage("/invite <nick> [#channel]"),
                (nick, Some(chan)) => send(Message::new("INVITE", [nick, chan])),
            }
        }
        "away" => match args {
            "" => send(Message::new("AWAY", Vec::<String>::new())),
            text => send(Message::new("AWAY", [text])),
        },
        "quit" => match args {
            "" => Command::Quit(Message::new("QUIT", Vec::<String>::new())),
            text => Command::Quit(Message::new("QUIT", [text])),
        },
        "quote" | "raw" => match args {
            "" => Command::Error(format!("Usage: /{} <line>", name.to_ascii_lowercase())),
            raw => match Message::parse(raw) {
                Ok(msg) => send(msg),
                Err(err) => Command::Error(err.to_string()),
            },
        },
        "ns" => service("NickServ", args, "/ns <command>"),
        "cs" => service("ChanServ", args, "/cs <command>"),
        "x" => service("X", args, "/x <command>"),
        "q" => service("Q", args, "/q <command>"),
        "xlogin" | "auth" => Command::LoginDialog,
        "close" => Command::Close,
        "connect" => Command::Connect,
        "disconnect" => Command::Disconnect,
        "" => usage("/<command> [args]"),
        _ => match Message::parse(line) {
            Ok(msg) => send(msg),
            Err(err) => Command::Error(err.to_string()),
        },
    }
}

/// Splits off the first space-separated word; the rest has its leading spaces trimmed.
fn word(s: &str) -> (&str, &str) {
    let s = s.trim_start_matches(' ');
    match s.split_once(' ') {
        Some((first, rest)) => (first, rest.trim_start_matches(' ')),
        None => (s, ""),
    }
}

/// An explicit leading channel argument, else the buffer's channel; returns the remaining text.
fn channel_arg<'a>(args: &'a str, channel: Option<&'a str>, isupport: &Isupport) -> (Option<&'a str>, &'a str) {
    let (first, rest) = word(args);
    if isupport.is_channel(first) { (Some(first), rest) } else { (channel, args.trim_start_matches(' ')) }
}

fn say(target: Option<&str>, text: &str) -> Command {
    match target {
        None => no_target(),
        Some(_) if text.is_empty() => Command::Send(Vec::new()),
        Some(target) => privmsgs("PRIVMSG", target, text),
    }
}

fn to_target(command: &str, args: &str, help: &str) -> Command {
    match word(args) {
        ("", _) | (_, "") => usage(help),
        (target, text) => privmsgs(command, target, text),
    }
}

fn service(name: &str, args: &str, help: &str) -> Command {
    match args.trim() {
        "" => usage(help),
        text => send(Message::new("PRIVMSG", [name, text])),
    }
}

fn privmsgs(command: &str, target: &str, text: &str) -> Command {
    Command::Send(
        split_privmsg(target, text, MAX_LINE)
            .into_iter()
            .map(|chunk| Message::new(command, [target.to_string(), chunk]))
            .collect(),
    )
}

fn send(msg: Message) -> Command {
    Command::Send(vec![msg])
}

fn usage(text: &str) -> Command {
    Command::Error(format!("Usage: {text}"))
}

fn no_target() -> Command {
    Command::Error("Not a channel or query".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(input: &str, target: Option<&str>) -> Vec<String> {
        match parse_input(input, target, &Isupport::default()) {
            Command::Send(msgs) => msgs.iter().map(Message::to_line).collect(),
            other => panic!("{input}: {other:?}"),
        }
    }

    fn error(input: &str, target: Option<&str>) -> String {
        match parse_input(input, target, &Isupport::default()) {
            Command::Error(text) => text,
            other => panic!("{input}: {other:?}"),
        }
    }

    #[test]
    fn text_and_actions() {
        assert_eq!(lines("/me waves", Some("#c")), ["PRIVMSG #c :\x01ACTION waves\x01"]);
        let literal = parse_input("//x", Some("#c"), &Isupport::default());
        assert_eq!(literal, Command::Send(vec![Message::parse("PRIVMSG #c :/x").unwrap()]));
        assert_eq!(lines("hello there", Some("bob")), ["PRIVMSG bob :hello there"]);
        assert_eq!(error("hello", None), "Not a channel or query");
        let long = "word ".repeat(200);
        let sent = lines(&format!("/me {long}"), Some("#c"));
        assert!(sent.len() > 2);
        assert!(sent.iter().all(|l| l.len() <= 400 && l.ends_with('\x01')));
    }

    #[test]
    fn raw_and_usage() {
        assert_eq!(lines("/foo bar", Some("#c")), ["FOO bar"]);
        assert_eq!(lines("/quote PRIVMSG #a :hi there", None), ["PRIVMSG #a :hi there"]);
        assert_eq!(error("/join", Some("#c")), "Usage: /join <#channel> [key]");
        assert_eq!(error("/part", Some("bob")), "Usage: /part [#channel] [reason]");
        assert_eq!(error("/msg bob", None), "Usage: /msg <target> <text>");
    }

    #[test]
    fn channel_commands() {
        let c = Some("#c");
        assert_eq!(lines("/join #a key", None), ["JOIN #a key"]);
        assert_eq!(lines("/part", c), ["PART #c"]);
        assert_eq!(lines("/part bye all", c), ["PART #c :bye all"]);
        assert_eq!(lines("/part #d bye", c), ["PART #d bye"]);
        assert_eq!(lines("/topic", c), ["TOPIC #c"]);
        assert_eq!(lines("/topic new topic", c), ["TOPIC #c :new topic"]);
        assert_eq!(lines("/mode", c), ["MODE #c"]);
        assert_eq!(lines("/mode +o bob", c), ["MODE #c +o bob"]);
        assert_eq!(lines("/mode me +i", None), ["MODE me +i"]);
        assert_eq!(lines("/kick bob go away", c), ["KICK #c bob :go away"]);
        assert_eq!(lines("/invite bob", c), ["INVITE bob #c"]);
        assert_eq!(lines("/invite bob #d", None), ["INVITE bob #d"]);
        assert_eq!(lines("/msg bob hi you", None), ["PRIVMSG bob :hi you"]);
        assert_eq!(lines("/notice bob hi", None), ["NOTICE bob hi"]);
        assert_eq!(lines("/away", None), ["AWAY"]);
    }

    #[test]
    fn services_and_app_commands() {
        let isupport = Isupport::default();
        assert_eq!(lines("/q op #c n", None), ["PRIVMSG Q :op #c n"]);
        assert_eq!(lines("/ns identify a p", None), ["PRIVMSG NickServ :identify a p"]);
        assert_eq!(lines("/cs op #c", None), ["PRIVMSG ChanServ :op #c"]);
        assert_eq!(lines("/x chaninfo #c", None), ["PRIVMSG X :chaninfo #c"]);
        assert_eq!(parse_input("/auth", None, &isupport), Command::LoginDialog);
        assert_eq!(parse_input("/XLOGIN", None, &isupport), Command::LoginDialog);
        assert_eq!(parse_input("/query bob", None, &isupport), Command::OpenQuery("bob".into()));
        assert_eq!(parse_input("/quit bye now", None, &isupport), Command::Quit(Message::new("QUIT", ["bye now"])));
        assert_eq!(parse_input("/close", None, &isupport), Command::Close);
    }
}
