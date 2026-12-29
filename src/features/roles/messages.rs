//! Everything the feature says. People are Discord mentions, which ping those who can see them,
//! except in the role log, which writes their names. Nothing repeats what a person typed.

use super::{
    NAME,
    alerts::{Service, Trouble},
    left::Left,
    state::{Counts, Forgotten, Kind, LogEntry, Posted, Request},
};
use crate::{
    error::SendError,
    features::custom_id,
    officer_channel::{NotPrivate, Viewer},
    outbound::Outgoing,
};
use std::{collections::BTreeMap, fmt::Write as _};
use twilight_model::{
    channel::message::{
        Component, MessageFlags,
        component::{ActionRow, Button, ButtonStyle},
    },
    http::interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType},
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, UserMarker},
    },
};

pub const OFFICERS_ONLY: &str = "Only officers can do this.";
pub const OLD_BUTTON: &str = "The bot no longer uses this button. Nothing was changed.";
pub const FAILED: &str = "Something went wrong. Please try again in a few minutes.";

pub const NOT_DELETED: &str = "The bot's database is damaged and needs a repair. Nothing was \
     deleted. After the repair, run `/roles-forget` again.";

/// Why someone needs an officer: the code in the button's `custom_id`, and what officers read.
/// Any other code counts as the first one. Anyone can press any button, so each is only what the
/// person says.
const HELP_REASONS: [(&str, &str); 4] = [
    ("asked", "asks an officer for help with verification"),
    (
        "lapsed",
        "says they can't use the email address they signed up with",
    ),
    (
        "second-account",
        "says their membership is linked to another Discord account",
    ),
    ("too-many-codes", "says they entered too many wrong codes"),
];

/// The known code that `code` stands for, so that nothing else is ever stored.
pub fn help_reason(code: &str) -> &'static str {
    let known = HELP_REASONS.iter().find(|(known, _)| *known == code);
    known.unwrap_or(&HELP_REASONS[0]).0
}

pub const NOT_IN_LAUNCHPAD: &str = "not-in-launchpad";

pub fn text(text: impl Into<String>) -> Outgoing {
    Outgoing {
        text: text.into(),
        components: vec![],
    }
}

fn button(label: &str, style: ButtonStyle, action: &str) -> Component {
    Component::Button(Button {
        custom_id: Some(custom_id(NAME, action)),
        disabled: false,
        emoji: None,
        id: None,
        label: Some(label.to_owned()),
        sku_id: None,
        style,
        url: None,
    })
}

fn row(components: Vec<Component>) -> Vec<Component> {
    vec![Component::ActionRow(ActionRow {
        components,
        id: None,
    })]
}

fn question(request: &Request) -> String {
    let (person, role) = (request.person, request.role);
    match request.kind {
        Kind::Help => {
            let known = HELP_REASONS
                .iter()
                .find(|(code, _)| *code == request.reason);
            let reason = known.unwrap_or(&HELP_REASONS[0]).1;
            let membership = if request.linked {
                "This account was linked to a membership earlier. The bot has not checked whether \
                 it is still valid."
            } else {
                "This request does not prove a membership."
            };
            format!(
                "**Help request {}**\n<@{person}> {reason}.\n{membership} Check who they are first. **Approve** gives them <@&{role}>.",
                request.id
            )
        }
        Kind::Review => format!(
            "**Role review {}**\n<@{person}> has <@&{role}> but is no longer on the Launchpad list.\nNothing changes until an officer decides.",
            request.id
        ),
    }
}

/// The question to officers, with its buttons.
pub fn request(request: &Request) -> Outgoing {
    let (yes, no) = match request.kind {
        Kind::Help => (("Approve", ButtonStyle::Success), "Deny"),
        Kind::Review => (("Remove", ButtonStyle::Danger), "Keep"),
    };
    Outgoing {
        text: question(request),
        components: row(vec![
            button(yes.0, yes.1, &format!("yes:{}", request.id)),
            button(no, ButtonStyle::Secondary, &format!("no:{}", request.id)),
        ]),
    }
}

/// The question once it is settled, without buttons.
pub fn settled(request: &Request, outcome: &str) -> Outgoing {
    text(format!("{}\n\n{outcome}", question(request)))
}

/// The question again, with what stopped the last try.
pub fn try_again(request: &Request, problem: &str) -> Outgoing {
    let mut message = self::request(request);
    let _ = write!(message.text, "\n\n{problem}");
    message
}

/// The question again, because the decision could not be saved. `problem` is what stopped it before
/// that, and `touched` says whether the role may have changed.
pub fn not_saved(
    request: &Request,
    officer: Id<UserMarker>,
    problem: Option<&str>,
    touched: bool,
) -> Outgoing {
    let role = if touched {
        "The role may already have changed, so check it in Discord."
    } else {
        "This press changed no role."
    };
    let mut message = problem.map_or_else(String::new, |problem| format!("{problem}\n"));
    let _ = write!(
        message,
        "**Not saved.** The bot could not record the decision by <@{officer}>. {role} Press the \
         same button again in 5 minutes."
    );
    try_again(request, &message)
}

pub fn alert(service: Service, trouble: &Trouble) -> Outgoing {
    let mut message = text(format!(
        "**Problem: {}**\n{}.",
        service.name(),
        trouble.text
    ));
    if let Some(question) = &trouble.question {
        let effect = if service == Service::ServerList {
            "People whose data would be deleted 30 days later, unless they are back by then"
        } else {
            "People it would put up for review"
        };
        let _ = write!(message.text, "\n{effect}: {}.", question.people);
        message.components = row(vec![button(
            "The new list is right",
            ButtonStyle::Danger,
            &question.accept,
        )]);
    }
    message
}

pub fn recovered(service: Service) -> Outgoing {
    text(format!("**Solved: {}** is fine again.", service.name()))
}

/// Characters of a name in the role log.
const NAME_LENGTH: usize = 32;

/// Letters that show as nothing.
const BLANK: [char; 4] = ['\u{115f}', '\u{1160}', '\u{3164}', '\u{ffa0}'];

/// A link to the person's profile that shows their name, or a mention if nothing is left of it.
/// A stranger chose the name, so it must not end the link, format anything or look like a ping.
fn named(person: Id<UserMarker>, name: Option<&String>) -> String {
    let kept: String = name
        .map_or("", String::as_str)
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|&c| (c.is_alphanumeric() && !BLANK.contains(&c)) || " .-_'".contains(c))
        .collect();
    let words = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = words.chars().take(NAME_LENGTH).collect();
    let short = short.trim_end();
    if short.is_empty() {
        return format!("<@{person}>");
    }
    let lower = short.to_lowercase();
    // A zero-width space, so that it does not read as @everyone or @here.
    let gap = if lower.starts_with("everyone") || lower.starts_with("here") {
        "\u{200b}"
    } else {
        ""
    };
    let short = short.replace('_', "\\_");
    format!("[@{gap}{short}](<https://discord.com/users/{person}>)")
}

/// Several role changes in one message. People without a name in `names` are mentions, and so is
/// everyone if the names would make the message too long.
pub fn role_changes(entries: &[LogEntry], names: &BTreeMap<Id<UserMarker>, String>) -> Outgoing {
    let mut message = String::from("**Role log**");
    for entry in entries {
        let role = entry.role;
        let person = named(entry.person, names.get(&entry.person));
        let _ = match (entry.status.as_str(), entry.added) {
            ("done", true) => write!(message, "\n{person} got <@&{role}>"),
            ("done", false) => write!(message, "\n{person} lost <@&{role}>"),
            ("started", _) => write!(
                message,
                "\nThe bot stopped while changing <@&{role}> for {person}, so check it"
            ),
            _ => write!(message, "\nFailed: changing <@&{role}> for {person}"),
        };
        let _ = write!(message, " ({}).", entry.reason);
    }
    // Discord's limit.
    if message.chars().count() > 2000 && !names.is_empty() {
        return role_changes(entries, &BTreeMap::new());
    }
    text(message)
}

/// `held_back` says since when notices are held back, and why.
pub fn summary(
    counts: &Counts,
    left: Left,
    failing: &[Service],
    held_back: Option<(i64, &NotPrivate)>,
) -> Outgoing {
    let mut message = String::new();
    if let Some((since, reason)) = held_back {
        let _ = write!(
            message,
            "**Officer notices are held back** since <t:{since}:f>: {}. The bot sends \
             them once it knows that only officers can see that channel.\n\n",
            why_held_back(reason)
        );
    }
    message.push_str("**The last 24 hours**");
    if counts.changes.is_empty() {
        message.push_str("\nNo role changes.");
    }
    for (role, added, status, times) in &counts.changes {
        let what = match (status.as_str(), added) {
            ("done", true) => "Gave",
            ("done", false) => "Took away",
            ("practice", true) => "Practice mode: would have given",
            ("practice", false) => "Practice mode: would have taken away",
            ("started", _) => "Did not finish changing",
            _ => "Failed to change",
        };
        let _ = write!(message, "\n{what} <@&{role}>: {times}");
    }
    let _ = write!(
        message,
        "\n\n**Waiting for officers**\nHelp requests: {}\nRole reviews: {}\n\n\
         **Left the server**\nPeople whose data the bot will delete: {}",
        counts.help, counts.reviews, left.people
    );
    if let Some((since, reason)) = left.longest {
        let _ = write!(
            message,
            "\nThe longest has been waiting since <t:{since}:D>, probably because {reason}."
        );
    }
    message.push_str("\n\n**Not working**");
    if failing.is_empty() {
        message.push_str("\nNothing.");
    }
    for service in failing {
        let _ = write!(message, "\n{}", service.name());
    }
    text(message)
}

/// Roles and people named in one message.
const VIEWERS: usize = 10;

/// Only the officer who asked sees this, so it may name who can see the channel.
fn why_held_back(reason: &NotPrivate) -> String {
    let viewers = match reason {
        NotPrivate::Seen(viewers) => viewers,
        NotPrivate::Unknown(SendError::Refused(reason)) => {
            return format!("the bot can't check who can see the officer channel ({reason})");
        }
        NotPrivate::Unknown(_) => {
            return "the bot can't check right now who can see the officer channel".into();
        }
    };
    let mut names: Vec<_> = viewers
        .iter()
        .take(VIEWERS)
        .map(|viewer| match viewer {
            Viewer::Everyone => "everyone".to_owned(),
            Viewer::Role(id) => format!("<@&{id}>"),
            Viewer::Person(id) => format!("<@{id}>"),
        })
        .collect();
    if viewers.len() > VIEWERS {
        names.push(format!("{} more", viewers.len() - VIEWERS));
    }
    format!("{} can see the officer channel", names.join(", "))
}

/// `on_launchpad` is `None` if the bot could not find out.
pub fn confirm_forget(person: Id<UserMarker>, on_launchpad: Option<bool>) -> Outgoing {
    let mut text = format!(
        "Delete what the bot stores about <@{person}>? This cannot be undone.\n\
         Their open requests are closed. Their limits, such as failed codes, start again.\n\
         Their roles do not change. If they have the Member role or a Launchpad role that they \
         should no longer have, take it away in Discord as part of this. The bot will not ask about \
         it again, and another Discord account can then use their membership."
    );
    text.push_str(match on_launchpad {
        Some(false) => "",
        Some(true) => {
            "\n**They are still on the Launchpad list.** Remove them there first. Otherwise the \
             bot gives their role back within minutes, and stores that."
        }
        None => {
            "\nThe bot could not read the Launchpad list. If they are on it, remove them there \
             first. Otherwise the bot gives their role back, and stores that."
        }
    });
    Outgoing {
        text,
        components: row(vec![button(
            "Delete",
            ButtonStyle::Danger,
            &format!("forget:{person}"),
        )]),
    }
}

/// What was deleted, and what was not.
pub fn forgotten(
    person: Id<UserMarker>,
    forgotten: &Forgotten,
    channel: Id<ChannelMarker>,
) -> String {
    let mut message = format!(
        "Deleted {} stored records about <@{person}>. Their open requests are closed, and their \
         limits, such as failed codes, start again. Their roles did not change. If they have the \
         Member role or a Launchpad role that they should no longer have, take it away in Discord \
         now. The bot will not ask about it again, and another account can use their membership.\n\
         Not deleted: role log messages and messages about second accounts in <#{channel}>, and \
         backups.\n\
         If the dashboard shows their Discord account on their member card, it stays there. If \
         they want it taken off too, ask whoever manages the website's database.",
        forgotten.rows
    );
    if forgotten.marker {
        message.push_str(
            "\nThe bot keeps only their Discord ID, to know that it must not invite them again.",
        );
    }
    if forgotten.decided {
        message
            .push_str("\nMessages on requests they decided can still name them. Delete by hand.");
    }
    if !forgotten.unsure.is_empty() {
        let _ = write!(
            message,
            "\nDiscord did not confirm every message about them. Search <#{channel}> for these \
             requests, and delete by hand what still names them:"
        );
        for request in forgotten.unsure.iter().take(LINKS) {
            let _ = write!(message, " {request}");
        }
    }
    message
}

/// Asks officers to look for messages about people whose data was deleted. At most [`LINKS`]
/// requests.
pub fn left_unsure(requests: &[i64], channel: Id<ChannelMarker>) -> Outgoing {
    let mut message = format!(
        "The bot deleted people's data, but Discord did not confirm every message about them. \
         Search <#{channel}> for these requests, and delete by hand what still names them:"
    );
    for request in requests {
        let _ = write!(message, " {request}");
    }
    text(message)
}

/// More links would not fit in one message.
pub const LINKS: usize = 8;

/// Asks officers to delete messages that the bot could not change, with a link to each.
pub fn delete_by_hand(guild: Id<GuildMarker>, messages: &[Posted]) -> String {
    let mut text = String::from(
        "The bot could not change these messages on closed requests. Please delete them by hand if \
         they are still there:",
    );
    for Posted {
        message, channel, ..
    } in messages
    {
        let _ = write!(
            text,
            "\nhttps://discord.com/channels/{guild}/{channel}/{message}"
        );
    }
    text
}

/// Answers a press on a message that the bot did not record as the one about this open request.
pub fn unknown_message(request: i64) -> Outgoing {
    text(format!(
        "Nothing was decided, because the bot has no record of this message. Check who request \
         {request} is about, and use the newest message about it. If this is the only one, try \
         again later."
    ))
}

/// Replaces a question that was closed, usually because the person's data was deleted some time
/// earlier. By then the bot may no longer know whether the deletion was complete.
pub fn taken_out(request: i64) -> Outgoing {
    text(format!(
        "**Request {request}** is closed. The person was taken out of this message."
    ))
}

/// Replaces a question that an officer decided while the person's data was deleted. `touched` says
/// whether the role may have changed.
pub fn redacted(request: i64, touched: bool) -> Outgoing {
    let mut message = format!("**Request {request}** is closed: the person's data was deleted.");
    if touched {
        message
            .push_str(" Their role may have changed at the same moment, so check it in Discord.");
    }
    text(message)
}

/// An answer that only the person who pressed can see.
pub fn private(message: Outgoing) -> InteractionResponse {
    respond(
        InteractionResponseType::ChannelMessageWithSource,
        InteractionResponseData {
            flags: Some(MessageFlags::EPHEMERAL),
            ..content(message)
        },
    )
}

pub fn private_text(message: &str) -> InteractionResponse {
    private(text(message))
}

/// Promises a private answer, which `InteractionReplies::edit` then gives.
pub fn private_later() -> InteractionResponse {
    respond(
        InteractionResponseType::DeferredChannelMessageWithSource,
        InteractionResponseData {
            flags: Some(MessageFlags::EPHEMERAL),
            ..InteractionResponseData::default()
        },
    )
}

/// Replaces the message that the button is on.
pub fn replace(message: &str) -> InteractionResponse {
    respond(
        InteractionResponseType::UpdateMessage,
        content(text(message)),
    )
}

/// Promises to change the message that the button is on.
pub const fn replace_later() -> InteractionResponse {
    InteractionResponse {
        kind: InteractionResponseType::DeferredUpdateMessage,
        data: None,
    }
}

fn respond(kind: InteractionResponseType, data: InteractionResponseData) -> InteractionResponse {
    InteractionResponse {
        kind,
        data: Some(data),
    }
}

fn content(message: Outgoing) -> InteractionResponseData {
    InteractionResponseData {
        content: Some(message.text),
        components: Some(message.components),
        ..InteractionResponseData::default()
    }
}
