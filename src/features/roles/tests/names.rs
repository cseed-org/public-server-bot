use super::*;

const REASON: &str = "Launchpad builder in the officer dashboard";

impl Rig {
    /// Someone with this nickname in the server.
    fn join_as(&self, id: u64, nickname: &str) {
        let mut someone = member(id, &[]);
        someone.nick = Some(nickname.to_owned());
        self.fakes.world.join(someone);
    }

    async fn gives(&self, person: u64, reason: &'static str) {
        let change = RoleChange {
            member: Id::new(person),
            role: Id::new(MEMBER),
            action: RoleAction::Add,
            reason,
        };
        let sent = self.fakes.context.outbound.change_role(change).await;
        assert_eq!(sent, Ok(Sent::Yes));
    }

    /// The role log message that the next tick posts.
    async fn role_log(&self) -> String {
        self.tick().await;
        let mut logs = self.notices();
        logs.retain(|notice| notice.text.starts_with("**Role log**"));
        assert_eq!(logs.len(), 1, "{logs:?}");
        logs.remove(0).text
    }
}

fn line(person: u64, who: &str) -> String {
    format!("**Role log**\n{who} got <@&{MEMBER}> (verified by email).")
        .replace("ID", &person.to_string())
}

#[tokio::test]
async fn the_role_log_writes_the_name_as_a_link() {
    let mut someone = member(1, &[]);
    for (nick, global, shown) in [
        (Some("Nick"), Some("Global"), "Nick"),
        (None, Some("Global"), "Global"),
        (None, None, "user-1"),
    ] {
        let rig = Rig::new(builders([])).await;
        someone.nick = nick.map(str::to_owned);
        someone.user.global_name = global.map(str::to_owned);
        someone.user.name = "user-1".into();
        rig.fakes.world.join(someone.clone());
        rig.gives(1, "verified by email").await;
        let link = format!("[@{shown}](<https://discord.com/users/ID>)");
        assert_eq!(rig.role_log().await, line(1, &link));
    }
}

#[tokio::test]
async fn a_name_cannot_break_the_link_the_line_or_ping() {
    for (name, shown) in [
        ("a](<https://x.test>) **b**", "ahttpsx.test b"),
        ("two\r\nlines\t\t@everyone", "two lines everyone"),
        ("@everyone", "\u{200b}everyone"),
        ("Here we go", "\u{200b}Here we go"),
        ("_Zoë_ O'Neil-2.", "\\_Zoë\\_ O'Neil-2."),
        ("<@&5> `|~#:\u{202e}\u{3164}x", "5 x"),
        (
            "abcdefghijklmnopqrstuvwxyz01234 6789",
            "abcdefghijklmnopqrstuvwxyz01234",
        ),
    ] {
        let rig = Rig::new(builders([])).await;
        rig.join_as(1, name);
        rig.gives(1, "verified by email").await;
        let link = format!("[@{shown}](<https://discord.com/users/ID>)");
        assert_eq!(rig.role_log().await, line(1, &link), "{name:?}");
    }
}

#[tokio::test]
async fn the_role_log_keeps_the_mention_without_a_name() {
    for fault in [Fault::None, Fault::LookupFails, Fault::SlowLookup] {
        let mut rig = Rig::new(builders([])).await;
        quirks(&mut rig, fault);
        match fault {
            // Not in the server.
            Fault::None => {}
            _ => rig.join_as(1, "Nick"),
        }
        rig.gives(1, "verified by email").await;
        let started = std::time::Instant::now();
        assert_eq!(rig.role_log().await, line(1, "<@ID>"), "{fault:?}");
        assert!(started.elapsed() < Duration::from_secs(5), "{fault:?}");
    }
    let rig = Rig::new(builders([])).await;
    rig.join_as(1, "🎉 **");
    rig.gives(1, "verified by email").await;
    assert_eq!(rig.role_log().await, line(1, "<@ID>"));
}

#[tokio::test]
async fn names_that_would_make_the_message_too_long_stay_mentions() {
    let rig = Rig::new(builders([])).await;
    let first = 1_000_000_000_000_000_000;
    let people = first..first + u64::try_from(state::LOG_LINES).unwrap();
    for person in people.clone() {
        rig.join_as(person, &"_".repeat(32));
        rig.gives(person, REASON).await;
    }
    let message = rig.role_log().await;
    assert!(message.chars().count() <= 2000, "{message}");
    for person in people {
        assert!(message.contains(&format!("\n<@{person}> got")), "{message}");
    }
}

#[tokio::test]
async fn nobody_is_looked_up_in_practice_mode() {
    let mut rig = Rig::new(builders([])).await;
    quirks(&mut rig, Fault::NoLookups);
    rig.gives(1, "verified by email").await;
    rig.fakes.context.outbound.practice_from_now_on();
    rig.tick().await;
    assert_eq!(rig.notices_with("**Role log**"), 0);
}
