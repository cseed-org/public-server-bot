# Decisions

Why the bot is built this way, and what would reopen each choice. "(proposed)" marks what neither the repository nor its history records.

## Rust

A rewrite in Rust replaced a Python bot in December 2026. The history does not say why Rust.

- (proposed) The compiler catches many mistakes, and the bot runs in 256 MB on a Raspberry Pi.
- **Reopen when** (proposed) nobody in the club can maintain Rust.

## One process

One program with one Discord connection and no open ports, for one server.

- It needs no port: it calls the dashboard, and the health check reads a file.
- The cost: an update or a new setting stops everything for a moment. Each feature catches up afterwards.
- **Reopen when** (proposed) the bot must serve more than one server.

## SQLite

One SQLite file, owned by one thread.

- Committed changes survive a power cut, and deleted data is overwritten.
- The cost: without backups, [a lost file](deploy/troubleshooting.md#start-with-a-new-database) loses who verified.
- **Reopen when** (proposed) more than one program must write the data.

## No AI answers

@mentions get only texts that officers approved, chosen by exact words. The Python bot sent direct messages to Gemini.

- The bot says nothing that no officer read, and sends nobody's message to another service.
- The cost: it answers only questions that somebody wrote down.
- **Reopen when** (proposed) officers accept that members' messages go to an AI service. [PRIVACY.md](../PRIVACY.md) promises the opposite.

## Practice mode

The bot changes nothing outside itself until someone turns practice mode off.

- There is no test server, so a setup is tried on the real one.
- `Outbound` alone enforces it, so that a feature cannot forget it. Only an exact `false` turns it off, because a typo must not.
- **Reopen when** (proposed) there is a test server with its own dashboard and website.

## Restart for new settings

The bot saves accepted settings and stops, and Docker starts it with them.

- Settings from the dashboard and the files go through the same checks.
- (proposed) No part has to cope with a role or channel that changes while it works.
- The cost: a few seconds offline.
- **Reopen when** (proposed) restarts disturb people.
