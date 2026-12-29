//! What practice mode holds back, and what goes out without it.

use super::*;

fn mail() -> Mail {
    Mail {
        to: "person@example.com".into(),
        subject: "subject".into(),
        text: "text".into(),
        idempotency_key: "key-1".into(),
    }
}

fn account() -> MemberAccount {
    MemberAccount {
        membership: "m-1".into(),
        account: Id::new(PERSON),
        username: "synthetic.name".into(),
    }
}

#[tokio::test]
async fn practice_mode_changes_nothing_outside() {
    let fakes = Fakes::with_practice_mode(true);
    let outbound = &fakes.context.outbound;
    let person = Id::new(PERSON);
    assert_eq!(
        outbound.direct_message(person, &note()).await,
        Ok(Sent::Practice)
    );
    assert_eq!(
        outbound.post(Id::new(CHANNEL), None, &note()).await,
        Ok(Sent::Practice)
    );
    let channel = Id::new(CHANNEL);
    let posted = outbound.post_once(channel, None, &note(), 7).await;
    assert_eq!(posted, Ok(Sent::Practice));
    let thread = outbound.open_thread(channel, Id::new(500), "name").await;
    assert_eq!(thread, Ok(None));
    assert_eq!(outbound.mail(&mail()).await, Ok(Sent::Practice));
    let saved = outbound.save_accounts(&[account()]).await;
    assert_eq!(saved, Ok(Sent::Practice));
    assert_eq!(
        outbound.set_nickname(person, "Name").await,
        Ok(Sent::Practice)
    );
    assert_eq!(outbound.officer_notice(&note()).await, Ok(Sent::Practice));
    assert_eq!(outbound.officer_question(&note(), 7).await, Ok(None));
    assert_eq!(
        outbound.edit_officer_notice(Id::new(500), &note()).await,
        Ok(Sent::Practice)
    );
    assert_eq!(outbound.change_role(CHANGE).await, Ok(Sent::Practice));
    // Reading is allowed, so officers hear about a wrong role before practice mode ends.
    assert_eq!(outbound.check_role(CHANGE.role).await, Ok(()));
    assert_eq!(fakes.world.effects(), []);
    assert_eq!(log_statuses(&fakes).await, ["practice"]);
}

#[tokio::test]
async fn outside_practice_mode_everything_is_sent() {
    let fakes = Fakes::new();
    let outbound = &fakes.context.outbound;
    let person = Id::new(PERSON);
    assert_eq!(
        outbound.direct_message(person, &note()).await,
        Ok(Sent::Yes)
    );
    let reply_to = Some(Id::new(500));
    assert_eq!(
        outbound.post(Id::new(CHANNEL), reply_to, &note()).await,
        Ok(Sent::Yes)
    );
    assert_eq!(outbound.mail(&mail()).await, Ok(Sent::Yes));
    let saved = outbound.save_accounts(&[account()]).await;
    assert_eq!(saved, Ok(Sent::Yes));
    assert_eq!(outbound.set_nickname(person, "Name").await, Ok(Sent::Yes));
    assert_eq!(outbound.officer_notice(&note()).await, Ok(Sent::Yes));
    assert_eq!(outbound.change_role(CHANGE).await, Ok(Sent::Yes));
    assert_eq!(
        fakes.world.effects(),
        [
            Effect::DirectMessage(person, note()),
            Effect::ChannelMessage {
                channel: Id::new(CHANNEL),
                reply_to,
                message: note(),
            },
            Effect::Mail {
                to: "person@example.com".into(),
                subject: "subject".into(),
                text: "text".into(),
                idempotency_key: "key-1".into(),
            },
            Effect::Accounts(vec![("m-1".into(), PERSON, "synthetic.name".into())]),
            Effect::Nickname(person, "Name".into()),
            Effect::OfficerNotice(note()),
            Effect::Role(CHANGE),
        ]
    );
    fakes.world.fail_with(Some(SendError::Closed));
    assert_eq!(outbound.change_role(CHANGE).await, Err(SendError::Closed));
    assert_eq!(log_statuses(&fakes).await, ["done", "failed"]);
}
