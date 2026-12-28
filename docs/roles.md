# Roles

The Launchpad roles, the questions that officers decide, and the officer channel. The settings are in [Configuration](configuration.md#roles).

Only people with the officer role can use the commands and buttons for officers. Discord shows the commands to people with Manage Roles, which server admins can change.

## Launchpad roles

Every 10 minutes, the bot reads the officer dashboard's Launchpad list and gives each listed person in the server the Builder or Mentor role.

- It does not give a role again that someone took away by hand, until the person leaves and comes back.
- The bot's own role must be **above** every role that it gives, and it needs Manage Roles. It refuses a role with any permission that is not on its list of harmless ones, such as moderating or managing the server. It cannot see what a channel's own settings add to a role.

## Requests for help

**Get help** and **Can't use that address** put a question in the officer channel. **Approve** gives the Member role, and **Deny** does not. A request **does not prove a membership**: check who the person is first. Each person can ask 3 times in 30 days.

## Role reviews

Once a day, the bot looks for people whose role may have to go: the Member role if the membership linked to it is gone, and a Launchpad role that the bot gave if the person is off the list. It asks officers and **changes nothing by itself**. After **Keep**, it does not ask about that person and role again.

If a list looks wrong, for example because many people are missing from it, the bot asks nothing about it and tells officers. If it is right, such as after the last cohort, press **The new list is right**. That counts for an hour.

## Alerts

The officer channel gets every role change, notices about second accounts, and a message when something stops working and when it works again. A problem that may pass by itself is reported after 5 minutes, and one that lasts is repeated once a day.

`/roles-summary` shows the last 24 hours, what waits for officers, how many people's data waits to be deleted, what does not work, and who can see the officer channel if notices are held back.

## The officer channel

Notices name people, so they go out only while the bot knows that the channel is private.

- **Who may see it:** the officer role, the bot, the server's owner, roles with Administrator, and the roles and people in `ROLES_OFFICER_CHANNEL_VIEWERS`. Everyone and the Member, Builder and Mentor roles can never be added. Someone let in by name counts as a stranger, even an officer, unless listed there.
- **When it checks:** at the start, after Discord reports a change to the channel or a role, after a reconnect, and every 30 minutes.
- **While it is not private,** or the bot cannot tell, notices wait and the bot is unhealthy. The log gives the reason, with role IDs but no people.

## Delete a person's data

1. If they are still on the Launchpad list, remove them there first. Otherwise, if they do not have the role, the bot gives it to them within minutes and stores that.
2. Run `/roles-forget`, with the person or, if they left, their Discord ID. Press **Delete**. This cannot be undone.
3. If they should no longer have the Member role or a Launchpad role, take it away in Discord. The bot does not ask about it again, and another account can then use their membership.
4. Delete by hand what the bot's answer lists.

It works in practice mode too, but messages in the officer channel that name the person are changed only once practice mode is off. If the database is damaged, nothing is deleted: [repair it](deploy/troubleshooting.md#a-damaged-database), then run the command again.

It does not reach:

- The bare Discord ID in the list of people the bot has met, without which it would invite them again.
- Role log messages and notices about second accounts in the officer channel.
- Messages there about other people's requests that an officer decided. They can still name that officer.
- [The account on the member card](verification.md#accounts-on-the-member-card).
- Emails at Resend, which stay for 30 days.

[PRIVACY.md](../PRIVACY.md#how-to-have-your-data-deleted) is what members were promised.

## People who leave

30 days after someone left, the bot deletes the same data by itself.

- The 30 days start when Discord reports it, or when the comparison with the member list, every 6 hours, finds the person missing and Discord confirms it. They end if the person comes back.
- They start again for everyone if the bot saw no complete member list for 12 hours, or its clock moved. Someone may have come back and left again meanwhile.
- If many people seem to have left at once, officers have to confirm it first.
- Just before deleting, the bot asks Discord again, and waits if the answer is unclear.
- `/roles-summary` says why if someone waits for over 60 days.
