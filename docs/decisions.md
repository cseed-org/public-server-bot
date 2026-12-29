# Decisions

"(proposed)" marks what neither the repository nor its history records.

## Rust

A rewrite in Rust replaced a Python bot in December 2026.

- (proposed) The compiler catches many mistakes, and the bot runs in 256 MB on a Raspberry Pi.
- **Reopen when** (proposed) nobody in the club can maintain Rust.

## One process

One program with one Discord connection and no open ports, for one server.

- The cost: an update or a new setting stops everything for a moment. Each feature catches up afterwards.
- **Reopen when** (proposed) the bot must serve more than one server.

## SQLite

One SQLite file, owned by one thread.

- Committed changes survive a power cut, and deleted data is overwritten.
- **Reopen when** (proposed) more than one program must write the data.

## No backups

Nobody copies the database. A bot with an empty one reads who verified back [from the website](verification.md#accounts-on-the-member-card).

- Roles are in Discord, settings in the dashboard, and members' accounts on the website. A backup would add a place, a key and a job to look after, and copies of deleted data.
- The cost: [a lost file](deploy/troubleshooting.md#start-with-a-new-database) loses the rest, such as who wants no messages. Without `VERIFICATION_LINK_TOKEN_FILE`, it loses who verified too.
- **Reopen when** (proposed) the bot stores something that matters and is nowhere else.

## The Member role is for life

A member whose account the bot or the website knows gets it back when the bot sees them return, without a code.

- (proposed) Leaving and returning is common, and a code proves nothing new.
- **Reopen when** (proposed) memberships end.

## No AI answers

@mentions get only texts that officers approved, chosen by exact words. The Python bot sent direct messages to Gemini.

- The bot says nothing that no officer read, and sends nobody's message to another service.
- The cost: it answers only questions that somebody wrote down.
- **Reopen when** (proposed) officers accept that members' messages go to an AI service. [PRIVACY.md](../PRIVACY.md) promises the opposite.

## Practice mode

Until someone turns practice mode off, the bot only logs most of what it would do, with [exceptions](configuration.md#practice-mode).

- There is no test server, so a setup is tried on the real one.
- `Outbound` alone enforces it, so that a feature cannot forget it.
- **Reopen when** (proposed) there is a test server with its own dashboard and website.

## Restart for new settings

The bot saves accepted settings and stops, and Docker starts it with them.

- **Reopen when** (proposed) restarts disturb people.
