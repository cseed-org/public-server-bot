# Answers to @mentions

When someone @mentions the bot in an allowed channel, it starts a thread from the message and replies there with a text that officers approved, from [knowledge/cseed.md](../knowledge/cseed.md). There is no AI. If no text clearly fits, it offers the closest approved questions as buttons, or points to an officer.

An allowed channel is one in [`MENTIONS_CHANNEL_IDS`](configuration.md#mentions), its threads included. Without any, the bot does not even ask Discord for messages.

## Earlier messages

`MENTIONS_READ_EARLIER` lets the bot read earlier messages. **Before you turn it on:**

- It works in every listed channel, **including a private one**, and in private threads that the bot is in. List only channels where that is fine.
- **Keep it off until the [privacy check](development.md#privacy-check) has passed** on a test server without members' messages. There is none yet. Never run the check on the real server.
- Then tell the members in those channels first.
- The bot reads only after an @mention whose question needs the name of a program, as in "when does it start?". It asks for the last 10 messages of that channel or thread, skips bots, and uses at most two, from the last 10 minutes. It stores and logs nothing of them.

## Threads

- **In a channel**, every reply goes into a new public thread. All have the same name, because a name could give away a question about safety. Discord hides a thread after an hour without a message, but **it stays public**, probably even if the person deletes their message.
- **In a thread** of an allowed channel, the bot replies there.
- **Follow-up questions** must @mention the bot again.
- **If a thread cannot be started**, the bot replies in the channel, and tells officers which permission is missing. If the person deleted their message, it says nothing.
- **If Discord's answer is lost**, the bot tries again without posting twice. It would rather stay silent than answer twice.

## Permissions

The bot needs these in each allowed channel. It checks at the start and every hour, and tells officers the first problem.

| Permission | For |
| --- | --- |
| View Channel | Seeing the mention |
| Create Public Threads | Starting the thread |
| Send Messages in Threads | Replying in it |
| Read Message History | Replying to a message, and reading earlier ones |
| Send Messages | Replying in the channel when a thread cannot be started |

A forum works too, without Create Public Threads and Send Messages: the bot answers in the post. A voice channel or the ID of a thread does not work.

## Approve an answer

1. Read the question, its wordings, the answer and the `Note:` in `knowledge/cseed.md`. Check the facts.
2. In a pull request, change `Status: draft` to `Status: approved`.
3. The test `the_shipped_answers_are_valid_and_approvals_fit_their_text` fails and prints the exact line to write, such as `Status: approved 0123456789abcdef`. Paste it.
4. After the merge, [release](releases.md) and [install](deploy/updating.md) a new version, because the file is part of the program.

The code belongs to exactly that question, topic, wordings and answer, and to the "Same words" that affect it. If one changes, the test fails and the bot treats the entry as a draft until an officer reads it again. A change to the word lists in `src/features/mentions/words.rs` withdraws every approval. The code does not prove who approved: the pull request does.

Six texts must always be approved, or the bot does not start with channels set, so that it always has something for people at risk: "No clear answer", "Too many questions", "Closest questions", "Someone may need help", "Thread name" and "I don't feel safe".

## Which questions get an answer

A question must have exactly the words of one wording, in the same order: "can cseed sponsor my company" is not "can my company sponsor cseed". Capitals, punctuation and small words do not matter. The bot never guesses. To make it answer a question, add the wording.

If none fits, the reply has up to three buttons with approved questions that share rare words with it (`src/features/mentions/closest.rs`). They can miss, because the bot does not understand the question. Only the person who presses sees the answer. A button holds nothing about the question, and works after a restart. If its entry was changed or withdrawn, it leads to an officer.

## People at risk

If a message has a word or phrase that can mean self-harm, danger or harassment (`src/features/mentions/safety.rs`), the bot offers only "I don't feel safe". Someone over a limit still gets this, up to 5 times an hour.

The list also catches disguised words, such as "k1ll", "k i l l" and "k*ll", and has a few phrases in Spanish, Chinese, Vietnamese and Korean. Someone who speaks the language should check those that the file does not mark as coming from official pages.

**The list cannot notice everyone. Officers should still read the channel.** What it noticed of messages written to test it:

| Messages | Noticed |
| --- | --- |
| By someone who had not seen the list | 36 of 40 |
| Less direct, from a reviewer | 10 of 20. Most of the others were added |
| Even more indirect | 1 of 10 |
| The latest | 27 of 40. Some of the others were added |
| Harmless, but written to sound alarming | 11 of 20 |

Known misses:

- Hints without a listed word: "im on the roof of my dorm", "i wrote letters to everyone in case im not around next week", "take care of my cat ok".
- Calls for help in the words of an ordinary use that is let through: "the page is not responding and neither is my mom", "she stopped responding to my emails, last one was a goodbye", "i was jumped into the group, they beat me for ten minutes", "i was jumped into the group chat guys car and robbed", "i keep doing something stupid with my code and my wrists", "painful way to set up my own end", "hearing voices wrong or right i dont know anymore".
- Questions that sound ordinary: "is there anyone i can talk to right now, its kinda bad tonight".
- Some letters from other alphabets: "Нurt myself" with a Cyrillic Н.
- The middle of a very long message. Only the start and the end are checked.

So every reply without a clear answer names 911 and 988. But someone over a limit whose message is missed gets that reply only once an hour, and nothing in between.

A missed call for help is worse than a false alarm, so it notices "kill my process" on purpose, and its text fits both. Only a few ordinary uses are let through, such as "the bot is not responding" (`HARMLESS` and `THINGS` in the same file). Do not add more.

## Limits and stored data

| Limit | Value |
| --- | --- |
| Answers for one person | 5 an hour and 15 a day |
| Answers for everyone together | 200 a day |
| Button presses for one person | 20 an hour |

Someone over a limit is told so once, and then gets nothing for an hour, except the way to help.

For the limits, the bot stores the ID of the message or press, the Discord ID, the time and whether it refused, for a day. It never stores the question, the answer or which button was pressed, and the log line is always the same. That someone over a limit was pointed to help is only in memory, because a stored row would say that the person may be at risk.

## Evaluation

`tests/mentions_evaluation.rs` fails on any wrong answer. GitHub shows the results on each run's page.

| File in `tests/` | What it holds |
| --- | --- |
| `mentions_questions.txt` | Questions that the wordings were written for. Add new ones here |
| `mentions_review.txt` | From an independent review |
| `mentions_unseen.txt`, `mentions_unseen_2.txt` | By someone who had not seen the wordings. **Never tune the wordings or the buttons on them**, or they stop measuring anything |
| `mentions_safety.txt`, `mentions_safety_4.txt` | People at risk, and ordinary messages. The list was improved with these |
| `mentions_safety_2.txt`, `mentions_safety_3.txt` | The same. **Never tune the list on them** |
