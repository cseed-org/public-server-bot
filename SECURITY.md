# Security policy

## Supported versions

Only the `main` branch receives security fixes. Forks are not supported.

## Report privately

Use [GitHub private vulnerability reporting](https://github.com/cseed-org/public-server-bot/security/advisories/new).
Do not publish exploit details, credentials or personal data in public issues.
If private reporting is unavailable, ask a maintainer for a private channel
without disclosing the vulnerability publicly.

Include the affected commit, impact, reproduction steps, a minimal proof of
concept and any relevant redacted logs. Share secrets only through the private
report, and avoid collecting other people's data.

We aim to acknowledge reports within **3 business days**, provide an initial
assessment within **7 business days**, and update confirmed reports at least every
**14 days** until resolution. These are targets, not guarantees. We will agree on
remediation and coordinated disclosure timing with the reporter based on severity.

## Scope

Report vulnerabilities in the bot and its supported deployment, including:

- Getting a role without being entitled to it, or a role with admin or moderation powers.
- Learning whether someone is a member, or any other personal data, from the bot.
- Reading, logging or storing messages that do not directly @mention the bot.
- Tokens, keys, emails or codes in logs, errors, the database or the image.
- Making the bot ping people, or send messages or emails to people who did not ask for them.
- Changes made while practice mode is on. Three kinds are intended: the bot sets its own slash commands on the server, because officers need them to practice, it tells the officer dashboard which settings it uses and how it is doing, and it answers the person who pressed a button or used a command. A new answer in a channel is private, but a button can also update the message it belongs to, and everyone who sees that message sees the change.
- The container's isolation, and the GitHub Actions workflows.

### Known limits of the Python bot

The Python bot still runs until the Rust bot replaces it. It treats a matching name as
enough to give the member role and does not check that a person owns the email they type.
These are documented in the [README](README.md) and need no report. Do not use its member
role to protect sensitive information or privileged operations.

## Out of scope

General support and feature requests, vulnerabilities solely in third-party
services (report those to their owners), and unsupported forks are outside this
project's response scope. Missing optional hardening without demonstrated impact
may be treated as a suggestion. Do not perform denial-of-service, social engineering,
physical attacks, credential stuffing or tests against other people's accounts.
Test locally or in an environment where you have explicit authorization.

## Safe harbor

CSEED will not pursue legal action for good-faith research consistent with this
policy: minimize access, stop if sensitive data is encountered, keep findings
private while coordinating a fix, and report promptly. This commitment covers
only CSEED's rights; it cannot authorize testing of third-party systems or waive
others' rights. There is no promised bounty.
