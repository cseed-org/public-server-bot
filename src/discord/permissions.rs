//! What roles may do and who can see a channel, worked out from Discord's answers.

use serde_json::Value;
use twilight_model::{
    guild::{Member, Permissions},
    id::{Id, marker::GuildMarker},
};

/// What a role that the bot gives out may allow: taking part, and nothing that acts on others.
/// Everything else is refused, whatever the settings say, and so is a permission that Discord
/// adds later.
const ALLOWED: Permissions = Permissions::CREATE_INVITE
    .union(Permissions::ADD_REACTIONS)
    .union(Permissions::STREAM)
    .union(Permissions::VIEW_CHANNEL)
    .union(Permissions::SEND_MESSAGES)
    .union(Permissions::SEND_TTS_MESSAGES)
    .union(Permissions::EMBED_LINKS)
    .union(Permissions::ATTACH_FILES)
    .union(Permissions::READ_MESSAGE_HISTORY)
    .union(Permissions::USE_EXTERNAL_EMOJIS)
    .union(Permissions::CONNECT)
    .union(Permissions::SPEAK)
    .union(Permissions::USE_VAD)
    .union(Permissions::CHANGE_NICKNAME)
    .union(Permissions::USE_SLASH_COMMANDS)
    .union(Permissions::REQUEST_TO_SPEAK)
    .union(Permissions::CREATE_PUBLIC_THREADS)
    .union(Permissions::CREATE_PRIVATE_THREADS)
    .union(Permissions::USE_EXTERNAL_STICKERS)
    .union(Permissions::SEND_MESSAGES_IN_THREADS)
    .union(Permissions::USE_EMBEDDED_ACTIVITIES)
    .union(Permissions::USE_SOUNDBOARD)
    .union(Permissions::USE_EXTERNAL_SOUNDS)
    .union(Permissions::SEND_VOICE_MESSAGES)
    .union(Permissions::SEND_POLLS)
    .union(Permissions::USE_EXTERNAL_APPS);

/// Names the kinds of refused permissions, so that an officer can fix the role.
const REFUSED: [(Permissions, &str); 6] = [
    (
        Permissions::ADMINISTRATOR,
        "the role has the Administrator permission",
    ),
    (
        Permissions::MANAGE_GUILD
            .union(Permissions::MANAGE_ROLES)
            .union(Permissions::MANAGE_CHANNELS)
            .union(Permissions::MANAGE_WEBHOOKS)
            .union(Permissions::VIEW_AUDIT_LOG)
            .union(Permissions::VIEW_GUILD_INSIGHTS)
            .union(Permissions::VIEW_CREATOR_MONETIZATION_ANALYTICS),
        "the role can manage the server, its roles, channels or webhooks, or see its audit log or \
         insights",
    ),
    (
        Permissions::KICK_MEMBERS
            .union(Permissions::BAN_MEMBERS)
            .union(Permissions::MODERATE_MEMBERS)
            .union(Permissions::MANAGE_NICKNAMES),
        "the role can kick, ban, time out or rename members",
    ),
    (
        Permissions::MANAGE_MESSAGES
            .union(Permissions::MANAGE_THREADS)
            .union(Permissions::PIN_MESSAGES)
            .union(Permissions::BYPASS_SLOWMODE)
            .union(Permissions::MENTION_EVERYONE),
        "the role can manage or pin messages, manage threads, bypass slowmode or mention everyone",
    ),
    (
        Permissions::MUTE_MEMBERS
            .union(Permissions::DEAFEN_MEMBERS)
            .union(Permissions::MOVE_MEMBERS)
            .union(Permissions::PRIORITY_SPEAKER),
        "the role can mute, deafen or move members, or is a priority speaker",
    ),
    (
        Permissions::MANAGE_EVENTS
            .union(Permissions::CREATE_EVENTS)
            .union(Permissions::MANAGE_GUILD_EXPRESSIONS)
            .union(Permissions::CREATE_GUILD_EXPRESSIONS),
        "the role can create or manage events, emoji, stickers or sounds",
    ),
];

/// `None` when a role with these permissions may be given out. Takes the raw number, because the
/// library drops permissions that it does not know.
pub(super) fn refusal(permissions: u64) -> Option<&'static str> {
    if permissions & !ALLOWED.bits() == 0 {
        return None;
    }
    let known = REFUSED
        .iter()
        .find(|(kind, _)| permissions & kind.bits() != 0);
    Some(known.map_or(UNKNOWN_PERMISSION, |(_, reason)| reason))
}

pub(super) const UNKNOWN_PERMISSION: &str = "the role has a permission that this bot does not know";

/// Permissions as Discord sends them. Wider than today's, so that a new one does not hide others.
pub(super) fn bits(value: &Value) -> Option<u128> {
    value.as_str()?.parse().ok()
}

/// Whether a role has any of these permissions in the whole server.
pub(super) fn has(role: &Value, any: Permissions) -> Option<bool> {
    Some(bits(&role["permissions"])? & u128::from(any.bits()) != 0)
}

/// Whether someone whose only role is `role` can see a channel, worked out as Discord documents it.
/// `None` if something needed for that cannot be read. `everyone` is the role that all have.
///
/// This also covers people with several of the roles: if they can see it, one of the roles alone
/// is enough. A category's settings do not count: Discord copies them to the channel if they apply.
pub(super) fn can_view(
    roles: &[Value],
    overwrites: &[Value],
    everyone: &str,
    role: &str,
) -> Option<bool> {
    let find = |all: &[Value], id: &str| all.iter().find(|one| one["id"] == id).cloned();
    let base = bits(&find(roles, everyone)?["permissions"])?;
    let Some(own) = find(roles, role) else {
        // Nobody has a role that does not exist.
        return Some(false);
    };
    let all = base | bits(&own["permissions"])?;
    // Administrators see every channel, whatever its settings say.
    if all & u128::from(Permissions::ADMINISTRATOR.bits()) != 0 {
        return Some(true);
    }
    let view = u128::from(Permissions::VIEW_CHANNEL.bits());
    let mut can = all & view != 0;
    // First what the channel says about everyone, then about the role. Allowing beats denying.
    for id in [everyone, role] {
        if let Some(overwrite) = find(overwrites, id) {
            can &= bits(&overwrite["deny"])? & view == 0;
            can |= bits(&overwrite["allow"])? & view != 0;
        }
    }
    Some(can)
}

/// What the bot may do in a channel. Wider than today's permissions, like the check of a role.
pub(super) fn allowed(
    channel: &Value,
    roles: &[Value],
    bot: &Member,
    guild: Id<GuildMarker>,
) -> u128 {
    let raw = |value: &Value| value.as_str().and_then(|raw| raw.parse().ok()).unwrap_or(0);
    let is = |value: &Value, id: String| value["id"].as_str() == Some(id.as_str());
    let everyone = |value: &Value| is(value, guild.to_string());
    let own_role = |value: &Value| bot.roles.iter().any(|role| is(value, role.to_string()));
    let of_roles: u128 = roles
        .iter()
        .filter(|role| everyone(role) || own_role(role))
        .fold(0, |all, role| all | raw(&role["permissions"]));
    if of_roles & u128::from(Permissions::ADMINISTRATOR.bits()) != 0 {
        return u128::MAX;
    }
    // Discord applies the channel's own settings in this order: for everyone, for all the bot's
    // roles together, and for the bot itself.
    let settings = channel["permission_overwrites"].as_array();
    let settings = settings.map_or(&[][..], Vec::as_slice);
    let apply = |before: u128, chosen: &dyn Fn(&Value) -> bool| {
        let chosen: Vec<_> = settings.iter().filter(|one| chosen(one)).collect();
        let denied: u128 = chosen.iter().fold(0, |all, one| all | raw(&one["deny"]));
        let allowed: u128 = chosen.iter().fold(0, |all, one| all | raw(&one["allow"]));
        before & !denied | allowed
    };
    let with_everyone = apply(of_roles, &everyone);
    let with_roles = apply(with_everyone, &own_role);
    apply(with_roles, &|one| is(one, bot.user.id.to_string()))
}
