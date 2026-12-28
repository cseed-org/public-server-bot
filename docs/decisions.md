# Decisions

Why the bot is built this way, and what would reopen each choice. "(proposed)" marks what neither the repository nor its history records. How it fits together is in [Architecture](architecture.md).

## Rust

**Chosen:** a rewrite in Rust that replaced a Python bot in December 2026.

- The history does not say why Rust was picked over another language.
- (proposed) The compiler catches many mistakes before a release, and the bot runs in 256 MB on a Raspberry Pi, from an image without a shell or a package manager.

**Reopen when** (proposed) nobody in the club can maintain Rust.

## One process

**Chosen:** one program with one Discord connection and no open ports, for a single server.

- It needs no port: it calls the dashboard, and the container's health check reads a file.
- The cost: an update or a new setting stops everything for a moment, and events meanwhile are missed. Each feature catches up from the member list or its own tables.

**Reopen when** (proposed) the bot must serve more than one server.

## SQLite

**Chosen:** one SQLite file, owned by one thread.

- Every committed change survives a power cut (`synchronous=FULL`), and deleted data is overwritten (`secure_delete`).
- The health check only reads while all is well, to spare the SD card.
- The cost: there are no backups yet, so [a lost file](deploy/troubleshooting.md#start-with-a-new-database) loses who verified.

**Reopen when** (proposed) more than one program must write the data.

## No AI answers

**Chosen:** @mentions get only texts that officers approved, chosen by exact words. The Python bot sent direct messages to Gemini to find names and addresses in them.

- The bot never says something that no officer read, and sends nobody's message to another service.
- It must always have a fitting text for people at risk, so it does not start without those.
- The cost: it answers only questions that somebody wrote down, and offers buttons for the rest.

**Reopen when** (proposed) officers want free answers, and accept that members' messages go to an AI service. [PRIVACY.md](../PRIVACY.md) promises the opposite today.

## Practice mode

**Chosen:** the bot changes nothing outside itself until someone turns practice mode off.

- There is no test server, so the real one is where a setup is tried.
- One place enforces it, `Outbound`, so that a feature cannot forget it. Only an exact `false` turns it off, because a typo must not.

**Reopen when** (proposed) there is a test server with its own dashboard and website.

## Restart for new settings

**Chosen:** the bot saves accepted settings and stops, and Docker starts it with them.

- Settings from the dashboard go through the same checks at the same place as those from the files.
- (proposed) No part has to cope with a role or channel that changes while it works.
- The cost: a few seconds offline each time.

**Reopen when** (proposed) settings change so often that restarts disturb people.
