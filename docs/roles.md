# Roles

[Settings](configuration.md#roles). Only the officer role can use the officers' commands and buttons. A press on an old message or a settled request changes nothing, and only that officer sees why. Discord shows the commands to people with Manage Roles.

## Launchpad roles

Every 10 minutes, the bot gives everyone on the dashboard's Launchpad list who is in the server the Builder or Mentor role.

- It does not give back a role that it gave and someone took away by hand, until the person leaves the server and returns. One that someone gave by hand does come back.
- Its own role must be **above** every role that it gives, and it needs Manage Roles. It refuses a role that can moderate or manage, but cannot see what a channel's own settings add to it.

## Requests for help

**Get help** and **Can't use that address** ask in the officer channel. **Approve** gives the Member role. A request **does not prove a membership**: check who the person is first. Each person can ask 3 times in 30 days.

## Role reviews

Once a day, the bot asks officers about people who are off the Launchpad list but have a role that the bot gave. It **changes nothing by itself**. After **Keep**, it does not ask about that person and role again until they return to the list.

If many people are missing from the list, the bot tells officers instead. If it is right, press **The new list is right**, which counts for an hour.

## Alerts

The officer channel gets every role change, notices about second accounts, and what stops and starts working. A problem that may pass is reported after 5 minutes, and repeated once a day. `/roles-summary` shows the last 24 hours, what waits and what does not work.

## The officer channel

Notices name people, so they go out only while the bot knows that the channel is private. Until then they wait, the bot is unhealthy, and the log gives the reason.

A person mentioned there is pinged, if they can see the channel. Roles and everyone never are.

**Who may see it:** the officer role, the bot, the server's owner, roles with Administrator, and `ROLES_OFFICER_CHANNEL_VIEWERS`. The Member, Builder and Mentor roles and everyone can never be added. Someone let in by name counts as a stranger, even an officer, unless listed there.

## Delete a person's data

1. Only if they are leaving Launchpad, remove them from its list first. Someone who stays on it keeps their role. If they do not have it, the bot gives it to them and stores that.
2. Run `/roles-forget` with the person or, if they left, their Discord ID. Press **Delete**. This cannot be undone. Another account can then use their membership.
3. If they should no longer have a role, take it away in Discord. The bot does not ask about it again.
4. Delete by hand what the bot's answer lists.
5. If they also want their account off the member card, ask whoever manages the website's database to [delete that row](https://github.com/cseed-org/cseed-landing-page/blob/main/backend/README.md#discord-accounts). They keep their membership. The account comes back if they verify again.

It works in practice mode too, but messages that name the person change only once that is off. If the database is damaged, nothing is deleted: [repair it](deploy/troubleshooting.md#a-damaged-database) and run the command again.

[PRIVACY.md](../PRIVACY.md#what-remains) lists what remains.

## People who leave

30 days after someone left, and normally up to a day more, the bot deletes the same data by itself.

- The time starts when Discord reports it, or when the check of the member list, every 6 hours, finds the person missing and Discord confirms it. It ends if they return.
- It starts again for everyone if the bot saw no complete list for 12 hours, or its clock moved.
- If many people seem to have left at once, officers have to confirm it first.
