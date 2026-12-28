# Roles

[Settings](configuration.md#roles). Only people with the officer role can use the officers' commands and buttons. Discord shows the commands to people with Manage Roles.

## Launchpad roles

Every 10 minutes, the bot gives everyone on the dashboard's Launchpad list who is in the server the Builder or Mentor role.

- It does not give back a role that someone took away by hand, until the person leaves and returns.
- Its own role must be **above** every role that it gives, and it needs Manage Roles. It refuses a role with a permission that is not harmless, such as moderating. It cannot see what a channel's own settings add to a role.

## Requests for help

**Get help** and **Can't use that address** ask in the officer channel. **Approve** gives the Member role. A request **does not prove a membership**: check who the person is first. Each person can ask 3 times in 30 days.

## Role reviews

Once a day, the bot asks officers about people whose membership is gone, or who are off the Launchpad list but have a role that the bot gave. It **changes nothing by itself**. After **Keep**, it does not ask about that person and role again.

If a list looks wrong, for example because many people are missing, the bot tells officers instead. If it is right, press **The new list is right**, which counts for an hour.

## Alerts

The officer channel gets every role change, notices about second accounts, and what stops and starts working. A problem that may pass is reported after 5 minutes, and repeated once a day. `/roles-summary` shows the last 24 hours, what waits, what does not work, and who can see the channel if notices are held back.

## The officer channel

Notices name people, so they go out only while the bot knows that the channel is private. Until then they wait, the bot is unhealthy, and the log gives the reason.

**Who may see it:** the officer role, the bot, the server's owner, roles with Administrator, and `ROLES_OFFICER_CHANNEL_VIEWERS`. The Member, Builder and Mentor roles and everyone can never be added. Someone let in by name counts as a stranger, even an officer, unless listed there.

## Delete a person's data

1. If they are still on the Launchpad list, remove them there first. Otherwise, if they do not have the role, the bot gives it to them and stores that.
2. Run `/roles-forget` with the person or, if they left, their Discord ID. Press **Delete**. This cannot be undone.
3. If they should no longer have a role, take it away in Discord. The bot does not ask about it again, and another account can then use their membership.
4. Delete by hand what the bot's answer lists.

It works in practice mode too, but messages that name the person change only once that is off. If the database is damaged, nothing is deleted: [repair it](deploy/troubleshooting.md#a-damaged-database) and run the command again.

[PRIVACY.md](../PRIVACY.md#what-remains) lists what remains, and [Verification](verification.md#accounts-on-the-member-card) how to remove the account on the member card.

## People who leave

30 days after someone left, the bot deletes the same data by itself.

- The time starts when Discord reports it, or when the check of the member list, every 6 hours, finds the person missing and Discord confirms it. It ends if they return.
- It starts again for everyone if the bot saw no complete list for 12 hours, or its clock moved.
- If many people seem to have left at once, officers have to confirm it first.
