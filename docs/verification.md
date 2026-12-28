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

## Limits

| Limit | Value |
| --- | --- |
| A code works | once, for 10 minutes, with 5 tries |
| Between two requests | 60 seconds |
| Codes for one person | 3 a day |
| Codes for one address | 4 a day and 6 in 30 days, at most 3 of the 6 for one person |
| Requests from everyone together | 40 a day. After 20, Discord accounts younger than 30 days get none |
| Wrong codes before only an officer can help | 20 for a person, and 20 for an address |

Officers are told when the day's requests run out, several accounts use up one address, or 50 wrong codes come in 24 hours. `/roles-forget` resets a person's limits.

## Accounts on the member card

With `VERIFICATION_LINK_TOKEN_FILE`, the bot sends the website the Discord ID and username of everyone who verified, for officers to see in the dashboard. It does so after someone verifies, at each start and every 6 hours.

- [PRIVACY.md](../PRIVACY.md) must say so before you turn it on.
- **The bot never takes an account off the website**, not after `/roles-forget` and not after someone leaves. It stays until the membership is verified with another account, officers remove the member in the dashboard, or whoever manages the website's database [deletes that row](https://github.com/cseed-org/cseed-landing-page/blob/main/backend/README.md#discord-accounts). Run `/roles-forget` first, or the bot sends it again.
