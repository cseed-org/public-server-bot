//! Discord payloads as JSON, for the fake servers and for building model types.

use super::{BOT, CHANNEL, GUILD, PERSON};
use serde_json::{Value, json};
use twilight_model::{application::interaction::Interaction, guild::Member};

const TIME: &str = "2026-01-01T00:00:00.000000+00:00";

#[must_use]
pub fn user(id: u64, bot: bool) -> Value {
    json!({
        "id": id.to_string(),
        "username": format!("user-{id}"),
        "discriminator": "0",
        "global_name": null,
        "avatar": null,
        "bot": bot,
        "mfa_enabled": false,
        "public_flags": 0,
    })
}

/// A message from a person in the test channel, naming these users in `mentions`.
#[must_use]
pub fn message(content: &str, mentions: &[u64]) -> Value {
    let mentions: Vec<_> = mentions.iter().map(|id| user(*id, *id == BOT)).collect();
    json!({
        "id": "500",
        "type": 0,
        "guild_id": GUILD.to_string(),
        "channel_id": CHANNEL.to_string(),
        "author": user(PERSON, false),
        "content": content,
        "timestamp": TIME,
        "edited_timestamp": null,
        "tts": false,
        "mention_everyone": false,
        "mentions": mentions,
        "mention_roles": [],
        "attachments": [],
        "embeds": [],
        "pinned": false,
    })
}

/// A server member who finished join screening.
#[must_use]
pub fn member_json(id: u64, roles: &[u64]) -> Value {
    let roles: Vec<_> = roles.iter().map(u64::to_string).collect();
    json!({
        "guild_id": GUILD.to_string(),
        "user": user(id, false),
        "nick": null,
        "avatar": null,
        "banner": null,
        "roles": roles,
        "joined_at": TIME,
        "premium_since": null,
        "communication_disabled_until": null,
        "deaf": false,
        "mute": false,
        "pending": false,
        "flags": 0,
    })
}

#[must_use]
pub fn member(id: u64, roles: &[u64]) -> Member {
    serde_json::from_value(member_json(id, roles)).unwrap()
}

#[must_use]
pub fn role(id: u64, permissions: u64) -> Value {
    json!({
        "id": id.to_string(),
        "name": format!("role-{id}"),
        "color": 0,
        "colors": {"primary_color": 0, "secondary_color": null, "tertiary_color": null},
        "hoist": false,
        "position": 1,
        "permissions": permissions.to_string(),
        "managed": false,
        "mentionable": false,
        "flags": 0,
    })
}

/// A text channel of the server. `overwrites` come from [`overwrite`].
#[must_use]
pub fn channel(id: u64, overwrites: &[Value]) -> Value {
    json!({
        "id": id.to_string(),
        "type": 0,
        "guild_id": GUILD.to_string(),
        "name": format!("channel-{id}"),
        "position": 1,
        "permission_overwrites": overwrites,
        "parent_id": "350",
    })
}

/// What a channel allows and denies one role.
#[must_use]
pub fn overwrite(role: u64, allow: u64, deny: u64) -> Value {
    json!({
        "id": role.to_string(),
        "type": 0,
        "allow": allow.to_string(),
        "deny": deny.to_string(),
    })
}

/// The same for one person.
#[must_use]
pub fn person_overwrite(person: u64, allow: u64, deny: u64) -> Value {
    let mut overwrite = overwrite(person, allow, deny);
    overwrite["type"] = json!(1);
    overwrite
}

/// A button press: in the server when `in_server`, else in a DM, where no member is included.
#[must_use]
pub fn button_json(custom_id: &str, in_server: bool) -> Value {
    let mut press = json!({
        "id": "700",
        "application_id": "101",
        "type": 3,
        "version": 1,
        "token": "synthetic-interaction-token",
        "channel_id": CHANNEL.to_string(),
        "channel": {"id": CHANNEL.to_string(), "type": if in_server { 0 } else { 1 }},
        "message": message("", &[]),
        "data": {"custom_id": custom_id, "component_type": 2},
        "entitlements": [],
        "authorizing_integration_owners": {},
        "attachment_size_limit": 10_485_760,
        "locale": "en-US",
    });
    if in_server {
        press["guild_id"] = json!(GUILD.to_string());
        press["member"] = member_json(PERSON, &[]);
        press["member"]["permissions"] = json!("0");
    } else {
        press["user"] = user(PERSON, false);
    }
    press
}

#[must_use]
pub fn button(custom_id: &str, in_server: bool) -> Interaction {
    serde_json::from_value(button_json(custom_id, in_server)).unwrap()
}

/// A slash command without options, used in the server.
#[must_use]
pub fn command_json(name: &str) -> Value {
    let mut command = button_json("", true);
    command["type"] = json!(2);
    command["data"] = json!({"id": "900", "name": name, "type": 1});
    command
}

#[must_use]
pub fn command(name: &str) -> Interaction {
    serde_json::from_value(command_json(name)).unwrap()
}

/// The bot's own application. `flags` are the portal's settings.
#[must_use]
pub fn application(flags: u64) -> Value {
    json!({
        "id": "101",
        "name": "synthetic",
        "icon": null,
        "description": "",
        "bot_public": false,
        "bot_require_code_grant": false,
        "verify_key": "",
        "team": null,
        "flags": flags,
    })
}

/// A sent form. `fields` are the text inputs' `custom_id`s and values.
#[must_use]
pub fn form_json(custom_id: &str, fields: &[(&str, &str)]) -> Value {
    let rows: Vec<_> = fields
        .iter()
        .map(|(id, value)| {
            let input = json!({"type": 4, "id": 2, "custom_id": id, "value": value});
            json!({"type": 1, "id": 1, "components": [input]})
        })
        .collect();
    let mut form = button_json(custom_id, true);
    form["type"] = json!(5);
    form["data"] = json!({"custom_id": custom_id, "components": rows});
    form
}

#[must_use]
pub fn form(custom_id: &str, fields: &[(&str, &str)]) -> Interaction {
    serde_json::from_value(form_json(custom_id, fields)).unwrap()
}

/// The test server, as sent when the bot connects.
#[must_use]
pub fn guild() -> Value {
    json!({
        "id": GUILD.to_string(),
        "name": "Synthetic server",
        "icon": null,
        "splash": null,
        "discovery_splash": null,
        "banner": null,
        "description": null,
        "owner_id": PERSON.to_string(),
        "application_id": null,
        "afk_channel_id": null,
        "afk_timeout": 300,
        "system_channel_id": null,
        "system_channel_flags": 0,
        "rules_channel_id": null,
        "public_updates_channel_id": null,
        "safety_alerts_channel_id": null,
        "verification_level": 1,
        "default_message_notifications": 1,
        "explicit_content_filter": 0,
        "mfa_level": 0,
        "nsfw_level": 0,
        "premium_tier": 0,
        "premium_subscription_count": 0,
        "premium_progress_bar_enabled": false,
        "preferred_locale": "en-US",
        "vanity_url_code": null,
        "features": [],
        "roles": [],
        "emojis": [],
        "stickers": [],
        "channels": [],
        "threads": [],
        "members": [],
        "presences": [],
        "voice_states": [],
        "stage_instances": [],
        "guild_scheduled_events": [],
        "large": false,
        "member_count": 2,
        "joined_at": TIME,
        "unavailable": false,
    })
}
