# Security policy

Only the `main` branch gets security fixes. Forks are not supported.

## Report privately

Use [GitHub private vulnerability reporting](https://github.com/cseed-org/public-server-bot/security/advisories/new). Never put exploit details, credentials or personal data in a public issue. If the link fails, ask a maintainer for a private channel, without details.

Include the commit, the impact, steps to reproduce with a minimal proof of concept, and redacted logs. Do not collect other people's data.

We aim to acknowledge a report within **3 business days**, assess it within **7 business days**, and send updates every **14 days** until it is resolved. These are targets, not guarantees. We agree on the fix and the time of disclosure with you.

## Scope

- Getting a role without being entitled to it, or one with admin or moderation powers.
- Learning from the bot whether someone is a member, or other personal data.
- Reading, logging or storing messages that do not directly @mention the bot.
- Tokens, keys, emails or codes in logs, errors, the database or the image.
- Making the bot ping people, or write to people who did not ask for it.
- Changes made in practice mode, except the [three that are intended](docs/configuration.md#practice-mode). A button may update the message it belongs to, for everyone who sees it.
- The container's isolation, and the GitHub Actions workflows.

**Someone's Member role may come from the older bot, which did not check as strictly. Do not protect anything sensitive with this role.**

Out of scope: support, feature requests, other services' vulnerabilities, and missing hardening without a shown impact.

Test locally or where you have explicit permission. No denial of service, social engineering, physical attacks, credential stuffing, or tests against other people's accounts.

## Safe harbor

CSEED will not pursue legal action for good-faith research that follows this policy: minimize access, stop if you meet sensitive data, keep findings private while we coordinate a fix, and report promptly. This covers only CSEED's rights. It cannot authorize testing of third-party systems or waive others' rights. There is no promised bounty.
