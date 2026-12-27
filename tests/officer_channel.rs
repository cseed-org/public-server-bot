//! Who can see the officer channel, worked out from Discord's answers.

use public_server_bot::{
    discord::rest::Rest,
    error::SendError,
    officer_channel::ChannelPrivacy as _,
    testing::{
        CHANNEL, GUILD, TOKEN,
        http::FakeHttp,
        payloads::{channel, overwrite, role},
    },
};
use serde_json::{Value, json};
use twilight_model::id::Id;

const VIEW: u64 = 1 << 10;
const ADMINISTRATOR: u64 = 1 << 3;
/// Send Messages, which says nothing about seeing the channel.
const SEND: u64 = 1 << 11;

const MEMBER: u64 = 801;
const BUILDER: u64 = 802;
const OFFICER: u64 = 804;

const CHANNEL_LINE: &str = "GET /api/v10/channels/300";
const ROLES_LINE: &str = "GET /api/v10/guilds/200/roles";

async fn check(channel: (u16, Value), roles: (u16, Value)) -> Result<(), SendError> {
    let server = FakeHttp::start(vec![
        (CHANNEL_LINE, channel.0, channel.1),
        (ROLES_LINE, roles.0, roles.1),
    ])
    .await;
    let id = Some(Id::new(CHANNEL));
    let rest = Rest::new(&TOKEN.into(), Id::new(GUILD), id, Some(&server.host));
    rest.check(&[Id::new(MEMBER), Id::new(BUILDER)]).await
}

/// The permissions that everyone, members, builders and officers have in the whole server.
fn roles(everyone: u64, member: u64, builder: u64) -> Value {
    json!([
        role(GUILD, everyone),
        role(MEMBER, member),
        role(BUILDER, builder),
        role(OFFICER, VIEW),
    ])
}

fn said(result: Result<(), SendError>) -> String {
    result.err().map_or_else(String::new, |e| e.to_string())
}

const EVERYONE: &str = "everyone can see the officer channel";
const ROLE: &str = "people with the Member role or a Launchpad role can see the officer channel";

#[tokio::test]
async fn overwrites_are_applied_as_discord_documents() {
    let hidden = || overwrite(GUILD, 0, VIEW);
    for (what, overwrites, roles, expected) in [
        // Also in a private category: Discord copies its settings while the two are in step.
        ("no settings", vec![], roles(VIEW, 0, 0), EVERYONE),
        ("no settings, hidden server", vec![], roles(0, 0, 0), ""),
        ("hidden", vec![hidden()], roles(VIEW, 0, 0), ""),
        (
            "hidden, and officers let in",
            vec![hidden(), overwrite(OFFICER, VIEW, 0)],
            roles(VIEW, 0, 0),
            "",
        ),
        (
            "only sending is denied",
            vec![overwrite(GUILD, 0, SEND)],
            roles(VIEW, 0, 0),
            EVERYONE,
        ),
        (
            "the channel lets everyone in",
            vec![overwrite(GUILD, VIEW, 0)],
            roles(0, 0, 0),
            EVERYONE,
        ),
        (
            "allowing beats denying",
            vec![overwrite(GUILD, VIEW, VIEW)],
            roles(0, 0, 0),
            EVERYONE,
        ),
        // What the channel denies everyone also takes away what a role has in the server.
        ("a role's own", vec![hidden()], roles(VIEW, VIEW, VIEW), ""),
        ("a role's own, open", vec![], roles(0, VIEW, 0), ROLE),
        (
            "a role is let in",
            vec![hidden(), overwrite(MEMBER, VIEW, 0)],
            roles(VIEW, 0, 0),
            ROLE,
        ),
        (
            "the second role is let in, whatever the order",
            vec![overwrite(BUILDER, VIEW, 0), hidden()],
            roles(VIEW, 0, 0),
            ROLE,
        ),
        (
            "the roles are kept out one by one",
            vec![overwrite(MEMBER, 0, VIEW), overwrite(BUILDER, 0, VIEW)],
            roles(0, VIEW, VIEW),
            "",
        ),
        (
            "everyone else can still see it",
            vec![overwrite(MEMBER, 0, VIEW), overwrite(BUILDER, 0, VIEW)],
            roles(VIEW, 0, 0),
            EVERYONE,
        ),
        // Administrators see every channel.
        (
            "admins",
            vec![hidden()],
            roles(ADMINISTRATOR, 0, 0),
            EVERYONE,
        ),
        (
            "an admin role that is kept out",
            vec![hidden(), overwrite(BUILDER, 0, VIEW)],
            roles(0, 0, ADMINISTRATOR),
            ROLE,
        ),
        // Nobody has a role that was deleted.
        ("deleted", vec![], json!([role(GUILD, 0)]), ""),
    ] {
        let result = check((200, channel(CHANNEL, &overwrites)), (200, roles)).await;
        assert_eq!(said(result), expected, "{what}");
    }
}

#[tokio::test]
async fn what_cannot_be_found_out_is_not_private() {
    let good = || channel(CHANNEL, &[overwrite(GUILD, 0, VIEW)]);
    let change = |key: &str, value: Value| {
        let mut changed = good();
        changed[key] = value;
        (200, changed)
    };
    let known = || (200, roles(VIEW, 0, 0));
    assert_eq!(check((200, good()), known()).await, Ok(()));
    let gone = json!({"code": 10_003, "message": "synthetic"});
    let odd = json!([{"id": GUILD.to_string(), "type": 0, "allow": "0", "deny": "x"}]);
    for (channel, roles) in [
        ((404, gone.clone()), known()),
        ((403, gone.clone()), known()),
        ((500, json!({})), known()),
        (change("guild_id", json!("201")), known()),
        (change("guild_id", Value::Null), known()),
        // A thread.
        (change("type", json!(11)), known()),
        (change("permission_overwrites", Value::Null), known()),
        (change("permission_overwrites", odd), known()),
        ((200, good()), (500, json!({}))),
        ((200, good()), (200, json!({}))),
        ((200, good()), (200, json!([]))),
        ((200, good()), (200, json!([{"id": GUILD.to_string()}]))),
    ] {
        let what = format!("{channel:?} {roles:?}");
        assert!(check(channel, roles).await.is_err(), "{what}");
    }
}
