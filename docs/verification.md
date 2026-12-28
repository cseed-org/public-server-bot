# Verification

A person proves their cseed membership with a code sent to their school address, and gets the Member role. The settings are in [Configuration](configuration.md#verification).

## Invitations

- Whoever joins after the bot's first start gets one direct message, once they have finished Discord's join screening. People who were there before get none, nor do bots and people who have the Member role.
- **Verify** starts. **Remind me** sends one reminder after 3 days. After **No thanks**, the bot never writes to them again by itself.
- One message goes out every 20 seconds at most. If Discord limits the bot's direct messages, they pause for 24 hours and officers are told.
- A message that may have arrived is never sent again. Some people do not accept direct messages, so post the button in a channel too: `/verification-button`, only for officers. In practice mode the command posts nothing.

## Verify

1. The person enters an address that ends in `@uw.edu` or `@cs.washington.edu`.
2. The bot always says the same: if the address belongs to a member, a code is on its way. **It never tells anyone whether an address belongs to a member** until its code is entered.
3. The bot asks the website for the membership, and Resend sends the code.
4. With the right code, the bot links the Discord account to the membership and gives the Member role. If Discord fails, it keeps trying.
5. **Use my cseed name** is offered afterwards.

One membership belongs to one Discord account. A right code for a membership that is linked to another account changes nothing, and officers get a notice.

**Get help** needs the [roles](roles.md) feature, and so do all notices to officers.

## Limits

| Limit | Value |
| --- | --- |
| A code works | once, for 10 minutes, with 5 tries |
| Between two requests | 60 seconds |
| Codes for one person | 3 a day |
| Codes for one address | 4 a day and 6 in 30 days, at most 3 of the 6 for one person |
| Requests from everyone together | 40 a day. Once 20 are used, Discord accounts younger than 30 days get none |
| Wrong codes before only an officer can help | 20 for a person; the same for an address, which takes several people |

Officers are told when a day's requests run out, when several accounts use up one address, and after 50 wrong codes in 24 hours. `/roles-forget` resets a person's limits.

## Accounts on the member card

With `VERIFICATION_LINK_TOKEN_FILE`, the bot sends the website the Discord ID and username of everyone who verified, so that officers see them in the dashboard.

- It does this after someone verifies, and for everyone at each start and every 6 hours. If the website is down, it tries again after 5 minutes, and verification still works. If the website refuses the token, the next try is up to 6 hours later, or at a restart.
- [PRIVACY.md](../PRIVACY.md) must say so before you turn it on.
- **The bot never takes an account off the website**, not after `/roles-forget` and not after someone leaves. It stays until the same membership is verified with another account, officers remove the member in the dashboard, or whoever manages the website's database deletes that row, as [its guide](https://github.com/cseed-org/cseed-landing-page/blob/main/backend/README.md#discord-accounts) says. Run `/roles-forget` first, or the bot sends the account again.

## Other texts

`VERIFICATION_MESSAGES_FILE` names a file that replaces [messages.txt](../src/features/verification/messages.txt). It must have all the same parts.
