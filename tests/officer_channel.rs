//! Who can see the officer channel, worked out from Discord's answers.

use public_server_bot::{
    discord::rest::Rest,
    officer_channel::{Audience, ChannelPrivacy as _, NotPrivate},
    testing::{
        BOT, CHANNEL, GUILD, PERSON, TOKEN,
        http::{FakeHttp, Route},
        payloads::{channel, guild, member_json, overwrite, person_overwrite, role, user},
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
const BOT_ROLE: u64 = 805;
/// A role that the bot and people have.
const OTHER: u64 = 806;
const OTHER_BOTS_ROLE: u64 = 808;
/// A role and a person that the setting lets in.
const EXTRA_ROLE: u64 = 807;
const EXTRA_PERSON: u64 = 407;

const CHANNEL_LINE: &str = "GET /api/v10/channels/300";
const ROLES_LINE: &str = "GET /api/v10/guilds/200/roles";

const BOT_LINE: &str = "GET /api/v10/guilds/200/members/100";
const SELF_LINE: &str = "GET /api/v10/users/@me";
const GUILD_LINE: &str = "GET /api/v10/guilds/200";

async fn check(channel: (u16, Value), roles: (u16, Value)) -> Result<(), NotPrivate> {
    check_with(channel, roles, vec![]).await
}

/// `others` come before the usual answers about the bot and the server.
async fn check_with(
    channel: (u16, Value),
    roles: (u16, Value),
    others: Vec<Route>,
) -> Result<(), NotPrivate> {
    let mut routes = vec![
        (CHANNEL_LINE, channel.0, channel.1),
        (ROLES_LINE, roles.0, roles.1),
    ];
    routes.extend(others);
    routes.extend([
        // The bot also has a role that people can have.
        (BOT_LINE, 200, member_json(BOT, &[BOT_ROLE, OTHER])),
        (SELF_LINE, 200, user(BOT, true)),
        // Last, because the lines above start the same way. The owner is `PERSON`.
        (GUILD_LINE, 200, guild()),
    ]);
    let server = FakeHttp::start(routes).await;
    let id = Some(Id::new(CHANNEL));
    let rest = Rest::new(&TOKEN.into(), Id::new(GUILD), id, Some(&server.host));
    let audience = Audience {
        allowed: [OFFICER, EXTRA_ROLE, EXTRA_PERSON].map(Id::new).into(),
        never: [MEMBER, BUILDER].map(Id::new).into(),
    };
    rest.check(&audience).await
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

fn said(result: Result<(), NotPrivate>) -> String {
    result.err().map_or_else(String::new, |e| e.to_string())
}

const EVERYONE: &str = "everyone can see the officer channel";
const AS_MEMBER: &str = "role 801 can see the officer channel";
const AS_BUILDER: &str = "role 802 can see the officer channel";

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
        ("a role's own, open", vec![], roles(0, VIEW, 0), AS_MEMBER),
        (
            "a role is let in",
            vec![hidden(), overwrite(MEMBER, VIEW, 0)],
            roles(VIEW, 0, 0),
            AS_MEMBER,
        ),
        (
            "the second role is let in, whatever the order",
            vec![overwrite(BUILDER, VIEW, 0), hidden()],
            roles(VIEW, 0, 0),
            AS_BUILDER,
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
            AS_BUILDER,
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

/// Every role has only what a test gives it.
fn all_roles(changed: &[(u64, u64)]) -> Value {
    let mut roles = vec![role(GUILD, VIEW)];
    for id in [
        MEMBER,
        BUILDER,
        OFFICER,
        BOT_ROLE,
        OTHER,
        EXTRA_ROLE,
        OTHER_BOTS_ROLE,
    ] {
        let own = changed.iter().find(|(changed, _)| *changed == id);
        let mut role = role(id, own.map_or(0, |(_, permissions)| *permissions));
        // Discord makes such a role for each bot, and nobody else can have it.
        let bot = match id {
            BOT_ROLE => Some(BOT),
            OTHER_BOTS_ROLE => Some(BOT + 1),
            _ => None,
        };
        if let Some(bot) = bot {
            role["managed"] = json!(true);
            role["tags"] = json!({"bot_id": bot.to_string()});
        }
        roles.push(role);
    }
    json!(roles)
}

#[tokio::test]
async fn only_officers_the_bot_and_who_the_setting_names_may_see_it() {
    let others = "role 806, a person can see the officer channel";
    let let_in = |id| overwrite(id, VIEW, 0);
    let let_person_in = |id| person_overwrite(id, VIEW, 0);
    for (what, overwrites, expected) in [
        (
            "the bot, the owner and the setting",
            vec![
                let_in(OFFICER),
                let_in(BOT_ROLE),
                let_in(EXTRA_ROLE),
                let_person_in(BOT),
                let_person_in(PERSON),
                let_person_in(EXTRA_PERSON),
            ],
            "",
        ),
        ("the bot alone", vec![let_person_in(BOT)], ""),
        (
            "another role",
            vec![let_in(OTHER)],
            "role 806 can see the officer channel",
        ),
        (
            "another bot's role",
            vec![let_in(OTHER_BOTS_ROLE)],
            "role 808 can see the officer channel",
        ),
        (
            "another person",
            vec![let_person_in(401)],
            "a person can see the officer channel",
        ),
        (
            "other people",
            vec![let_person_in(401), let_person_in(402)],
            "2 people can see the officer channel",
        ),
        (
            "both, among others",
            vec![
                let_person_in(PERSON),
                let_person_in(401),
                let_in(BOT_ROLE),
                let_in(OTHER),
            ],
            others,
        ),
        (
            "a person who may only send, or is kept out",
            vec![
                person_overwrite(401, SEND, 0),
                person_overwrite(402, 0, VIEW),
            ],
            "",
        ),
    ] {
        let mut all = vec![overwrite(GUILD, 0, VIEW)];
        all.extend(overwrites);
        let result = check((200, channel(CHANNEL, &all)), (200, all_roles(&[]))).await;
        assert_eq!(said(result), expected, "{what}");
    }
}

#[tokio::test]
async fn what_a_role_may_do_in_the_whole_server_counts() {
    // The channel says nothing, and everyone sees nothing by default.
    let hidden_server = |changed: &[(u64, u64)]| {
        let mut roles = all_roles(changed);
        roles[0] = role(GUILD, 0);
        roles
    };
    for (changed, expected) in [
        (
            vec![(OFFICER, VIEW), (BOT_ROLE, VIEW), (EXTRA_ROLE, VIEW)],
            "",
        ),
        (vec![(OTHER, VIEW)], "role 806 can see the officer channel"),
        // Administrators see every channel, so that is no reason. For a role that the
        // bot gives out, it is.
        (vec![(OTHER, ADMINISTRATOR)], ""),
        (vec![(MEMBER, ADMINISTRATOR)], AS_MEMBER),
    ] {
        let roles = hidden_server(&changed);
        let result = check((200, channel(CHANNEL, &[])), (200, roles)).await;
        assert_eq!(said(result), expected, "{changed:?}");
    }
}

#[tokio::test]
async fn a_viewer_who_cannot_be_looked_up_is_not_let_in() {
    let hidden = overwrite(GUILD, 0, VIEW);
    let gone = json!({"code": 0, "message": "synthetic"});
    let mut odd = person_overwrite(PERSON, VIEW, 0);
    odd["type"] = json!(2);
    for (overwrite, route) in [
        (overwrite(BOT_ROLE, VIEW, 0), (SELF_LINE, 401, gone)),
        (overwrite(BOT_ROLE, VIEW, 0), (SELF_LINE, 500, json!({}))),
        (
            person_overwrite(PERSON, VIEW, 0),
            (GUILD_LINE, 500, json!({})),
        ),
        (
            person_overwrite(PERSON, VIEW, 0),
            (GUILD_LINE, 200, json!({})),
        ),
        // A kind of setting that this bot does not know.
        (odd, ("nothing", 200, json!({}))),
    ] {
        let what = format!("{overwrite} {route:?}");
        let channel = channel(CHANNEL, &[hidden.clone(), overwrite]);
        let result = check_with((200, channel), (200, all_roles(&[])), vec![route]).await;
        assert!(matches!(result, Err(NotPrivate::Unknown(_))), "{what}");
    }
}
