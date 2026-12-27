//! What happens after a button or form.

use super::{
    Verification,
    address::Address,
    codes::{
        self, Begun, Entry, Person, REQUESTS_FOR_NEW_ACCOUNTS, REQUESTS_PER_DAY, ROLE_REASON,
        Refusal, Request,
    },
    deliveries::Place,
    keys::{self, Binding},
    people, ui,
};
use crate::{
    error::{Failure, SendError},
    features::Context,
    outbound::{Mail, Outgoing, RoleAction, RoleChange, Sent},
};
use rusqlite::{OptionalExtension as _, params};
use secrecy::SecretString;
use twilight_model::{application::interaction::Interaction, guild::Member};

/// Discord counts account age from its own start, in the top bits of an ID.
const DISCORD_START_MS: i64 = 1_420_070_400_000;
const DAY: i64 = 24 * 60 * 60;
const OLD_ACCOUNT: i64 = 30 * DAY;

/// The same alert is not sent again for this long.
const ALERT_PERIOD: i64 = 6 * 60 * 60;

/// Discord's limit for a nickname.
const LONGEST_NICKNAME: usize = 32;

/// Up to how many of the day's requests this account may still ask.
fn day_limit(who: Person, now: i64) -> i64 {
    let created = (who.get() >> 22).cast_signed() + DISCORD_START_MS;
    if now - created / 1000 >= OLD_ACCOUNT {
        REQUESTS_PER_DAY
    } else {
        REQUESTS_FOR_NEW_ACCOUNTS
    }
}

/// A name as Discord accepts it, or `None` if nothing is left of it.
fn nickname(name: &str) -> Option<String> {
    let clean: String = name.chars().filter(|c| !c.is_control()).collect();
    // Discord counts UTF-16.
    let mut length = 0;
    let short: String = clean
        .trim()
        .chars()
        .take_while(|c| {
            length += c.len_utf16();
            length <= LONGEST_NICKNAME
        })
        .collect();
    let short = short.trim_end();
    (!short.is_empty()).then(|| short.to_owned())
}

async fn cancel(request: String, context: &Context) -> Result<(), Failure> {
    let cancelled = context.store.call(move |db| codes::cancel(db, &request));
    Ok(cancelled.await?)
}

/// An accepted request for a code, whose answer the person has.
pub(super) struct Delivery {
    from: Box<Interaction>,
    started: Started,
}

struct Started {
    address: Address,
    code: String,
    request: String,
    begun: Begun,
}

impl Verification {
    /// The email form. The answer is complete before the lookup starts, so neither its words nor
    /// its timing can tell whether the address belongs to a member. [`Self::look_up`] does the rest.
    pub(super) async fn email_sent(
        &self,
        from: &Interaction,
        who: Person,
        context: &Context,
    ) -> Result<(), Failure> {
        let mut started = None;
        let answered = self
            .answer(from, context, async {
                let (answer, request) = self.start(from, who, context).await?;
                started = request;
                Ok(answer)
            })
            .await;
        let Some((started, place)) = started else {
            return answered;
        };
        if answered.is_err() {
            // They were not told that a code is coming, so do not count this request.
            cancel(started.request, context).await?;
            return answered;
        }
        let begun = started.begun;
        place.send(Delivery {
            from: Box::new(from.clone()),
            started,
        });
        // Not before the answer, which must not take longer than usual.
        if begun.used_up {
            self.alert_shared_address(context).await;
        }
        self.alert_requests(begun.number, context).await;
        Ok(())
    }

    /// Looks up the address and makes its code usable. Returns the email to send, if any.
    pub(super) async fn look_up(
        &self,
        delivery: Delivery,
        context: &Context,
    ) -> Result<Option<Mail>, Failure> {
        let Delivery { from, started } = delivery;
        let from = &*from;
        let membership = match context.member_lookup.find(started.address.secret()).await {
            Ok(membership) => membership,
            Err(error) => {
                let text = "Nobody can verify: the membership lookup is failing";
                self.alert("lookup", text, Some(error), context).await;
                let request = started.request;
                context
                    .store
                    .call(move |db| codes::lookup_failed(db, &request))
                    .await?;
                // This would have failed for any address, so saying it gives nothing away.
                context.interactions.edit(from, &self.trouble()).await?;
                return Err(error.into());
            }
        };
        self.prepare(from, started, membership, context).await
    }

    /// Everything that is decided before the lookup.
    async fn start(
        &self,
        from: &Interaction,
        who: Person,
        context: &Context,
    ) -> Result<(Outgoing, Option<(Started, Place)>), Failure> {
        let texts = &self.0.texts;
        let address = ui::typed(from).and_then(Address::parse);
        let Some(address) = address else {
            let choices = [ui::TRY_AGAIN, ui::HELP];
            return Ok((ui::message(&texts.bad_address, &choices), None));
        };
        if let Err(answer) = self.check(who, context).await? {
            return Ok((answer, None));
        }
        let now = context.clock.now();
        // The same for every address. Never add a refusal here that depends on what the mail
        // service did.
        let Some(place) = self.0.deliveries.place() else {
            tracing::error!("too many requests for codes are waiting; one was refused");
            return Ok((self.trouble(), None));
        };
        let day_limit = day_limit(who, now);
        let code = keys::new_code()?;
        let request = keys::new_request()?;
        let address_hash = self.0.keys.address_hash(&address);
        let binding = Binding {
            request: &request,
            person: who,
            address_hash: &address_hash,
        };
        let record = Request {
            id: request.clone(),
            person: who,
            code_hash: self.0.keys.code_hash(&binding, &code),
            address_hash,
        };
        let begun = context
            .store
            .call(move |db| codes::begin(db, &record, day_limit, now))
            .await?;
        let begun = match begun {
            Ok(begun) => begun,
            Err(refusal) => return Ok((self.refusal(refusal), None)),
        };
        let choices = [ui::ENTER, ui::RESEND, ui::HELP_LAPSED, ui::HELP];
        let started = Started {
            address,
            code,
            request,
            begun,
        };
        Ok((
            ui::message(&texts.code_sent, &choices),
            Some((started, place)),
        ))
    }

    fn refusal(&self, refusal: Refusal) -> Outgoing {
        let texts = &self.0.texts;
        match refusal {
            Refusal::Cooldown => ui::message(&texts.cooldown, &[ui::ENTER, ui::RESEND, ui::HELP]),
            Refusal::PersonLimit => {
                ui::message(&texts.person_limit, &[ui::ENTER, ui::HELP_TOO_MANY])
            }
            Refusal::AddressLimit => {
                ui::message(&texts.address_limit, &[ui::ENTER, ui::HELP_TOO_MANY])
            }
            Refusal::Locked => ui::message(&texts.locked, &[ui::HELP_TOO_MANY]),
            Refusal::Capacity => ui::message(&texts.capacity, &[ui::ENTER, ui::HELP]),
        }
    }

    async fn prepare(
        &self,
        from: &Interaction,
        started: Started,
        membership: Option<String>,
        context: &Context,
    ) -> Result<Option<Mail>, Failure> {
        let now = context.clock.now();
        let request = started.request.clone();
        // From here on, an address that is used up is one that belongs to nobody.
        let membership = membership.filter(|_| !started.begun.used_up);
        let send = context
            .store
            .call(move |db| codes::ready(db, &request, membership.as_deref(), now))
            .await?;
        if !send {
            return Ok(None);
        }
        let username = from.author().map_or("", |user| user.name.as_str());
        let (subject, text) = self.0.texts.email(username, &started.code);
        Ok(Some(Mail {
            to: started.address.secret().clone(),
            subject,
            text: SecretString::from(text),
            idempotency_key: format!("verification-{}", started.request),
        }))
    }

    /// No answer to a person may wait for this, or depend on how it ends.
    pub(super) async fn send_code(&self, mail: Mail, context: &Context) -> Result<(), Failure> {
        if let Err(error) = context.outbound.mail(&mail).await {
            let text = "A verification email could not be sent";
            self.alert("mail", text, Some(error), context).await;
            return Err(error.into());
        }
        Ok(())
    }

    /// Tells officers once a day when the day's requests are used up, for new accounts or for all.
    async fn alert_requests(&self, number: i64, context: &Context) {
        let (name, text) = if number >= REQUESTS_PER_DAY {
            let text = format!(
                "All of today's {REQUESTS_PER_DAY} requests for codes are used. People can still \
                 press Get help"
            );
            ("full", text)
        } else if number >= REQUESTS_FOR_NEW_ACCOUNTS {
            let text = format!(
                "Discord accounts younger than 30 days can get no more codes today: {number} of \
                 today's {REQUESTS_PER_DAY} requests for codes are used. The rest are kept for \
                 older accounts"
            );
            ("new_accounts", text)
        } else {
            return;
        };
        self.alert_every(DAY, name, &text, None, context).await;
    }

    /// It does not say which address, not even to the officers.
    async fn alert_shared_address(&self, context: &Context) {
        let text = "Several Discord accounts together used up the codes or the tries for one \
                    address. Someone may be guessing, or keeping its owner from verifying";
        self.alert("address", text, None, context).await;
    }

    /// The code form.
    pub(super) async fn code_sent(
        &self,
        from: &Interaction,
        who: Person,
        context: &Context,
    ) -> Result<(), Failure> {
        let mut used_up = false;
        let work = self.enter_code(from, who, &mut used_up, context);
        let answered = self.answer(from, context, work).await;
        // Not before the answer, which must not take longer than usual.
        if used_up {
            self.alert_shared_address(context).await;
        }
        answered
    }

    async fn enter_code(
        &self,
        from: &Interaction,
        who: Person,
        used_up: &mut bool,
        context: &Context,
    ) -> Result<Outgoing, Failure> {
        let texts = &self.0.texts;
        if let Err(answer) = self.check(who, context).await? {
            return Ok(answer);
        }
        // Text that cannot be a code counts as a wrong one, like any other.
        let code = ui::typed(from).and_then(keys::typed_code);
        let code = code.unwrap_or_default();
        let now = context.clock.now();
        let settings = self.0.clone();
        let entry;
        (entry, *used_up) = context
            .store
            .call(move |db| codes::enter(db, &settings.keys, who, &code, now))
            .await?;
        if matches!(entry, Entry::Wrong { .. } | Entry::OutOfTries) {
            self.watch_failures(context).await?;
        }
        Ok(match entry {
            Entry::NoCode => ui::message(&texts.no_code, &[ui::RESEND, ui::HELP]),
            Entry::AlreadyLinked => ui::message(&texts.already_verified, &[]),
            Entry::Wrong { left } => {
                let text = texts.wrong_code.replace("{left}", &left.to_string());
                ui::message(text, &[ui::ENTER, ui::RESEND, ui::HELP])
            }
            Entry::OutOfTries => ui::message(&texts.out_of_tries, &[ui::RESEND, ui::HELP]),
            Entry::Locked => ui::message(&texts.locked, &[ui::HELP_TOO_MANY]),
            Entry::OtherAccount(other) => {
                self.report_other_account(who, other, context).await;
                ui::message(&texts.other_account, &[ui::HELP_SECOND_ACCOUNT])
            }
            Entry::Linked => {
                // A failure is not this person's problem: they are linked, and the background job
                // tries again.
                let has_role = self.give_role(who, context).await.unwrap_or_else(|error| {
                    tracing::warn!("the Member role will be tried again: {error}");
                    false
                });
                let first = if has_role {
                    &texts.verified
                } else {
                    &texts.role_delayed
                };
                let text = format!("{first}\n\n{}", texts.welcome);
                ui::message(text, &[ui::NICKNAME])
            }
        })
    }

    async fn watch_failures(&self, context: &Context) -> Result<(), Failure> {
        let now = context.clock.now();
        let count = context
            .store
            .call(move |db| codes::failures_today(db, now))
            .await?;
        if count >= codes::FAILURES_ALERT {
            let text = "Someone may be guessing verification codes: 50 or more were wrong in the \
                        last 24 hours";
            self.alert("failures", text, None, context).await;
        }
        Ok(())
    }

    async fn report_other_account(&self, who: Person, other: Option<Person>, context: &Context) {
        let text = match other {
            Some(other) => format!(
                "<@{who}> entered the right code for a membership that is linked to <@{other}>. \
                 Nothing was changed."
            ),
            None => format!(
                "<@{who}> entered the right code for a second membership. Theirs is already \
                 linked to another one. Nothing was changed."
            ),
        };
        let notice = ui::message(text, &[]);
        if let Err(error) = context.outbound.officer_notice(&notice).await {
            tracing::error!("officers were not told about a second account: {error}");
        }
    }

    /// Whether this person can verify now, or what to tell them instead.
    async fn check(
        &self,
        who: Person,
        context: &Context,
    ) -> Result<Result<Member, Outgoing>, Failure> {
        let texts = &self.0.texts;
        Ok(match context.members.fetch(who).await? {
            None => Err(ui::message(&texts.not_in_server, &[])),
            Some(member) if member.pending => Err(ui::message(&texts.screening, &[ui::TRY_AGAIN])),
            Some(member) if member.roles.contains(&self.0.member_role) => {
                Err(ui::message(&texts.already_verified, &[]))
            }
            Some(member) => Ok(member),
        })
    }

    /// Gives the role to someone who is linked. Returns whether they have it now.
    pub(super) async fn give_role(&self, who: Person, context: &Context) -> Result<bool, Failure> {
        let Some(member) = context.members.fetch(who).await? else {
            self.settle_role(who, context).await?;
            return Ok(false);
        };
        if member.pending {
            return Ok(false);
        }
        if !member.roles.contains(&self.0.member_role) {
            let change = RoleChange {
                member: who,
                role: self.0.member_role,
                action: RoleAction::Add,
                reason: ROLE_REASON,
            };
            let result = context.outbound.change_role_if(change, people::role_owed);
            let result = result.await;
            // Unless Discord refused, it may have made the change, even if its answer got lost.
            let maybe_given = matches!(result, Ok(Some(Sent::Yes)) | Err(SendError::Temporary(_)));
            let linked = context.store.call(move |db| people::is_linked(db, who));
            if !linked.await? {
                if maybe_given {
                    self.report_deleted_meanwhile(context).await;
                }
                return Ok(false);
            }
            match result {
                Ok(Some(Sent::Yes)) => {}
                // Practice: still owed, and given after practice mode. None: no longer owed.
                Ok(Some(Sent::Practice) | None) => return Ok(false),
                Err(error) => {
                    let text = "The Member role could not be given. The bot will keep trying";
                    self.alert("role", text, Some(error), context).await;
                    return Err(error.into());
                }
            }
        }
        self.settle_role(who, context).await?;
        Ok(true)
    }

    /// Their entry in the role log is gone too, so nothing else would tell officers.
    async fn report_deleted_meanwhile(&self, context: &Context) {
        let text = "An officer deleted someone's data just as the bot was giving them the Member \
                    role, so they may have the role now. The bot no longer knows who it was. \
                    Please check in Discord the people whose data was deleted in the last few \
                    minutes.";
        let notice = ui::message(text, &[]);
        if let Err(error) = context.outbound.officer_notice(&notice).await {
            tracing::error!("officers were not told to check a deleted person's role: {error}");
        }
    }

    async fn settle_role(&self, who: Person, context: &Context) -> Result<(), Failure> {
        let settled = context.store.call(move |db| people::role_settled(db, who));
        Ok(settled.await?)
    }

    pub(super) async fn nickname(
        &self,
        who: Person,
        context: &Context,
    ) -> Result<Outgoing, Failure> {
        let texts = &self.0.texts;
        let membership: Option<String> = context
            .store
            .call(move |db| {
                db.query_row(
                    "SELECT membership_id FROM members WHERE discord_id = ?1",
                    params![codes::sql(who)],
                    |row| row.get(0),
                )
                .optional()
            })
            .await?;
        let name = match membership {
            Some(membership) => context.member_lookup.display_name(&membership).await?,
            None => None,
        };
        let Some(name) = name.as_deref().and_then(nickname) else {
            return Ok(ui::message(&texts.nickname_unknown, &[]));
        };
        if context.members.fetch(who).await?.is_none() {
            return Ok(ui::message(&texts.not_in_server, &[]));
        }
        // The server's owner, for example, can only do it themselves.
        let text = match context.outbound.set_nickname(who, &name).await {
            Ok(_) => &texts.nickname_set,
            Err(_) => &texts.nickname_failed,
        };
        Ok(ui::message(text, &[]))
    }

    pub(super) async fn remind(&self, who: Person, context: &Context) -> Result<Outgoing, Failure> {
        let now = context.clock.now();
        let planned = context.store.call(move |db| people::remind(db, who, now));
        let text = if planned.await? {
            &self.0.texts.reminder_set
        } else {
            &self.0.texts.reminder_used
        };
        Ok(ui::message(text, &[]))
    }

    pub(super) async fn decline(
        &self,
        who: Person,
        context: &Context,
    ) -> Result<Outgoing, Failure> {
        let now = context.clock.now();
        let declined = context.store.call(move |db| people::decline(db, who, now));
        declined.await?;
        Ok(ui::message(&self.0.texts.declined, &[]))
    }

    /// The officers' command. Server admins can show it to anyone, so check the role here.
    pub(super) async fn post_button(
        &self,
        from: &Interaction,
        context: &Context,
    ) -> Result<Outgoing, Failure> {
        let roles = from.member.as_ref().map(|member| &member.roles);
        if !roles.is_some_and(|roles| roles.contains(&self.0.officer_role)) {
            return Ok(ui::message("Only officers can use this command.", &[]));
        }
        let channel = from
            .channel
            .as_ref()
            .ok_or(Failure("a command does not say its channel"))?;
        let message = ui::message(&self.0.texts.channel, &[ui::VERIFY, ui::HELP]);
        let text = match context.outbound.post(channel.id, None, &message).await {
            Ok(Sent::Yes) => "Posted. You can pin the message, and delete older ones.".to_owned(),
            Ok(Sent::Practice) => "Practice mode is on, so nothing was posted.".to_owned(),
            Err(error) => format!("It could not be posted: {error}."),
        };
        Ok(ui::message(text, &[]))
    }

    /// Tells the officers, unless they were told the same thing a short while ago.
    pub(super) async fn alert(
        &self,
        name: &'static str,
        text: &str,
        error: Option<SendError>,
        context: &Context,
    ) {
        self.alert_every(ALERT_PERIOD, name, text, error, context)
            .await;
    }

    async fn alert_every(
        &self,
        period: i64,
        name: &'static str,
        text: &str,
        error: Option<SendError>,
        context: &Context,
    ) {
        let now = context.clock.now();
        let mark = format!("alert:{name}");
        let told = mark.clone();
        let new = context
            .store
            .call(move |db| people::mark(db, &told, period, now))
            .await;
        // Without the database, telling them twice is better than not at all.
        if !new.unwrap_or(true) {
            return;
        }
        let text = match error {
            Some(error) => format!("{text}: {error}."),
            None => format!("{text}."),
        };
        let notice = ui::message(text, &[]);
        if let Err(error) = context.outbound.officer_notice(&notice).await {
            tracing::error!(alert = name, "officers could not be told: {error}");
            let _ = context
                .store
                .call(move |db| people::unmark(db, &mark))
                .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use twilight_model::id::Id;

    #[test]
    fn accounts_are_new_for_thirty_days() {
        // Discord's own example ID, made on 2016-04-30.
        let made = 1_462_015_105;
        let who = Id::new(175_928_847_299_117_063);
        assert_eq!(day_limit(who, made), 20);
        assert_eq!(day_limit(who, made + OLD_ACCOUNT - 60), 20);
        assert_eq!(day_limit(who, made + OLD_ACCOUNT + 60), 40);
    }

    #[test]
    fn a_nickname_fits_discord() {
        assert_eq!(nickname(" Ada\n L ").as_deref(), Some("Ada L"));
        assert_eq!(nickname(&"x".repeat(40)).unwrap().len(), 32);
        assert_eq!(nickname(&"😀".repeat(40)).unwrap().chars().count(), 16);
        assert_eq!(nickname(" \n"), None);
    }
}
