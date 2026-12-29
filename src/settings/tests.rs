//! The rules for one answer of the dashboard, against a fake dashboard and a fake Discord.

use super::*;
use crate::{
    services::FakeAddresses,
    testing::{
        BOT, Effect, FakeClock, Fakes, GUILD, Logs, TOKEN,
        http::FakeHttp,
        payloads::{channel, member_json, overwrite, role, user},
    },
};
use serde_json::json;
use std::{collections::HashMap, fs, path::Path};
use tempfile::TempDir;
use tracing::Level;

const URL: &str = "https://dashboard.example.com";
const VIEW: u64 = 1 << 10;
const SEND: u64 = 1 << 11;
const READ_HISTORY: u64 = 1 << 16;
const PUBLIC_THREADS: u64 = 1 << 35;
const SEND_IN_THREADS: u64 = 1 << 38;
const MANAGE_ROLES: u64 = 1 << 28;
const ADMINISTRATOR: u64 = 1 << 3;

// From the files.
const MEMBER: u64 = 801;
const BUILDER: u64 = 802;
const MENTOR: u64 = 803;
const OFFICER: u64 = 804;
const CHANNEL_ID: u64 = 300;
const BOT_ROLE: u64 = 805;
// From the dashboard, which takes only IDs of a real length.
const NEW_MEMBER: u64 = 10_000_000_000_000_001;
const POWERFUL: u64 = 10_000_000_000_000_002;
const TOO_HIGH: u64 = 10_000_000_000_000_003;
const MANAGED: u64 = 10_000_000_000_000_004;
const NEW_CHANNEL: u64 = 10_000_000_000_000_005;
const OPEN_CHANNEL: u64 = 10_000_000_000_000_006;

/// Like the officer channel, but the bot cannot post there.
const SILENT_CHANNEL: u64 = 10_000_000_000_000_007;
/// Only officers can see it.
const HIDDEN_CHANNEL: u64 = 10_000_000_000_000_008;
/// In another server that the bot is in too.
const FOREIGN_CHANNEL: u64 = 10_000_000_000_000_009;
const THREAD: u64 = 10_000_000_000_000_010;
/// Harmless roles.
const SPARE: [u64; 7] = [
    10_000_000_000_000_021,
    10_000_000_000_000_022,
    10_000_000_000_000_023,
    10_000_000_000_000_024,
    10_000_000_000_000_025,
    10_000_000_000_000_026,
    10_000_000_000_000_027,
];
/// There is nothing with this ID.
const GONE: u64 = 10_000_000_000_000_011;

struct Rig {
    files: Files,
    services: Services,
    store: Store,
    dashboard: FakeHttp,
    discord: FakeHttp,
    _dir: TempDir,
}

fn private_channel(id: u64) -> Value {
    let (all, officer) = (overwrite(GUILD, 0, VIEW), overwrite(OFFICER, VIEW, 0));
    channel(id, &[all, officer, overwrite(BOT_ROLE, VIEW, 0)])
}

/// The server's roles. The bot may do what everyone may, and give out roles.
fn server_roles() -> Value {
    let mut bot = role(BOT_ROLE, MANAGE_ROLES);
    bot["position"] = json!(5);
    // Discord made this role for the bot.
    bot["tags"] = json!({"bot_id": BOT.to_string()});
    let mut high = role(TOO_HIGH, 0);
    high["position"] = json!(9);
    let mut managed = role(MANAGED, 0);
    managed["managed"] = json!(true);
    let everyone = VIEW | SEND | READ_HISTORY | PUBLIC_THREADS | SEND_IN_THREADS;
    let mut roles = vec![role(GUILD, everyone), bot, high, managed];
    roles.push(role(POWERFUL, ADMINISTRATOR));
    roles.extend(SPARE.map(|id| role(id, 0)));
    roles.extend([MEMBER, BUILDER, MENTOR, OFFICER, NEW_MEMBER].map(|id| role(id, 0)));
    json!(roles)
}

async fn discord() -> FakeHttp {
    let silent = [
        overwrite(GUILD, 0, VIEW | SEND),
        overwrite(OFFICER, VIEW | SEND, 0),
        overwrite(BOT_ROLE, VIEW, 0),
    ];
    let hidden = [overwrite(GUILD, 0, VIEW), overwrite(OFFICER, VIEW, 0)];
    let mut foreign = private_channel(FOREIGN_CHANNEL);
    foreign["guild_id"] = json!("201");
    let mut thread = channel(THREAD, &[]);
    thread["type"] = json!(11);
    let bot = member_json(BOT, &[BOT_ROLE]);
    FakeHttp::start(vec![
        ("GET /api/v10/users/@me", 200, user(BOT, true)),
        ("GET /api/v10/guilds/200/roles", 200, server_roles()),
        ("GET /api/v10/guilds/200/members/100", 200, bot),
        ("channels/300", 200, private_channel(CHANNEL_ID)),
        (
            "channels/10000000000000005",
            200,
            private_channel(NEW_CHANNEL),
        ),
        (
            "channels/10000000000000006",
            200,
            channel(OPEN_CHANNEL, &[]),
        ),
        (
            "channels/10000000000000007",
            200,
            channel(SILENT_CHANNEL, &silent),
        ),
        (
            "channels/10000000000000008",
            200,
            channel(HIDDEN_CHANNEL, &hidden),
        ),
        ("channels/10000000000000009", 200, foreign),
        ("channels/10000000000000010", 200, thread),
    ])
    .await
}

fn files(dir: &Path, extra: &[(&str, &str)]) -> Files {
    let mut settings = HashMap::new();
    for (name, value) in [
        ("DISCORD_TOKEN_FILE", TOKEN),
        ("ROLES_DASHBOARD_TOKEN_FILE", "synthetic-dashboard-token"),
        ("ROLES_ACCESS_ID_FILE", "synthetic-access-id"),
        ("ROLES_ACCESS_SECRET_FILE", "synthetic-access-secret"),
    ] {
        fs::write(dir.join(name), value).unwrap();
        let path = dir.join(name).to_str().unwrap().to_owned();
        settings.insert(name.to_owned(), path);
    }
    let ids = [
        ("DISCORD_GUILD_ID", GUILD),
        ("ROLES_MEMBER_ID", MEMBER),
        ("ROLES_BUILDER_ID", BUILDER),
        ("ROLES_MENTOR_ID", MENTOR),
        ("ROLES_OFFICER_ID", OFFICER),
        ("ROLES_OFFICER_CHANNEL_ID", CHANNEL_ID),
    ];
    settings.extend(ids.map(|(name, id)| (name.to_owned(), id.to_string())));
    settings.insert("ROLES_DASHBOARD_URL".into(), URL.into());
    let extra = extra.iter();
    settings.extend(extra.map(|(name, value)| ((*name).to_owned(), (*value).to_owned())));
    Arc::new(move |name| settings.get(name).cloned())
}

impl Rig {
    async fn new(extra: &[(&str, &str)]) -> Self {
        crate::outbound::install_tls();
        let dir = tempfile::tempdir().unwrap();
        let (dashboard, discord) = (FakeHttp::start(vec![]).await, discord().await);
        Self {
            files: files(dir.path(), extra),
            services: Services {
                fakes: Some(FakeAddresses {
                    gateway_url: String::new(),
                    discord_host: discord.host.clone(),
                    urls: vec![(URL.into(), dashboard.url.clone())],
                }),
                ..Services::default()
            },
            store: Store::open(&dir.path().join("bot.sqlite3")).unwrap(),
            dashboard,
            discord,
            _dir: dir,
        }
    }

    /// As after a start.
    async fn follower(&self) -> Follower {
        let (_, registry) = Config::load_with(&*self.files, self.services.clone()).unwrap();
        let (files, services) = (self.files.clone(), self.services.clone());
        let dashboard = registry.dashboard.unwrap();
        Follower::load(files, services, dashboard, self.store.clone())
            .await
            .unwrap()
    }

    fn save(&self, revision: i64, settings: Value) {
        self.answer(200, json!({"revision": revision, "settings": settings}));
    }

    fn answer(&self, status: u16, body: Value) {
        self.dashboard
            .answer(("GET /api/bot/settings", status, body));
    }
}

fn practice(follower: &Follower) -> bool {
    follower.settings().unwrap().0.practice_mode
}

fn fits(follower: &Follower) -> bool {
    follower.settings().unwrap().0.settings_fit
}

fn officer_channel(follower: &Follower) -> u64 {
    follower
        .settings()
        .unwrap()
        .1
        .officer_channel
        .unwrap()
        .get()
}

fn refused_field(follower: &Follower) -> &'static str {
    follower.refused.as_ref().unwrap().1.field
}

const OFF: &[(&str, &str)] = &[("PRACTICE_MODE", "false")];

#[tokio::test]
async fn a_good_revision_wins_over_the_files_and_outlives_the_dashboard() {
    let rig = Rig::new(OFF).await;
    let mut follower = rig.follower().await;
    assert!(!practice(&follower));
    assert_eq!(officer_channel(&follower), CHANNEL_ID);
    rig.save(
        3,
        json!({
            "memberRoleId": NEW_MEMBER.to_string(),
            "officerChannelId": NEW_CHANNEL.to_string(),
            "practiceMode": true,
            "builderRoleId": null,
            "somethingNew": {"a": 1},
        }),
    );
    assert!(follower.check().await);
    assert!(!follower.check().await, "it is the same revision");
    let request = rig.dashboard.matching("/api/bot/settings").remove(0);
    assert!(request.headers.contains("bearer synthetic-dashboard-token"));
    assert!(request.headers.contains("synthetic-access-secret"));

    // The next start, without the dashboard.
    rig.answer(503, json!({}));
    let mut follower = rig.follower().await;
    assert!(!follower.check().await);
    assert!(practice(&follower));
    assert_eq!(officer_channel(&follower), NEW_CHANNEL);
    let get = follower.chosen.as_ref().unwrap().over(&rig.files);
    let read = |name: &str| get(name).unwrap_or_default();
    assert_eq!(read("ROLES_MEMBER_ID"), NEW_MEMBER.to_string());
    assert_eq!(read("ROLES_BUILDER_ID"), BUILDER.to_string());
    // Verification is not set up in the files.
    assert_eq!(read("VERIFICATION_MEMBER_ROLE_ID"), "");
}

#[tokio::test]
async fn going_back_to_setup_and_a_restored_dashboard_count_as_changes() {
    let rig = Rig::new(OFF).await;
    let mut follower = rig.follower().await;
    for (revision, settings, expected) in [
        (8, json!({"practiceMode": true}), true),
        (9, json!({}), false),
        (10, json!({"practiceMode": true}), true),
        // A backup from before revision 10.
        (9, json!({}), false),
    ] {
        rig.save(revision, settings);
        assert!(follower.check().await, "{revision}");
        assert_eq!(practice(&follower), expected, "{revision}");
        assert_eq!(practice(&rig.follower().await), expected, "{revision}");
    }
}

#[tokio::test]
async fn an_answer_that_is_not_clear_changes_nothing() {
    let rig = Rig::new(&[("PRACTICE_MODE", "true")]).await;
    let mut follower = rig.follower().await;
    let off = json!({"practiceMode": false});
    for (status, body) in [
        (404, json!({"code": 0})),
        (500, json!({"revision": 5, "settings": off})),
        (302, Value::Null),
        (401, json!({"error": {"code": "unauthorized"}})),
        (403, json!({"error": {"code": "forbidden"}})),
        (403, json!("Cloudflare Access")),
        // Nothing, where a page of Cloudflare Access is no JSON either.
        (200, Value::Null),
        (200, json!([])),
        (200, json!({"settings": off})),
        (200, json!({"revision": "5", "settings": off})),
        (200, json!({"revision": -5, "settings": off})),
        (200, json!({"revision": 5.5, "settings": off})),
        (200, json!({"revision": 5})),
        (200, json!({"revision": 5, "settings": null})),
        (200, json!({"revision": 5, "settings": [off]})),
        (200, json!({"revision": 0, "settings": null})),
    ] {
        rig.answer(status, body.clone());
        assert!(!follower.check().await, "{status} {body}");
        assert!(practice(&follower), "{status} {body}");
        assert_eq!(follower.refused, None, "{status} {body}");
    }
    assert_eq!(rig.discord.requests().len(), 0);
}

#[tokio::test]
async fn practice_mode_is_off_only_after_a_clear_false() {
    let rig = Rig::new(&[]).await;
    let mut follower = rig.follower().await;
    let odd = [json!("false"), json!(0), json!(""), json!([]), json!({})];
    for (revision, value) in (1..).zip(odd) {
        rig.save(revision, json!({"practiceMode": value}));
        assert!(!follower.check().await, "{value}");
        assert_eq!(refused_field(&follower), "practiceMode");
        assert!(practice(&follower), "{value}");
    }
    for (revision, settings) in [(20, json!({})), (21, json!({"practiceMode": null}))] {
        rig.save(revision, settings);
        assert!(follower.check().await);
        assert!(practice(&follower), "the files do not turn it off");
    }
    rig.save(22, json!({"practiceMode": false}));
    assert!(follower.check().await);
    assert!(!practice(&follower));
}

#[tokio::test]
async fn a_bad_field_refuses_the_whole_revision_and_is_named() {
    let rig = Rig::new(&[]).await;
    let mut follower = rig.follower().await;
    let id = |id: u64| id.to_string();
    let long = "1".repeat(20);
    for (revision, (field, value)) in (1..).zip([
        // Its form.
        ("memberRoleId", json!(NEW_MEMBER)),
        ("memberRoleId", json!("+10000000000000001")),
        ("memberRoleId", json!("801")),
        ("memberRoleId", json!("")),
        ("officerChannelId", json!("99999999999999999999")),
        ("officerChannelViewerIds", json!(id(NEW_MEMBER))),
        ("mentionChannelIds", json!([id(NEW_CHANNEL), "x"])),
        (
            "mentionChannelIds",
            json!([format!("{NEW_CHANNEL},{long}")]),
        ),
        // The same checks as for the files.
        ("officerChannelViewerIds", json!([id(NEW_MEMBER)])),
        // Discord.
        ("memberRoleId", json!(id(POWERFUL))),
        ("builderRoleId", json!(id(TOO_HIGH))),
        ("mentorRoleId", json!(id(MANAGED))),
        ("mentorRoleId", json!(id(NEW_CHANNEL))),
        ("officerChannelId", json!(id(OPEN_CHANNEL))),
        ("memberRoleId", json!(id(GONE))),
        ("officerRoleId", json!(id(GONE))),
        ("officerChannelId", json!(id(GONE))),
        ("officerChannelId", json!(id(FOREIGN_CHANNEL))),
        ("officerChannelId", json!(id(HIDDEN_CHANNEL))),
        ("officerChannelId", json!(id(SILENT_CHANNEL))),
        // One bad channel among good ones.
        ("mentionChannelIds", json!([id(OPEN_CHANNEL), id(GONE)])),
        ("mentionChannelIds", json!([id(FOREIGN_CHANNEL)])),
        ("mentionChannelIds", json!([id(HIDDEN_CHANNEL)])),
        ("mentionChannelIds", json!([id(THREAD)])),
    ]) {
        let mut settings = json!({"practiceMode": false, "memberRoleId": id(NEW_MEMBER)});
        settings[field] = value.clone();
        rig.save(revision, settings);
        assert!(!follower.check().await, "{field} {value}");
        assert_eq!(refused_field(&follower), field, "{value}");
        assert!(practice(&follower), "a part of it was used: {field}");
    }
    assert_eq!(rig.follower().await.revision, 0);

    // One role twice, together with the files.
    let rig = Rig::new(&[("ROLES_BUILDER_ID", "10000000000000001")]).await;
    let mut follower = rig.follower().await;
    rig.save(1, json!({"memberRoleId": id(NEW_MEMBER)}));
    assert!(!follower.check().await);
    assert_eq!(refused_field(&follower), "officerRoleId");
}

#[tokio::test]
async fn silence_from_discord_decides_nothing() {
    let rig = Rig::new(&[]).await;
    let mut follower = rig.follower().await;
    rig.save(1, json!({"mentionChannelIds": [OPEN_CHANNEL.to_string()]}));
    // Down, and a token that Discord refuses: no field is at fault. The Discord library itself waits
    // and asks again after too many requests.
    for status in [503, 401] {
        for (line, body) in [
            ("guilds/200/roles", server_roles()),
            ("members/100", member_json(BOT, &[BOT_ROLE])),
            ("channels/300", private_channel(CHANNEL_ID)),
            ("channels/10000000000000006", channel(OPEN_CHANNEL, &[])),
        ] {
            rig.discord.answer((line, status, json!({})));
            assert!(!follower.check().await, "{status} {line}");
            assert_eq!(follower.refused, None, "{status} {line}");
            rig.discord.answer((line, 200, body));
        }
    }
    assert!(follower.check().await);
    let (_, registry) = follower.settings().unwrap();
    let names: Vec<_> = registry.features.iter().map(|one| one.name()).collect();
    assert_eq!(names, ["roles", "mentions"]);
}

#[tokio::test]
async fn officers_hear_once_about_each_refused_revision() {
    let rig = Rig::new(&[]).await;
    let (logs, _guard) = Logs::collect(Level::INFO);
    let fakes = Fakes::new();
    let notices = || {
        let effects = fakes.world.effects().into_iter();
        let texts = effects.filter_map(|effect| match effect {
            Effect::OfficerNotice(message) => Some(message.text),
            _ => None,
        });
        texts.collect::<Vec<_>>()
    };
    let mut follower = rig.follower().await;
    let bad = json!({"memberRoleId": POWERFUL.to_string()});
    rig.save(4, bad.clone());
    follower.check().await;
    fakes
        .world
        .fail_with(Some(SendError::Temporary("synthetic: held back")));
    assert!(follower.tell(&fakes.context).await, "not told yet");
    fakes.world.fail_with(None);
    let before = notices().len();
    assert!(!follower.tell(&fakes.context).await);
    // Again, and after a restart.
    follower.check().await;
    follower.tell(&fakes.context).await;
    let mut follower = rig.follower().await;
    follower.check().await;
    follower.tell(&fakes.context).await;
    let told = notices();
    assert_eq!(told.len(), before + 1, "{told:?}");
    let last = told.last().unwrap();
    assert!(last.contains("revision 4"), "{last}");
    assert!(last.contains("**Member role** cannot be used"), "{last}");
    assert!(last.contains("Administrator permission"), "{last}");
    // One for each start.
    let logs = logs.text();
    assert_eq!(logs.matches("revision 4 is refused").count(), 2, "{logs}");
    assert!(logs.contains("memberRoleId cannot be used"), "{logs}");
    assert!(!logs.contains("synthetic-"), "{logs}");

    rig.save(5, bad.clone());
    follower.check().await;
    follower.tell(&fakes.context).await;
    assert_eq!(notices().len(), before + 2);
    // The next one is good.
    rig.save(6, json!({}));
    assert!(follower.check().await);
    assert!(!follower.tell(&fakes.context).await);
    assert_eq!(notices().len(), before + 2);
    // Another one with a number that was refused before.
    rig.save(5, bad);
    follower.check().await;
    follower.tell(&fakes.context).await;
    assert_eq!(notices().len(), before + 3);
}

#[tokio::test]
async fn saved_settings_that_no_longer_fit_leave_practice_mode_on() {
    let mut rig = Rig::new(OFF).await;
    let mut follower = rig.follower().await;
    let new_member = NEW_MEMBER.to_string();
    let settings = json!({"memberRoleId": new_member, "practiceMode": false});
    rig.save(2, settings);
    assert!(follower.check().await);
    // Someone gives the same role another purpose in the files.
    let builder = [("ROLES_BUILDER_ID", new_member.as_str()), OFF[0]];
    rig.files = files(rig._dir.path(), &builder);
    let mut follower = rig.follower().await;
    assert!(practice(&follower));
    assert!(!fits(&follower), "the bot has to be unhealthy");
    // The dashboard sees what the bot runs with instead.
    follower.report().await;
    let report = reports(&rig).remove(0);
    assert_eq!(report["appliedRevision"], 2);
    let (in_use, setup) = (&report["settings"], &report["setupSettings"]);
    assert_eq!(in_use["memberRoleId"], MEMBER.to_string());
    assert_eq!(in_use["builderRoleId"], new_member);
    assert_eq!(in_use["practiceMode"], true);
    assert_eq!(setup["practiceMode"], false);
    assert!(!follower.check().await);
    assert_eq!(refused_field(&follower), "officerRoleId");
    // The same revision counts again once it fits.
    rig.files = files(rig._dir.path(), OFF);
    let follower = rig.follower().await;
    assert!(!practice(&follower) && fits(&follower));

    let damage = "UPDATE settings_dashboard SET settings = '{\"practiceMode\": 0}'";
    rig.store
        .call(move |db| db.execute(damage, []))
        .await
        .unwrap();
    let mut follower = rig.follower().await;
    assert!(practice(&follower));
    assert!(follower.check().await, "the dashboard still has it");
    assert!(!practice(&follower));
}

#[tokio::test]
async fn lists_and_verification_follow_the_dashboard() {
    let verification = [
        ("VERIFICATION_MEMBER_ROLE_ID", "801"),
        ("VERIFICATION_OFFICER_ROLE_ID", "804"),
        ("MENTIONS_CHANNEL_IDS", "300"),
        ("ROLES_OFFICER_CHANNEL_VIEWERS", "806"),
    ];
    let settings = |value: Value| Chosen::parse(value.as_object().unwrap()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let files = files(dir.path(), &verification);
    let ids = json!([NEW_CHANNEL.to_string(), OPEN_CHANNEL.to_string()]);
    let get = settings(json!({
        "memberRoleId": NEW_MEMBER.to_string(),
        "officerRoleId": MANAGED.to_string(),
        "mentionChannelIds": ids,
        "officerChannelViewerIds": [],
    }))
    .over(&files);
    let read = |name: &str| get(name).unwrap();
    for name in ["VERIFICATION_MEMBER_ROLE_ID", "ROLES_MEMBER_ID"] {
        assert_eq!(read(name), NEW_MEMBER.to_string());
    }
    for name in ["VERIFICATION_OFFICER_ROLE_ID", "ROLES_OFFICER_ID"] {
        assert_eq!(read(name), MANAGED.to_string());
    }
    let two = format!("{NEW_CHANNEL},{OPEN_CHANNEL}");
    assert_eq!(read("MENTIONS_CHANNEL_IDS"), two);
    // An empty list means none. A missing one means the files'.
    assert_eq!(read("ROLES_OFFICER_CHANNEL_VIEWERS"), "");
    let get = settings(json!({})).over(&files);
    assert_eq!(get("ROLES_OFFICER_CHANNEL_VIEWERS").unwrap(), "806");
    assert_eq!(get("MENTIONS_CHANNEL_IDS").unwrap(), "300");
}

#[tokio::test]
async fn a_database_belongs_to_one_server() {
    let rig = Rig::new(&[]).await;
    assert!(claim(&rig.store, Id::new(GUILD)).await.unwrap());
    assert!(claim(&rig.store, Id::new(GUILD)).await.unwrap());
    assert!(!claim(&rig.store, Id::new(201)).await.unwrap());
}

/// Runs the bot with these files. It must log this, and then wait, unhealthy and without Discord:
/// Docker would restart a bot that exits, again and again.
async fn assert_does_not_start(rig: &Rig, files: &Files, reason: &str) {
    let (logs, _guard) = Logs::collect(Level::INFO);
    let path = |name: &str| rig._dir.path().join(name);
    let database = path("bot.sqlite3").to_str().unwrap().to_owned();
    let health = path("health").to_str().unwrap().to_owned();
    let own = files.clone();
    let files: Files = Arc::new(move |name| match name {
        "DATABASE_FILE" => Some(database.clone()),
        "HEALTH_FILE" => Some(health.clone()),
        _ => own(name),
    });
    let (config, registry) = Config::load_with(&*files, rig.services.clone()).unwrap();
    let asked = rig.discord.requests().len();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let running = tokio::spawn(crate::app::run(config, registry, files, vec![], async {
        let _ = stopped.await;
    }));
    crate::testing::until(|| logs.text().contains(reason)).await;
    assert!(!running.is_finished());
    assert!(!crate::health::is_healthy(&path("health")));
    stop.send(()).unwrap();
    let code = running.await.unwrap();
    assert_eq!(
        format!("{code:?}"),
        format!("{:?}", std::process::ExitCode::FAILURE)
    );
    assert_eq!(rig.discord.requests().len(), asked);
}

#[tokio::test]
async fn the_database_of_another_server_is_not_used() {
    let rig = Rig::new(&[]).await;
    claim(&rig.store, Id::new(201)).await.unwrap();
    assert_does_not_start(&rig, &rig.files, "belongs to another server").await;
    assert_eq!(rig.dashboard.requests().len(), 0);
}

/// Practice mode is off in the files, and what is wrong has nothing to do with it.
#[tokio::test]
async fn turning_practice_mode_on_does_not_wait_for_the_rest() {
    let open = channel(CHANNEL_ID, &[]);
    let powerful = json!({"practiceMode": true, "memberRoleId": POWERFUL.to_string()});
    let malformed = json!({"practiceMode": true, "memberRoleId": 5});
    let only = json!({"practiceMode": true});
    for (what, settings, discord) in [
        ("a refused role", powerful, None),
        ("a malformed role", malformed, None),
        (
            "an open channel",
            only.clone(),
            Some(("channels/300", 200, open)),
        ),
        (
            "no Discord",
            only,
            Some(("guilds/200/roles", 503, json!({}))),
        ),
    ] {
        let rig = Rig::new(OFF).await;
        if let Some(answer) = discord {
            rig.discord.answer(answer);
        }
        let mut follower = rig.follower().await;
        assert!(!practice(&follower));
        rig.save(8, settings);
        assert!(follower.check().await, "it has to restart: {what}");
        assert!(practice(&follower), "{what}");
        assert_eq!(follower.revision, 0, "the rest was not accepted: {what}");
        assert!(!follower.check().await, "it restarts once: {what}");

        // It outlasts a restart without the dashboard.
        rig.answer(503, json!({}));
        let mut follower = rig.follower().await;
        follower.check().await;
        assert!(practice(&follower), "{what}");
    }
}

/// Or the bot would restart again and again for as long as it is on.
#[tokio::test]
async fn practice_mode_that_is_on_already_needs_no_restart() {
    let rig = Rig::new(OFF).await;
    rig.save(1, json!({"practiceMode": true}));
    assert!(rig.follower().await.check().await);
    let mut restarted = rig.follower().await;
    for _ in 0..3 {
        assert!(!restarted.check().await);
    }
    assert!(practice(&restarted));
}

#[tokio::test]
async fn practice_mode_goes_off_again_only_with_an_accepted_revision() {
    let rig = Rig::new(OFF).await;
    let mut follower = rig.follower().await;
    let bad = POWERFUL.to_string();
    rig.save(1, json!({"practiceMode": false}));
    assert!(follower.check().await);
    rig.save(2, json!({"practiceMode": true, "memberRoleId": bad}));
    assert!(follower.check().await);
    for (revision, settings) in [
        (3, json!({"practiceMode": false, "memberRoleId": bad})),
        (4, json!({"memberRoleId": bad})),
        (5, json!({"practiceMode": null, "memberRoleId": bad})),
    ] {
        rig.save(revision, settings);
        assert!(!follower.check().await, "{revision}");
        assert!(practice(&follower), "{revision}");
        assert!(practice(&rig.follower().await), "{revision}");
    }
    rig.save(6, json!({"practiceMode": false}));
    assert!(follower.check().await);
    assert!(!practice(&follower));

    // The dashboard goes back to what was accepted.
    rig.save(7, json!({"practiceMode": true, "memberRoleId": bad}));
    assert!(follower.check().await);
    rig.save(6, json!({"practiceMode": false}));
    assert!(follower.check().await);
    assert!(!practice(&rig.follower().await));
}

/// After the dashboard's database was restored, its numbers start again from an older one.
#[tokio::test]
async fn a_number_that_was_used_before_can_bring_other_settings() {
    let rig = Rig::new(OFF).await;
    let mut follower = rig.follower().await;
    let channel = NEW_CHANNEL.to_string();
    for (revision, settings, on) in [
        (9, json!({"practiceMode": false}), false),
        (9, json!({"practiceMode": true}), true),
        (
            4,
            json!({"practiceMode": false, "officerChannelId": channel}),
            false,
        ),
    ] {
        rig.save(revision, settings);
        assert!(follower.check().await, "{revision} {on}");
        assert_eq!(practice(&follower), on);
        assert!(!follower.check().await, "it is the same now");
    }
    assert_eq!(officer_channel(&follower), NEW_CHANNEL);
    // By the usual checks.
    rig.save(3, json!({"officerChannelId": OPEN_CHANNEL.to_string()}));
    assert!(!follower.check().await);
    assert_eq!(refused_field(&follower), "officerChannelId");
    assert_eq!(officer_channel(&follower), NEW_CHANNEL);
}

/// "Back to setup" is a save with a number of its own.
#[tokio::test]
async fn an_emptied_dashboard_changes_nothing() {
    let rig = Rig::new(OFF).await;
    let mut follower = rig.follower().await;
    rig.save(6, json!({"practiceMode": true}));
    assert!(follower.check().await);
    rig.save(0, json!({}));
    assert!(!follower.check().await);
    assert!(practice(&follower) && practice(&rig.follower().await));
}

/// A live bot, with files in which the Member and Officer roles have IDs that the dashboard can
/// name too.
async fn rig_with_real_roles() -> Rig {
    let [member, officer, ..] = SPARE.map(|id| id.to_string());
    let roles = [
        ("ROLES_MEMBER_ID", member.as_str()),
        ("ROLES_OFFICER_ID", officer.as_str()),
        OFF[0],
    ];
    let rig = Rig::new(&roles).await;
    let private = [overwrite(GUILD, 0, VIEW), overwrite(BOT_ROLE, VIEW, 0)];
    let private = channel(CHANNEL_ID, &private);
    rig.discord.answer(("channels/300", 200, private));
    rig
}

/// Everyone who has the old Member role would become an officer, or read what only they may.
#[tokio::test]
async fn a_role_that_was_given_out_never_makes_an_officer() {
    let rig = rig_with_real_roles().await;
    let mut follower = rig.follower().await;
    let [member, _, one, two, three, logged, started] = SPARE.map(|id| id.to_string());
    let failed = NEW_MEMBER.to_string();
    for (role, status) in [
        (&logged, "done"),
        // The bot stopped before Discord answered, or got no answer: the person may have the role.
        (&started, "started"),
        (&failed, "failed"),
    ] {
        let role: i64 = role.parse().unwrap();
        let given = "INSERT INTO role_log (at, discord_id, role_id, action, reason, status)
                     VALUES (1, 2, ?1, 'add', 'synthetic', ?2)";
        let log = rig
            .store
            .call(move |db| db.execute(given, params![role, status]));
        log.await.unwrap();
    }
    // Accepted, so that this role is given out from now on. Then it is not any more.
    rig.save(1, json!({"memberRoleId": one}));
    assert!(follower.check().await);
    rig.save(2, json!({"memberRoleId": two}));
    assert!(follower.check().await);
    let mut follower = rig.follower().await;
    for (revision, (old, field)) in (3..).zip([
        (&member, "the files give it out"),
        (&one, "accepted settings gave it out"),
        (&logged, "the role log shows it"),
        (&started, "the role log shows a start"),
        (&failed, "the role log shows a failure"),
    ]) {
        rig.save(
            revision * 10,
            json!({"memberRoleId": three, "officerRoleId": old}),
        );
        assert!(!follower.check().await, "officer: {field}");
        assert_eq!(refused_field(&follower), "officerRoleId", "{field}");
        assert!(told(&follower).contains(CHOOSE_ANOTHER));
        let viewers = json!({"memberRoleId": three, "officerChannelViewerIds": [old]});
        rig.save(revision * 10 + 1, viewers);
        assert!(!follower.check().await, "viewer: {field}");
        assert_eq!(refused_field(&follower), "officerChannelViewerIds");
    }
}

#[tokio::test]
async fn a_role_that_made_officers_is_never_given_out() {
    let rig = rig_with_real_roles().await;
    let mut follower = rig.follower().await;
    let [_, officer, one, two, ..] = SPARE.map(|id| id.to_string());
    rig.save(1, json!({"officerRoleId": one}));
    assert!(follower.check().await);
    rig.save(2, json!({"officerRoleId": two}));
    assert!(follower.check().await);
    let mut follower = rig.follower().await;
    let mut revision = 2;
    for field in ["memberRoleId", "builderRoleId", "mentorRoleId"] {
        for old in [&officer, &one] {
            revision += 1;
            let mut settings = json!({"officerRoleId": two});
            settings[field] = json!(old);
            rig.save(revision, settings);
            assert!(!follower.check().await, "{field} {old}");
            assert_eq!(refused_field(&follower), field);
            assert!(told(&follower).contains(CHOOSE_ANOTHER));
        }
    }
}

const CHOOSE_ANOTHER: &str = "\nChoose another role, or create a new one. The bot";
const FIX_IT: &str = "\nFix it in the dashboard or in Discord. The bot";

/// What officers read about the refused revision.
fn told(follower: &Follower) -> String {
    let (revision, refusal) = follower.refused.as_ref().unwrap();
    notice(*revision, refusal).text
}

#[tokio::test]
async fn a_notice_fits_into_one_message() {
    let rig = Rig::new(&[]).await;
    let mut roles = server_roles();
    let mut overwrites = vec![overwrite(GUILD, 0, VIEW), overwrite(BOT_ROLE, VIEW, 0)];
    for id in 20_000_000_000_000_000..20_000_000_000_000_080 {
        roles.as_array_mut().unwrap().push(role(id, 0));
        overwrites.push(overwrite(id, VIEW, 0));
    }
    rig.discord.answer(("guilds/200/roles", 200, roles));
    let seen = channel(CHANNEL_ID, &overwrites);
    rig.discord.answer(("channels/300", 200, seen));
    let mut follower = rig.follower().await;
    rig.save(1, json!({"practiceMode": true}));
    follower.check().await;
    let text = told(&follower);
    assert!(text.chars().count() < 1000, "{text}");
    assert!(text.contains(FIX_IT), "{text}");
    assert!(text.contains("role 20000000000000000,"), "{text}");
    assert!(text.contains("70 other roles can see"), "{text}");
}

fn officer_notices(fakes: &Fakes) -> usize {
    let effects = fakes.world.effects().into_iter();
    let notices = effects.filter(|effect| matches!(effect, Effect::OfficerNotice(_)));
    notices.count()
}

/// Nobody was told anything in practice mode.
#[tokio::test]
async fn a_refusal_in_practice_mode_is_told_afterwards() {
    let rig = Rig::new(&[]).await;
    let mut follower = rig.follower().await;
    rig.save(4, json!({"memberRoleId": POWERFUL.to_string()}));
    follower.check().await;
    let practicing = Fakes::with_practice_mode(true);
    assert!(!follower.tell(&practicing.context).await);
    let live = Fakes::new();
    for _ in 0..2 {
        let mut follower = rig.follower().await;
        follower.check().await;
        follower.tell(&live.context).await;
    }
    assert_eq!(officer_notices(&live), 1);
}

#[tokio::test]
async fn a_refusal_is_over_when_the_dashboard_goes_back() {
    let rig = Rig::new(&[]).await;
    let mut follower = rig.follower().await;
    rig.save(3, json!({}));
    assert!(follower.check().await);
    rig.save(4, json!({"memberRoleId": POWERFUL.to_string()}));
    follower.check().await;
    rig.save(3, json!({}));
    assert!(!follower.check().await);
    let fakes = Fakes::new();
    assert!(!follower.tell(&fakes.context).await);
    assert_eq!(officer_notices(&fakes), 0);
}

#[tokio::test]
async fn settings_that_cannot_be_saved_are_not_used() {
    let rig = Rig::new(&[]).await;
    let mut follower = rig.follower().await;
    let set = async |only_read: bool| {
        let set = rig
            .store
            .call(move |db| db.pragma_update(None, "query_only", only_read));
        set.await.unwrap();
    };
    set(true).await;
    rig.save(1, json!({"officerChannelId": NEW_CHANNEL.to_string()}));
    assert!(!follower.check().await);
    assert_eq!(officer_channel(&follower), CHANNEL_ID);
    set(false).await;
    assert!(follower.check().await);
    assert_eq!(officer_channel(&follower), NEW_CHANNEL);
}

#[tokio::test]
async fn saved_text_that_cannot_be_read_leaves_practice_mode_on() {
    for text in ["", "{", "null", "[]", "synthetic"] {
        let rig = Rig::new(OFF).await;
        let damage = "UPDATE settings_dashboard SET revision = 3, settings = ?1";
        let damage = rig.store.call(move |db| db.execute(damage, [text]));
        damage.await.unwrap();
        assert!(practice(&rig.follower().await), "{text}");
    }
}

#[tokio::test]
async fn an_answer_or_a_list_that_is_too_large_is_not_used() {
    let rig = Rig::new(OFF).await;
    let mut follower = rig.follower().await;
    let ids = |count: u64| {
        let ids = 20_000_000_000_000_000..20_000_000_000_000_000 + count;
        ids.map(|id| id.to_string()).collect::<Vec<_>>()
    };
    rig.save(1, json!({"unknown": "x".repeat(100_000)}));
    assert!(!follower.check().await);
    assert_eq!(follower.refused, None);
    rig.save(2, json!({"officerChannelViewerIds": ids(LIST_MAX)}));
    assert!(follower.check().await);
    for field in ["officerChannelViewerIds", "mentionChannelIds"] {
        let mut settings = json!({});
        settings[field] = json!(ids(LIST_MAX + 1));
        rig.save(3, settings);
        assert!(!follower.check().await);
        assert_eq!(refused_field(&follower), field);
    }
}

/// Whatever else the dashboard allows in the same answer.
#[tokio::test]
async fn the_largest_settings_can_turn_practice_mode_on() {
    let rig = Rig::new(OFF).await;
    let mut follower = rig.follower().await;
    let first = 10_000_000_000_000_000_000_u64;
    let ids = first..first + LIST_MAX;
    let ids: Vec<_> = ids.map(|id| id.to_string()).collect();
    let mut settings = json!({"practiceMode": true});
    for field in &FIELDS {
        match field.kind {
            Kind::Id => settings[field.name] = json!(ids[0]),
            Kind::Ids => settings[field.name] = json!(ids),
            Kind::Flag => {}
        }
    }
    rig.save(1, settings);
    assert!(follower.check().await);
    assert!(practice(&follower));
}

/// The Discord library asks again and again after this answer, and never says so.
#[tokio::test]
async fn too_many_requests_to_discord_do_not_hold_up_practice_mode() {
    let rig = Rig::new(OFF).await;
    let mut follower = rig.follower().await;
    follower.discord_limit = Duration::from_millis(300);
    let limited = ("guilds/200/roles", 429, json!({}));
    rig.discord.answer(limited);
    rig.save(1, json!({"practiceMode": true}));
    let checked = tokio::time::timeout(Duration::from_secs(20), follower.check());
    assert!(checked.await.expect("it waits for Discord"));
    assert!(practice(&follower));
    assert_eq!((follower.revision, &follower.refused), (0, &None));
}

const REPORT: &str = "POST /api/bot/settings/current";

/// What the bot reported, from the first time to the last.
fn reports(rig: &Rig) -> Vec<Value> {
    let requests = rig.dashboard.matching(REPORT).into_iter();
    let bodies = requests.map(|request| request.body);
    bodies
        .map(|body| serde_json::from_str(&body).unwrap())
        .collect()
}

#[tokio::test]
async fn the_dashboard_hears_which_settings_are_in_use() {
    let rig = rig_with_real_roles().await;
    rig.dashboard.answer((REPORT, 200, json!({"ok": true})));
    let [member, officer, new, ..] = SPARE.map(|id| id.to_string());
    let mut follower = rig.follower().await;
    follower.report().await;
    let setup = json!({
        "memberRoleId": member,
        "builderRoleId": BUILDER.to_string(),
        "mentorRoleId": MENTOR.to_string(),
        "officerRoleId": officer,
        "officerChannelId": CHANNEL_ID.to_string(),
        "officerChannelViewerIds": [],
        "mentionChannelIds": [],
        "practiceMode": false,
    });
    let first = json!({
        "appliedRevision": null,
        "refused": null,
        "settings": setup,
        "setupSettings": setup,
    });
    assert_eq!(reports(&rig), [first]);
    // Nothing new, so nothing to say.
    follower.report().await;
    assert_eq!(reports(&rig).len(), 1);

    let mentions = [OPEN_CHANNEL.to_string()];
    let good = json!({"memberRoleId": new, "mentionChannelIds": mentions, "practiceMode": false});
    rig.save(7, good);
    assert!(follower.check().await);
    let mut follower = rig.follower().await;
    follower.report().await;
    let mut in_use = setup.clone();
    in_use["memberRoleId"] = json!(new);
    in_use["mentionChannelIds"] = json!(mentions);
    let applied = json!({
        "appliedRevision": 7,
        "refused": null,
        "settings": in_use,
        "setupSettings": setup,
    });
    assert_eq!(reports(&rig)[1], applied);

    // Practice mode goes on, and the rest of the same revision is refused.
    let bad = json!({"practiceMode": true, "memberRoleId": POWERFUL.to_string()});
    rig.save(8, bad);
    assert!(follower.check().await);
    follower.report().await;
    let mut refused = applied.clone();
    refused["refused"] = json!({"revision": 8, "setting": "memberRoleId"});
    refused["settings"]["practiceMode"] = json!(true);
    assert_eq!(reports(&rig)[2], refused);
    assert_eq!(reports(&rig).len(), 3);
}

/// A dashboard whose database was restored from a backup does not know what is in use now.
#[tokio::test]
async fn the_report_comes_again_once_a_day() {
    let mut rig = Rig::new(&[]).await;
    let clock = Arc::new(FakeClock::default());
    rig.services.clock = clock.clone();
    rig.dashboard.answer((REPORT, 200, json!({"ok": true})));
    let mut follower = rig.follower().await;
    for (seconds, expected) in [(0, 1), (REPORT_AGAIN - 1, 1), (1, 2), (1, 2)] {
        clock.advance(seconds);
        follower.report().await;
        assert_eq!(reports(&rig).len(), expected);
    }
}

/// The dashboard takes no ID twice, and no names, reasons or keys belong there.
#[tokio::test]
async fn a_report_holds_only_the_ids_of_the_eight_settings() {
    let twice = format!("{0}, {1},{0}", SPARE[0], SPARE[1]);
    let rig = Rig::new(&[("ROLES_OFFICER_CHANNEL_VIEWERS", &twice)]).await;
    rig.dashboard.answer((REPORT, 200, json!({"ok": true})));
    let mut follower = rig.follower().await;
    rig.save(1, json!({"memberRoleId": POWERFUL.to_string()}));
    follower.check().await;
    follower.report().await;
    let request = rig.dashboard.matching(REPORT).remove(0);
    let report: Value = serde_json::from_str(&request.body).unwrap();
    let viewers = json!([SPARE[0].to_string(), SPARE[1].to_string()]);
    let in_setup = &report["setupSettings"];
    assert_eq!(in_setup["officerChannelViewerIds"], viewers);
    let refused = json!({"revision": 1, "setting": "memberRoleId"});
    assert_eq!(report["refused"], refused);
    for never in ["Administrator", "synthetic", "Member role", TOKEN] {
        assert!(!request.body.contains(never), "{never}: {}", request.body);
    }
    let keys = |value: &Value| value.as_object().unwrap().len();
    assert_eq!((keys(&report), keys(&report["settings"])), (4, 8));
    assert_eq!(keys(in_setup), 8);
}

/// An older dashboard does not know the report. The bot carries on and says so once.
#[tokio::test]
async fn a_report_that_fails_changes_nothing_and_comes_again() {
    let rig = Rig::new(&[]).await;
    let (logs, _guard) = Logs::collect(Level::INFO);
    let mut follower = rig.follower().await;
    for status in [404, 503, 401, 200] {
        rig.dashboard.answer((REPORT, status, json!({})));
        follower.report().await;
    }
    assert_eq!(reports(&rig).len(), 4, "it tried each time");
    let text = logs.text();
    assert_eq!(text.matches("which settings are in use").count(), 1);
    rig.save(1, json!({"officerChannelId": NEW_CHANNEL.to_string()}));
    assert!(follower.check().await, "settings still arrive");
    rig.dashboard.answer((REPORT, 200, json!({"ok": true})));
    follower.report().await;
    follower.report().await;
    assert_eq!(reports(&rig).len(), 5);
}

/// Every check in Discord ends here.
#[test]
fn only_a_clear_no_from_discord_refuses() {
    assert_eq!(verdict(CHANNEL, Ok(())), Ok(()));
    let no = verdict(CHANNEL, Err(SendError::Refused("synthetic")));
    assert!(matches!(no, Err(Answer::Bad(_))));
    for unclear in [
        SendError::Temporary("synthetic"),
        SendError::Limited,
        BAD_TOKEN,
        NOT_IN_SERVER,
    ] {
        let later = verdict(CHANNEL, Err(unclear));
        assert!(matches!(later, Err(Answer::Unclear(_))), "{unclear}");
    }
}

#[tokio::test]
async fn a_held_back_notice_is_tried_again_sooner() {
    let follower = Rig::new(OFF).await.follower().await;
    assert_eq!(follower.pause(false), EVERY);
    assert_eq!(follower.pause(true), RETRY);
    assert!(RETRY < EVERY);
}

/// The files can change too, and then no longer say what a role was for.
#[tokio::test]
async fn the_roles_that_the_bot_ran_with_are_remembered() {
    let rig = rig_with_real_roles().await;
    assert!(claims_roles(&rig.follower().await).await);
    let [member, officer, one, two, ..] = SPARE.map(|id| id.to_string());
    let rig = Rig {
        files: files(rig._dir.path(), &[("ROLES_OFFICER_ID", &one)]),
        ..rig
    };
    let mut follower = rig.follower().await;
    rig.save(1, json!({"officerRoleId": member}));
    assert!(!follower.check().await);
    assert_eq!(refused_field(&follower), "officerRoleId");
    rig.save(2, json!({"memberRoleId": officer}));
    assert!(!follower.check().await);
    assert_eq!(refused_field(&follower), "memberRoleId");
    rig.save(3, json!({"memberRoleId": two}));
    assert!(follower.check().await);
}

/// As at a start with these settings.
async fn claims_roles(follower: &Follower) -> bool {
    let live = !practice(follower);
    claim_roles(&follower.store, follower.used(), live)
        .await
        .unwrap()
}

/// What each role was used for, as saved.
async fn saved_roles(rig: &Rig) -> Vec<(i64, String)> {
    let read = rig.store.call(|db| {
        let mut read = db.prepare("SELECT role_id, purpose FROM settings_roles ORDER BY 1, 2")?;
        let rows = read.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect()
    });
    read.await.unwrap()
}

const FOR_MEMBERS: &str = "the bot does not start: ROLES_OFFICER_ID or \
    VERIFICATION_OFFICER_ROLE_ID cannot be used: the bot gives this role to members";

/// A start checks the roles whatever the dashboard says, and saves nothing that is wrong.
#[tokio::test]
async fn files_that_mix_up_roles_do_not_start_and_can_be_corrected() {
    let [member, officer, other, ..] = SPARE;
    for (status, body) in [
        (503, json!({})),
        (200, json!({"revision": 0, "settings": null})),
        (200, json!({"revision": 1, "settings": {}})),
    ] {
        let mut rig = rig_with_real_roles().await;
        rig.answer(status, body);
        let mut follower = rig.follower().await;
        follower.check().await;
        assert!(claims_roles(&follower).await);
        let (saved, good) = (saved_roles(&rig).await, rig.files.clone());

        for (new, reason) in [
            (
                vec![("ROLES_MEMBER_ID", other), (super::OFFICER, member)],
                FOR_MEMBERS,
            ),
            (
                vec![(super::OFFICER, other), ("ROLES_MENTOR_ID", officer)],
                "ROLES_MENTOR_ID cannot be used: this role makes someone an officer, or did before",
            ),
            (
                vec![("ROLES_MEMBER_ID", other), (VIEWERS, member)],
                "ROLES_OFFICER_CHANNEL_VIEWERS cannot be used: 10000000000000021 is a role",
            ),
        ] {
            change_files(&mut rig, &new);
            assert_does_not_start(&rig, &rig.files, reason).await;
            assert_eq!(saved_roles(&rig).await, saved, "{reason}");
            rig.files = good.clone();
            assert!(claims_roles(&rig.follower().await).await, "{reason}");
        }
    }
}

/// Officers' commands work in practice mode too.
#[tokio::test]
async fn practice_mode_does_not_allow_a_mix_up_with_live_roles() {
    let mut rig = rig_with_real_roles().await;
    assert!(claims_roles(&rig.follower().await).await);
    let [member, _, other, ..] = SPARE.map(|id| id.to_string());
    let mixed_up = [("ROLES_MEMBER_ID", &*other), ("ROLES_OFFICER_ID", &*member)];
    rig.files = files(rig._dir.path(), &mixed_up);
    assert!(practice(&rig.follower().await));
    assert_does_not_start(&rig, &rig.files, FOR_MEMBERS).await;
}

/// An earlier version could save a mix-up. `docs/deploy/troubleshooting.md` says how to remove it.
#[tokio::test]
async fn a_use_that_was_saved_by_mistake_can_be_removed() {
    let rig = rig_with_real_roles().await;
    let sql = async |change: &'static str| {
        let changed = rig.store.call(move |db| db.execute(change, []));
        assert_eq!(changed.await.unwrap(), 1);
    };
    sql("INSERT INTO settings_roles VALUES (10000000000000021, 'officer')").await;
    assert!(!claims_roles(&rig.follower().await).await);
    sql("DELETE FROM settings_roles WHERE role_id = 10000000000000021 AND purpose = 'officer'")
        .await;
    assert!(claims_roles(&rig.follower().await).await);
}

/// Without the roles feature there is no dashboard, but verification has roles of its own.
#[tokio::test]
async fn verification_alone_does_not_mix_up_roles_either() {
    let rig = Rig::new(&[]).await;
    let with_roles = |member: u64, officer: u64| -> Files {
        let secret = |name: &str| {
            let path = rig._dir.path().join(name);
            fs::write(&path, format!("synthetic-{name}-0123456789abcdef")).unwrap();
            path.to_str().unwrap().to_owned()
        };
        let mut settings = HashMap::from([
            ("DISCORD_GUILD_ID", GUILD.to_string()),
            ("PRACTICE_MODE", "false".to_owned()),
            ("VERIFICATION_MEMBER_ROLE_ID", member.to_string()),
            ("VERIFICATION_OFFICER_ROLE_ID", officer.to_string()),
            ("VERIFICATION_LOOKUP_URL", URL.to_owned()),
            ("VERIFICATION_EMAIL_FROM", "bot@example.com".to_owned()),
        ]);
        for name in [
            "DISCORD_TOKEN_FILE",
            "VERIFICATION_LOOKUP_TOKEN_FILE",
            "VERIFICATION_RESEND_KEY_FILE",
            "VERIFICATION_CODE_KEY_FILE",
            "VERIFICATION_ADDRESS_KEY_FILE",
        ] {
            settings.insert(name, secret(name));
        }
        Arc::new(move |name| settings.get(name).cloned())
    };
    let good = with_roles(MEMBER, OFFICER);
    let claims = async |files: &Files| claim_roles(&rig.store, files.clone(), true).await;
    assert!(claims(&good).await.unwrap());
    let same = with_roles(BUILDER, BUILDER);
    for mixed_up in [with_roles(BUILDER, MEMBER), same] {
        assert_does_not_start(&rig, &mixed_up, FOR_MEMBERS).await;
    }
    assert!(claims(&good).await.unwrap());
}

#[test]
fn a_refusal_does_not_say_which_people_see_the_channel() {
    let person = Viewer::Person(Id::new(SPARE[0]));
    let role = Viewer::Role(Id::new(SPARE[1]));
    for (viewers, expected) in [
        (
            vec![person],
            "a person can see the officer channel".to_owned(),
        ),
        (
            vec![Viewer::Everyone, person, role, person],
            format!(
                "everyone, role {}, 2 people can see the officer channel",
                SPARE[1]
            ),
        ),
    ] {
        assert_eq!(can_see(&viewers), expected);
    }
}

/// Nobody got a role in practice mode, so nothing there makes a role count as used.
#[tokio::test]
async fn a_mix_up_in_practice_mode_can_be_corrected() {
    let mut rig = rig_with_real_roles().await;
    let corrected = rig.files.clone();
    let [member, officer, tried, logged, ..] = SPARE.map(|id| id.to_string());
    let swapped = [
        ("ROLES_MEMBER_ID", officer.as_str()),
        ("ROLES_OFFICER_ID", member.as_str()),
    ];
    rig.files = files(rig._dir.path(), &swapped);
    let mut follower = rig.follower().await;
    assert!(practice(&follower));
    assert!(claims_roles(&follower).await);
    rig.save(1, json!({"builderRoleId": tried}));
    assert!(follower.check().await);
    let role: i64 = logged.parse().unwrap();
    let practiced = "INSERT INTO role_log (at, discord_id, role_id, action, reason, status)
                     VALUES (1, 2, ?1, 'add', 'synthetic', 'practice')";
    let log = rig.store.call(move |db| db.execute(practiced, [role]));
    log.await.unwrap();

    // Everything is put right before the bot goes live.
    rig.save(2, json!({}));
    assert!(follower.check().await);
    rig.files = corrected;
    let mut follower = rig.follower().await;
    assert!(claims_roles(&follower).await);
    for (revision, officer) in (3..).zip([&officer, &tried, &logged]) {
        rig.save(revision, json!({"officerRoleId": officer}));
        assert!(follower.check().await, "{:?}", follower.refused);
        assert!(!practice(&follower));
    }
}

/// The bot asks the dashboard again only after it tried to tell officers.
#[tokio::test]
async fn a_notice_that_gets_no_answer_does_not_hold_up_the_rest() {
    let rig = Rig::new(&[]).await;
    let mut follower = rig.follower().await;
    follower.discord_limit = Duration::from_millis(300);
    rig.save(1, json!({"memberRoleId": POWERFUL.to_string()}));
    follower.check().await;
    let fakes = Fakes::new();
    *fakes.world.officers_wait.lock().unwrap() = true;
    let told = tokio::time::timeout(Duration::from_secs(20), follower.tell(&fakes.context));
    assert!(told.await.expect("it waits for Discord"), "not told yet");
    *fakes.world.officers_wait.lock().unwrap() = false;
    assert!(!follower.tell(&fakes.context).await);
    assert_eq!(officer_notices(&fakes), 1);
}

/// Without the dashboard, a restart would make it live again.
#[tokio::test]
async fn practice_mode_that_cannot_be_saved_holds_everything_back_until_it_is() {
    let mut rig = Rig::new(OFF).await;
    rig.services.settings_every = Duration::from_millis(20);
    let follower = rig.follower().await;
    let fakes = Fakes::new();
    let outbound = &fakes.context.outbound;
    let read_only = async |on: bool| {
        let set = rig
            .store
            .call(move |db| db.pragma_update(None, "query_only", on));
        set.await.unwrap();
    };
    read_only(true).await;
    let bad = json!({"practiceMode": true, "memberRoleId": POWERFUL.to_string()});
    rig.save(1, bad);
    let following = tokio::spawn(follower.follow(fakes.context.clone()));
    crate::testing::until(|| outbound.is_practicing()).await;

    rig.answer(503, json!({}));
    let asked = rig.dashboard.requests().len();
    crate::testing::until(|| rig.dashboard.requests().len() > asked + 5).await;
    assert!(!following.is_finished());
    let sent = outbound.officer_notice(&Outgoing::default()).await;
    assert_eq!(sent, Ok(Sent::Practice));
    assert!(fakes.world.effects().is_empty());

    read_only(false).await;
    crate::testing::within(following).await.unwrap();
    assert!(practice(&rig.follower().await));
}

/// The same before the bot connects: it starts in practice mode.
#[tokio::test]
async fn practice_mode_that_cannot_be_saved_at_the_start_counts_all_the_same() {
    let rig = Rig::new(OFF).await;
    let mut follower = rig.follower().await;
    let read_only = "PRAGMA query_only = 1";
    let set = rig.store.call(move |db| db.execute_batch(read_only));
    set.await.unwrap();
    rig.save(1, json!({"practiceMode": true}));
    assert!(!follower.check().await);
    assert!(practice(&follower));
    assert_eq!(follower.pause(false), RETRY, "it tries to save it sooner");
}

#[tokio::test]
async fn nothing_goes_out_while_a_revision_with_practice_mode_is_checked() {
    let mut rig = Rig::new(OFF).await;
    rig.services.settings_every = Duration::from_millis(20);
    // The Discord library waits for an answer that never comes.
    rig.discord.answer(("guilds/200/roles", 429, json!({})));
    rig.save(1, json!({"practiceMode": true}));
    let fakes = Fakes::new();
    let follower = rig.follower().await;
    let following = tokio::spawn(follower.follow(fakes.context.clone()));
    crate::testing::until(|| fakes.context.outbound.is_practicing()).await;
    assert!(!following.is_finished());
    following.abort();
}

/// So it is no protection to turn practice mode on in the files. `docs/configuration.md` warns of that.
#[tokio::test]
async fn a_saved_false_wins_over_the_files_without_the_dashboard() {
    let rig = Rig::new(&[("PRACTICE_MODE", "true")]).await;
    let mut follower = rig.follower().await;
    rig.save(1, json!({"practiceMode": false}));
    assert!(follower.check().await);
    rig.answer(503, json!({}));
    let mut follower = rig.follower().await;
    assert!(!follower.check().await);
    assert!(!practice(&follower));
}

/// Practice mode from a refused revision counts too when the dashboard is no longer set up.
#[tokio::test]
async fn what_the_dashboard_changed_is_left_over_without_it() {
    let rig = Rig::new(OFF).await;
    assert!(!left_over(&rig.store).await.unwrap());
    let mut follower = rig.follower().await;
    let bad = json!({"practiceMode": true, "memberRoleId": POWERFUL.to_string()});
    rig.save(1, bad);
    assert!(follower.check().await);
    assert_eq!(follower.revision, 0, "nothing was accepted");
    assert!(left_over(&rig.store).await.unwrap());
}

const POSTED: &str = "POST /api/v10/channels/";

const MOVED_CHANNEL: &str = "GET /api/v10/channels/10000000000000005";

/// Starts the bot, up to where it would connect.
async fn start(rig: &Rig) -> Follower {
    let mut follower = rig.follower().await;
    follower.check().await;
    follower.tell_changes().await;
    follower
}

/// A revision that the running bot takes over, and the restart with it.
async fn restart_with(rig: &Rig, revision: i64, settings: Value) {
    rig.save(revision, settings);
    let mut running = rig.follower().await;
    assert!(running.check().await, "{:?}", running.refused);
    start(rig).await;
}

fn for_new_officers(id: u64) -> Value {
    let private = [
        overwrite(GUILD, 0, VIEW),
        overwrite(SPARE[2], VIEW, 0),
        overwrite(BOT_ROLE, VIEW, 0),
    ];
    channel(id, &private)
}

/// Lets the bot post, and the new officers see their channel.
fn prepare_move(rig: &Rig) {
    let message = crate::testing::payloads::message("", &[]);
    rig.discord.answer((POSTED, 200, message));
    let moved = for_new_officers(NEW_CHANNEL);
    rig.discord.answer((MOVED_CHANNEL, 200, moved));
}

/// A bot that runs live. Its first start says nothing.
async fn live_rig() -> Rig {
    let rig = rig_with_real_roles().await;
    start(&rig).await;
    prepare_move(&rig);
    assert_eq!(notices(&rig), []);
    rig
}

/// Every notice on Discord: the request line and the text.
fn notices(rig: &Rig) -> Vec<(String, String)> {
    let posted = rig.discord.matching(POSTED).into_iter();
    let read = posted.map(|request| {
        let body: Value = serde_json::from_str(&request.body).unwrap();
        (request.line, body["content"].as_str().unwrap().to_owned())
    });
    read.collect()
}

/// A new officer role and channel, and what officers read about it.
fn moved(practice_mode: bool) -> (Value, (String, String)) {
    let [_, officer, new_officer, ..] = SPARE;
    let settings = json!({
        "officerRoleId": new_officer.to_string(),
        "officerChannelId": NEW_CHANNEL.to_string(),
        "practiceMode": practice_mode,
    });
    let text = format!(
        "**Settings changed**\n\
         The bot uses the new ones from now on.\n\
         **Officer role**: <@&{officer}> → <@&{new_officer}>\n\
         **Officer channel**: <#300> → <#{NEW_CHANNEL}>"
    );
    let line = "POST /api/v10/channels/300/messages".to_owned();
    (settings, (line, text))
}

#[tokio::test]
async fn a_new_officer_role_and_channel_are_told_once_in_the_old_channel() {
    let rig = live_rig().await;
    let (settings, expected) = moved(false);
    restart_with(&rig, 4, settings).await;
    assert_eq!(notices(&rig).len(), 1);
    start(&rig).await;
    assert_eq!(notices(&rig), [expected]);
}

#[tokio::test]
async fn a_revision_that_is_found_at_the_start_is_told_too() {
    let rig = live_rig().await;
    let (settings, expected) = moved(false);
    rig.save(4, settings);
    start(&rig).await;
    start(&rig).await;
    assert_eq!(notices(&rig), [expected]);
}

/// Or nobody in the old channel would ever hear of it.
#[tokio::test]
async fn what_changed_in_practice_mode_is_told_after_it() {
    let rig = live_rig().await;
    restart_with(&rig, 1, json!({"practiceMode": true})).await;
    start(&rig).await;
    restart_with(&rig, 2, moved(true).0).await;
    start(&rig).await;
    assert_eq!(notices(&rig), []);
    let (settings, expected) = moved(false);
    restart_with(&rig, 3, settings).await;
    start(&rig).await;
    assert_eq!(notices(&rig), [expected]);
}

#[tokio::test]
async fn practice_mode_alone_is_not_told() {
    let rig = live_rig().await;
    for (revision, on) in (1..).zip([true, false, true, false]) {
        restart_with(&rig, revision, json!({"practiceMode": on})).await;
        start(&rig).await;
    }
    // The same settings as in the files.
    let [member, officer, ..] = SPARE.map(|id| id.to_string());
    let same = json!({"memberRoleId": member, "officerRoleId": officer});
    restart_with(&rig, 5, same).await;
    assert_eq!(notices(&rig), []);
}

/// Nothing was in use before, so nothing changed.
#[tokio::test]
async fn the_first_time_without_practice_mode_is_not_told() {
    let mut rig = rig_with_real_roles().await;
    let live = rig.files.clone();
    let files = live.clone();
    rig.files = Arc::new(move |name| match name {
        "PRACTICE_MODE" => Some("true".into()),
        _ => files(name),
    });
    prepare_move(&rig);
    start(&rig).await;
    restart_with(&rig, 1, moved(true).0).await;
    restart_with(&rig, 2, moved(false).0).await;
    assert_eq!(notices(&rig), []);
    // From now on, changes are told.
    restart_with(&rig, 3, json!({"practiceMode": false})).await;
    let told = notices(&rig);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].0.contains("10000000000000005"), "{told:?}");
}

#[tokio::test]
async fn an_update_of_a_live_bot_is_not_told() {
    let rig = live_rig().await;
    rig.save(1, json!({"practiceMode": false}));
    assert!(rig.follower().await.check().await);
    // As the earlier version left it.
    let earlier = "UPDATE settings_dashboard SET live = NULL";
    let update = rig.store.call(move |db| db.execute(earlier, []));
    update.await.unwrap();
    start(&rig).await;
    assert_eq!(notices(&rig), []);
    let (settings, expected) = moved(false);
    restart_with(&rig, 2, settings).await;
    assert_eq!(notices(&rig), [expected]);
}

/// The new role has to be let into the channel first, so the old settings alone would not allow it.
#[tokio::test]
async fn a_new_officer_role_is_told_in_a_channel_that_stays() {
    let rig = live_rig().await;
    let old = "GET /api/v10/channels/300";
    rig.discord.answer((old, 200, for_new_officers(CHANNEL_ID)));
    let new = json!({"officerRoleId": SPARE[2].to_string()});
    restart_with(&rig, 1, new).await;
    let told = notices(&rig);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].1.contains("**Officer role**"), "{told:?}");
}

#[tokio::test]
async fn the_start_goes_on_although_officers_cannot_be_told() {
    for problem in ["others see the channel", "it is gone", "refused", "slow"] {
        let rig = live_rig().await;
        rig.save(1, moved(false).0);
        let old = "GET /api/v10/channels/300";
        let mut held = None;
        match problem {
            "others see the channel" => {
                rig.discord.answer((old, 200, channel(CHANNEL_ID, &[])));
            }
            "it is gone" => rig.discord.answer((old, 404, json!({}))),
            "refused" => rig.discord.answer((POSTED, 403, json!({}))),
            _ => held = Some(rig.discord.hold(POSTED).await),
        }
        let mut follower = rig.follower().await;
        assert!(follower.check().await, "{problem}");
        follower.discord_limit = Duration::from_millis(500);
        crate::testing::within(follower.tell_changes()).await;
        assert_eq!(officer_channel(&follower), NEW_CHANNEL);
        let tries = notices(&rig).len();
        assert_eq!(tries, usize::from(["refused", "slow"].contains(&problem)));
        // It is not told later either.
        drop(held);
        rig.discord.answer((old, 200, for_new_officers(CHANNEL_ID)));
        prepare_move(&rig);
        start(&rig).await;
        assert_eq!(notices(&rig).len(), tries, "{problem}");
    }
}

/// The files with another value for some settings.
fn change_files(rig: &mut Rig, new: &[(&'static str, u64)]) {
    let (files, new) = (rig.files.clone(), new.to_vec());
    rig.files = Arc::new(move |name| {
        let new = new.iter().find(|(changed, _)| *changed == name);
        new.map(|(_, id)| id.to_string()).or_else(|| files(name))
    });
}

#[tokio::test]
async fn a_change_in_the_files_is_told_too() {
    let mut rig = live_rig().await;
    change_files(
        &mut rig,
        &[(super::OFFICER, SPARE[2]), (CHANNEL, NEW_CHANNEL)],
    );
    start(&rig).await;
    start(&rig).await;
    assert_eq!(notices(&rig), [moved(false).1]);
}

/// What the files said before is not to be found in them any more.
#[tokio::test]
async fn a_move_is_told_although_the_files_follow_it() {
    let mut rig = live_rig().await;
    let (settings, expected) = moved(false);
    rig.save(1, settings);
    assert!(rig.follower().await.check().await);
    change_files(
        &mut rig,
        &[(super::OFFICER, SPARE[2]), (CHANNEL, NEW_CHANNEL)],
    );
    start(&rig).await;
    assert_eq!(notices(&rig), [expected]);
}

#[tokio::test]
async fn nothing_is_told_where_a_removed_viewer_still_reads() {
    let mut rig = rig_with_real_roles().await;
    let viewer = SPARE[4];
    change_files(&mut rig, &[(VIEWERS, viewer)]);
    let seen = [
        overwrite(GUILD, 0, VIEW),
        overwrite(BOT_ROLE, VIEW, 0),
        overwrite(viewer, VIEW, 0),
    ];
    let old = "GET /api/v10/channels/300";
    rig.discord.answer((old, 200, channel(CHANNEL_ID, &seen)));
    start(&rig).await;
    prepare_move(&rig);
    let mut settings = moved(false).0;
    settings["officerChannelViewerIds"] = json!([]);
    restart_with(&rig, 1, settings).await;
    assert_eq!(notices(&rig), []);
}

/// `PRIVACY.md` promises that their IDs do not stay.
#[tokio::test]
async fn a_changed_list_of_viewers_is_told_without_noting_who_was_on_it() {
    let rig = live_rig().await;
    let [.., one, two] = SPARE.map(|id| id.to_string());
    let viewers =
        |ids: Value, on: bool| json!({"officerChannelViewerIds": ids, "practiceMode": on});
    for (revision, settings, told) in [
        (1, viewers(json!([one, two]), false), 1),
        (2, viewers(json!([two, one]), false), 1),
        (3, viewers(json!([one]), true), 1),
        (4, viewers(json!([one]), true), 1),
        (5, viewers(json!([one]), false), 2),
        (6, viewers(json!([one]), true), 2),
        (7, viewers(json!([one]), false), 2),
        // Back to the files.
        (8, json!({}), 3),
    ] {
        restart_with(&rig, revision, settings).await;
        assert_eq!(notices(&rig).len(), told, "{revision}");
        let read = "SELECT live FROM settings_dashboard";
        let live = rig
            .store
            .call(move |db| db.query_row(read, [], |row| row.get::<_, String>(0)));
        let live = live.await.unwrap();
        assert!(!live.contains(&one) && !live.contains(&two), "{live}");
    }
    let expected = "\n**Others who may see the officer channel**: the list changed";
    for (_, text) in notices(&rig) {
        assert!(text.ends_with(expected), "{text}");
        assert!(!text.contains(&one) && !text.contains(&two), "{text}");
    }
}

#[tokio::test]
async fn a_busy_database_does_not_hold_up_the_start_for_longer() {
    let rig = live_rig().await;
    rig.save(1, moved(false).0);
    let mut follower = rig.follower().await;
    assert!(follower.check().await);
    follower.discord_limit = Duration::from_millis(100);
    let (release, held) = std::sync::mpsc::channel::<()>();
    let busy = rig.store.call(move |_| {
        let _ = held.recv();
        Ok(())
    });
    let telling = async {
        crate::testing::within(follower.tell_changes()).await;
        drop(release);
    };
    let (busy, ()) = tokio::join!(busy, telling);
    busy.unwrap();
    assert_eq!(notices(&rig), []);
}

fn setup_with(settings: &[(&'static str, String)]) -> Files {
    let settings: HashMap<_, _> = settings.iter().cloned().collect();
    Arc::new(move |name| settings.get(name).cloned())
}

#[test]
fn changed_lists_name_channels_and_no_viewers() {
    let [one, two, three, ..] = SPARE;
    let mentions = |ids: String| without_people(&setup_with(&[(MENTIONS, ids)]));
    let before = mentions(format!("{one},{two}"));
    let after = mentions(format!("{three}, {two}"));
    let expected = [
        "**Others who may see the officer channel**: the list changed".to_owned(),
        format!("**Channels for @mentions**: added <#{three}>; removed <#{one}>"),
    ];
    assert_eq!(changes(&before, &after, true), expected);
    // Another order, or one twice.
    let same = mentions(format!("{two},{one},{two}"));
    assert_eq!(changes(&before, &same, false), [""; 0]);
    let none = mentions(String::new());
    let expected = format!("**Channels for @mentions**: added <#{one}>, <#{two}>");
    assert_eq!(changes(&none, &before, false), [expected]);
}

/// The files can hold more channels than the dashboard allows.
#[test]
fn the_longest_list_of_changes_fits_into_one_message() {
    let all = |first: u64| {
        let ids = first..first + 200;
        let ids: Vec<_> = ids.map(|id| id.to_string()).collect();
        let fields = FIELDS.iter().map(|field| {
            let ids = match field.kind {
                Kind::Ids => ids.join(","),
                Kind::Id | Kind::Flag => ids[0].clone(),
            };
            (field.replaces[0], ids)
        });
        without_people(&setup_with(&fields.collect::<Vec<_>>()))
    };
    let changes = changes(
        &all(10_000_000_000_000_000_000),
        &all(11_000_000_000_000_000_000),
        true,
    );
    assert_eq!(changes.len(), FIELDS.len() - 1, "all but practice mode");
    let text = change_notice(&changes).text;
    assert!(text.chars().count() < 2000, "{text}");
    assert_eq!(text.matches(" and 190 more").count(), 2, "{text}");
}
