//! The rules for one answer of the dashboard, against a fake dashboard and a fake Discord.

use super::*;
use crate::{
    services::FakeAddresses,
    testing::{
        BOT, Effect, Fakes, GUILD, Logs, TOKEN,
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

struct Rig {
    files: Files,
    services: Services,
    store: Store,
    dashboard: FakeHttp,
    discord: FakeHttp,
    _dir: TempDir,
}

fn private_channel(id: u64) -> Value {
    channel(
        id,
        &[overwrite(GUILD, 0, VIEW), overwrite(OFFICER, VIEW, 0)],
    )
}

async fn discord() -> FakeHttp {
    let mut bot = role(BOT_ROLE, MANAGE_ROLES);
    bot["position"] = json!(5);
    let mut high = role(TOO_HIGH, 0);
    high["position"] = json!(9);
    let mut managed = role(MANAGED, 0);
    managed["managed"] = json!(true);
    let mut roles = vec![role(GUILD, VIEW), bot, high, managed];
    roles.push(role(POWERFUL, ADMINISTRATOR));
    roles.extend([MEMBER, BUILDER, MENTOR, OFFICER, NEW_MEMBER].map(|id| role(id, 0)));
    FakeHttp::start(vec![
        ("GET /api/v10/users/@me", 200, user(BOT, true)),
        ("GET /api/v10/guilds/200/roles", 200, json!(roles)),
        (
            "GET /api/v10/guilds/200/members/100",
            200,
            member_json(BOT, &[BOT_ROLE]),
        ),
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
    let rig = Rig::new(OFF).await;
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
        ("officerChannelId", json!(id(NEW_MEMBER))),
    ]) {
        let mut settings = json!({"practiceMode": true, "memberRoleId": id(NEW_MEMBER)});
        settings[field] = value.clone();
        rig.save(revision, settings);
        assert!(!follower.check().await, "{field} {value}");
        assert_eq!(refused_field(&follower), field, "{value}");
        assert!(!practice(&follower), "a part of it was used: {field}");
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
    rig.save(1, json!({"memberRoleId": NEW_MEMBER.to_string()}));
    for down in ["guilds/200/roles", "channels/300"] {
        rig.discord.answer((down, 503, json!({})));
        assert!(!follower.check().await, "{down}");
        assert_eq!(follower.refused, None, "{down}");
        rig.discord
            .answer(("channels/300", 200, private_channel(300)));
        let roles = [GUILD, MEMBER, BUILDER, MENTOR, OFFICER, NEW_MEMBER];
        let mut roles: Vec<_> = roles.iter().map(|id| role(*id, 0)).collect();
        let mut bot = role(BOT_ROLE, MANAGE_ROLES);
        bot["position"] = json!(5);
        roles.push(bot);
        rig.discord.answer(("guilds/200/roles", 200, json!(roles)));
    }
    assert!(follower.check().await);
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
    assert!(!follower.check().await);
    assert_eq!(refused_field(&follower), "officerRoleId");
    // The same revision counts again once it fits.
    rig.files = files(rig._dir.path(), OFF);
    let follower = rig.follower().await;
    assert!(!practice(&follower));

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

/// Docker would restart a bot that exits, again and again.
#[tokio::test]
async fn the_database_of_another_server_is_not_used() {
    let rig = Rig::new(&[]).await;
    let (logs, _guard) = Logs::collect(Level::INFO);
    let path = |name: &str| rig._dir.path().join(name);
    claim(&rig.store, Id::new(201)).await.unwrap();
    let database = path("bot.sqlite3").to_str().unwrap().to_owned();
    let health = path("health").to_str().unwrap().to_owned();
    let own = rig.files.clone();
    let files: Files = Arc::new(move |name| match name {
        "DATABASE_FILE" => Some(database.clone()),
        "HEALTH_FILE" => Some(health.clone()),
        _ => own(name),
    });
    let (config, registry) = Config::load_with(&*files, rig.services.clone()).unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let running = tokio::spawn(crate::app::run(config, registry, files, vec![], async {
        let _ = stopped.await;
    }));
    crate::testing::until(|| logs.text().contains("belongs to another server")).await;
    assert!(!running.is_finished());
    assert!(!crate::health::is_healthy(&path("health")));
    stop.send(()).unwrap();
    let code = running.await.unwrap();
    assert_eq!(
        format!("{code:?}"),
        format!("{:?}", std::process::ExitCode::FAILURE)
    );
    assert_eq!(rig.discord.requests().len(), 0);
    assert_eq!(rig.dashboard.requests().len(), 0);
}
