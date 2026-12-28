# Answers to @mentions

When someone @mentions the bot in an allowed channel, it starts a thread and replies with a text that officers approved, from [knowledge/cseed.md](../knowledge/cseed.md). There is no AI. If no text clearly fits, it offers up to three approved questions as buttons, or points to an officer.

Allowed are the channels in [`MENTIONS_CHANNEL_IDS`](configuration.md#mentions) and their threads.

**Threads are public, and stay so** after Discord hides them, which is after an hour without a message, probably even if the person deletes their message.

## Permissions

The bot checks these in each channel at the start and every hour, and tells officers the first problem.

| Permission | For |
| --- | --- |
| View Channel | Seeing the mention |
| Create Public Threads, Send Messages in Threads | Replying |
| Read Message History | Replying to a message, and reading earlier ones |
| Send Messages | Replying in the channel when a thread cannot be started |

A forum needs neither Create Public Threads nor Send Messages. A voice channel or a thread's ID does not work.

## Approve an answer

1. Read the question, its wordings, the answer and the `Note:` in `knowledge/cseed.md`. Check the facts.
2. In a pull request, change `Status: draft` to `Status: approved`.
3. The test `the_shipped_answers_are_valid_and_approvals_fit_their_text` fails. The pull request's failed check shows the exact line to write. Paste it.
4. After the merge, [release](releases.md) and [install](deploy/updating.md) a new version.

The code covers the question, topic, wordings, answer and the "Same words" that affect them, but not the `Note:`. If one changes, the entry is a draft again.

Six texts must always be approved, or the bot does not start with channels set: "No clear answer", "Too many questions", "Closest questions", "Someone may need help", "Thread name" and "I don't feel safe".

## Which questions get an answer

A question must have exactly the words of one wording, in the same order. Capitals, punctuation and small words do not matter. To make the bot answer a question, add the wording.

The buttons show questions that share rare words with it, and can miss.

## People at risk

If a message has a word or phrase that can mean self-harm, danger or harassment (`src/features/mentions/safety.rs`), the bot offers only "I don't feel safe". This also works over a limit or when the database fails, up to 5 times an hour for messages and 5 for the button. The list has a few phrases in Spanish, Chinese, Vietnamese and Korean: someone who speaks the language should check those not marked as from official pages.

**The list cannot notice everyone. Officers should still read the channel.** What it noticed of test messages:

| Messages | Noticed |
| --- | --- |
| By someone who had not seen the list | 36 of 40 |
| Less direct, from a reviewer | 10 of 20. Most others were added |
| Even more indirect | 1 of 10 |
| The latest | 27 of 40. Some others were added |
| Harmless, but written to sound alarming | 11 of 20 |

Known misses:

- Hints without a listed word: "im on the roof of my dorm", "take care of my cat ok".
- Calls for help in words that also have a harmless use: "the page is not responding and neither is my mom", "i was jumped into the group, they beat me for ten minutes", "painful way to set up my own end".
- Questions that sound ordinary: "is there anyone i can talk to right now, its kinda bad tonight".
- Some letters from other alphabets: "Нurt myself" with a Cyrillic Н.
- The middle of a very long message.

So every reply without a clear answer names 911 and 988, but someone over a limit gets that only once an hour.

A missed call for help is worse than a false alarm, so "kill my process" is noticed on purpose. Do not let more ordinary uses through (`HARMLESS` and `THINGS`).

## Limits and stored data

| Limit | Value |
| --- | --- |
| Answers for one person | 5 an hour and 15 a day |
| Answers for everyone together | 200 a day |
| Button presses for one person | 20 an hour |

Someone over a limit is told once, and then gets nothing for an hour, except the way to help.

[PRIVACY.md](../PRIVACY.md) says what is stored. Never store or log the question, the answer, the button, or that someone was pointed to help: such a row would say that the person may be at risk.

## Earlier messages

With `MENTIONS_READ_EARLIER`, the bot reads up to 10 earlier messages if a question needs a program's name, as in "when does it start?". It uses at most two, from the last 10 minutes. **Before you turn it on:**

- List only channels where that is fine. It works in every one, **including a private one**, and in private threads that the bot is in.
- **Pass the [privacy check](development.md#privacy-check)** on a test server. There is none yet. Never run it on the real server.
- Tell the members in those channels.

## Evaluation

`tests/mentions_evaluation.rs` fails on any wrong answer. Add new questions to `tests/mentions_questions.txt`. **Never tune the wordings, buttons or list on** `mentions_unseen.txt`, `mentions_unseen_2.txt`, `mentions_safety_2.txt` or `mentions_safety_3.txt`, or they stop measuring anything.
