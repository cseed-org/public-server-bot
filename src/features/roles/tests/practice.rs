//! Practice mode is the emergency stop: what waits for officers must survive it.

use super::*;

impl Rig {
    /// Restarts the bot with practice mode on or off, and the same database.
    pub(super) async fn restart_with(mut self, practice_mode: bool) -> Self {
        let world = &self.fakes.world;
        let senders = Senders {
            direct_messages: world.clone(),
            channels: world.clone(),
            mail: world.clone(),
            accounts: world.clone(),
            roles: world.clone(),
            nicknames: world.clone(),
            officers: world.clone(),
        };
        let context = &mut self.fakes.context;
        let (store, clock) = (context.store.clone(), context.clock.clone());
        context.outbound = Outbound::new(senders, practice_mode, store, clock);
        self.restart(200, builders([])).await
    }

    /// Practice mode is switched on twice before it ends, and once more after that.
    async fn after_practice_mode(self) -> Self {
        let before = self.notices().len();
        let mut rig = self;
        for _ in 0..2 {
            rig = rig.restart_with(true).await;
            rig.minutes(15).await;
        }
        assert_eq!(rig.notices().len(), before);
        for practice_mode in [false, true, false] {
            rig = rig.restart_with(practice_mode).await;
            rig.minutes(15).await;
        }
        rig
    }
}

#[tokio::test]
async fn role_changes_that_wait_are_shown_after_practice_mode() {
    let rig = Rig::new(builders([])).await;
    gives_role(&rig, PERSON).await;
    let rig = rig.restart_with(true).await;
    let practiced = RoleChange {
        member: Id::new(2),
        role: Id::new(MEMBER),
        action: RoleAction::Add,
        reason: "synthetic",
    };
    let sent = rig.fakes.context.outbound.change_role(practiced).await;
    assert_eq!(sent, Ok(Sent::Practice));
    let rig = rig.after_practice_mode().await;
    let notices = rig.notices();
    assert_eq!(rig.notices_with("<@400> got"), 1, "{notices:?}");
    // Nothing happened then, so there is nothing to show.
    assert_eq!(rig.notices_with("<@2>"), 0, "{notices:?}");
}

/// The bot stopped before it could note how a role change ended.
#[tokio::test]
async fn an_unfinished_role_change_is_only_shown_if_it_was_real() {
    for (practice_mode, told) in [(true, 0), (false, 1)] {
        let rig = Rig::new(builders([])).await;
        let rig = rig.restart_with(practice_mode).await;
        rig.sql(|db| {
            db.execute_batch(
                "CREATE TRIGGER stopped BEFORE UPDATE ON role_log
                 BEGIN SELECT RAISE(ABORT, 'synthetic'); END",
            )
        })
        .await;
        let change = RoleChange {
            member: Id::new(PERSON),
            role: Id::new(MEMBER),
            action: RoleAction::Add,
            reason: "synthetic",
        };
        let sent = rig.fakes.context.outbound.change_role(change).await;
        assert_eq!(sent == Ok(Sent::Practice), practice_mode, "{sent:?}");
        rig.sql(|db| db.execute_batch("DROP TRIGGER stopped")).await;

        let rig = rig.restart_with(false).await;
        rig.minutes(15).await;
        let notices = rig.notices();
        assert_eq!(rig.notices_with("so check it"), told, "{notices:?}");
        // Whether the role counts as given out.
        let store = &rig.fakes.context.store;
        let given = state::given(store, change.role, true).await.unwrap();
        assert_eq!(given.len(), told, "{practice_mode}");
    }
}

#[tokio::test]
async fn what_officers_have_to_look_for_waits_for_the_end_of_practice_mode() {
    let rig = Rig::new(builders([])).await;
    rig.sql(|db| {
        db.execute_batch(
            "INSERT INTO roles_left_unsure VALUES (7);
             INSERT INTO roles_redactions VALUES (500, 1, 8)",
        )
    })
    .await;
    let rig = rig.after_practice_mode().await;
    let notices = rig.notices();
    let unsure = rig.notices_with("still names them: 7");
    assert_eq!(unsure, 1, "{notices:?}");
    assert_eq!(rig.notices_with("/1/500"), 1, "{notices:?}");
}

#[tokio::test]
async fn officers_hear_after_practice_mode_that_a_problem_is_solved() {
    let rig = Rig::with(Fakes::new(), 500, json!({})).await;
    rig.minutes(30).await;
    assert_eq!(rig.notices_with("Problem: The officer dashboard"), 1);
    let rig = rig.restart_with(true).await;
    rig.minutes(15).await;
    assert_eq!(rig.roles.alerts.lock().await.failing(), []);
    let rig = rig.after_practice_mode().await;
    let solved = rig.notices_with("Solved: The officer dashboard");
    assert_eq!(solved, 1, "{:?}", rig.notices());
}
