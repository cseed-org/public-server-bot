# Verification

A person proves their cseed membership with a code sent to their school address, and gets the Member role. [Settings](configuration.md#verification).

## Invitations

- Whoever joins after the bot's first start gets one direct message, after Discord's join screening. Bots, people with the Member role and people who were there before get none.
- **Remind me** sends one reminder after 3 days. After **No thanks**, the bot never writes to them again by itself.
- If Discord limits the messages, they pause for 24 hours and officers are told.
- Some people do not accept direct messages, so post the button in a channel too, with `/verification-button`. In practice mode it posts nothing.

## Verify

1. The person enters an address that ends in `@uw.edu` or `@cs.washington.edu`.
2. The bot always says the same: if the address belongs to a member, a code is on its way. **It never tells anyone whether an address belongs to a member** until its code is entered.
3. With the right code, the bot links the account to the membership and gives the Member role. If Discord fails, it keeps trying.

One membership belongs to one Discord account. A right code for a membership that is linked to another changes nothing, and officers get a notice.

## Come back

**A member who leaves the server and returns gets the Member role again**, without a code or an invitation, however long they were away, if the bot sees them join, and it or the website still knows their account.

- The bot looks in its own database, which forgets people 30 days after they leave, and then asks the website whether the account is [on a member card](#accounts-on-the-member-card). The website knows only accounts that the bot sent it.
- If the bot was off when someone returned, they verify again.
- The role comes within about a minute, or after Discord's join screening.
- If the website does not answer, the bot asks again every 2 minutes, and the invitation waits up to 10 minutes. If the website refuses, the invitation goes out at once, and the bot asks again after 6 hours or a restart. It stops after about a day, or when officers give the role. Until then, the role still comes once there is an answer.
- If the website refuses a question because of one account in it, the bot asks in smaller parts and goes on without that account.
- An account whose membership is linked to another one gets nothing by itself, and neither does one whose member has two accounts on the website. They have to verify, or ask officers. Only someone whom the bot meets for the first time gets [an invitation](#invitations).
- A role that officers took from someone who stayed in the server is not given back. If that person leaves and returns, it is.

## Limits

| Limit | Value |
| --- | --- |
| A code works | once, for 10 minutes, with 5 tries |
| Between two requests | 60 seconds |
| Codes for one person | 3 a day |
| Codes for one address | 4 a day and 12 in 30 days, at most 3 of the 12 for one person |
| Requests from everyone together | 40 a day. After 20, Discord accounts younger than 30 days get none |
| Wrong codes before only an officer can help | 20 for a person |
| Wrong codes before an address gets no more codes | 20 in 30 days, at most 6 of them counted for one person |

Officers are told when the day's requests run out, several accounts use up one address, or 50 wrong codes come in 24 hours. `/roles-forget` resets a person's limits.

## Accounts on the member card

With `VERIFICATION_LINK_TOKEN_FILE`, the bot sends the website the Discord ID and username of everyone who verified, for officers to see in the dashboard. It does so after someone verifies, at each start and every 6 hours. An account that the website refuses does not stop the others.

**The bot never takes an account off the website**, not after `/roles-forget` and not after someone leaves. It stays until the membership is verified with another account, officers remove the member in the dashboard, or [someone deletes it](roles.md#delete-a-persons-data).

**After a start with an empty database**, the bot asks the website about everyone with the Member role, 100 people every 20 seconds, and links those it can. Then it tells officers how many.
