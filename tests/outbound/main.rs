mod channels;
mod interactions;
mod members;
mod messages;
mod practice_mode;
mod roles;

use futures_util::FutureExt as _;
use public_server_bot::{
    discord::rest::Rest,
    error::SendError,
    features::officer_command,
    outbound::{
        ChannelHistory, ChannelMessages, DirectMessages, InteractionReplies, MESSAGE_GONE, Mail,
        MemberAccount, NOT_SENT, Nicknames, NonceFor, OfficerNotices, Outbound, Outgoing,
        PRACTICE_MODE_ON, RoleAction, RoleChange, RoleChanges, Senders, Sent, ServerMembers, nonce,
    },
    testing::{
        BOT, CHANNEL, Effect, Fakes, GUILD, Logs, PERSON, TOKEN,
        http::FakeHttp,
        payloads::{
            application, button, button_json, command_json, member_json, message, role, user,
        },
    },
};
use secrecy::ExposeSecret;
use serde_json::{Value, json};
use std::sync::{Arc, atomic::AtomicBool};
use tracing::Level;
use twilight_model::{
    application::interaction::Interaction,
    channel::message::{AllowedMentions, MentionType, MessageFlags},
    guild::Permissions,
    http::interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType},
    id::Id,
};

const CHANGE: RoleChange = RoleChange {
    member: Id::new(PERSON),
    role: Id::new(800),
    action: RoleAction::Add,
    reason: "verified by email",
};

fn note() -> Outgoing {
    Outgoing {
        text: "hello @everyone".into(),
        components: vec![],
    }
}

async fn log_statuses(fakes: &Fakes) -> Vec<String> {
    fakes
        .context
        .store
        .call(|db| {
            db.prepare("SELECT status FROM role_log ORDER BY id")?
                .query_map([], |row| row.get(0))?
                .collect()
        })
        .await
        .unwrap()
}

fn rest(server: &FakeHttp) -> Rest {
    let officers = Some(Id::new(CHANNEL));
    Rest::new(&TOKEN.into(), Id::new(GUILD), officers, Some(&server.host))
}

fn error(code: u64) -> Value {
    json!({"code": code, "message": "synthetic"})
}
