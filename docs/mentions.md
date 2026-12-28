# Answers to @mentions

When someone @mentions the bot in an allowed channel, it starts a thread from that message and replies there with a text that officers approved, from [knowledge/cseed.md](../knowledge/cseed.md). There is no AI. If no text clearly fits, it offers the closest approved questions as buttons, or points to an officer.

## Threads

- **In a channel**, every reply goes into a new public thread, buttons included. Nothing is posted in the channel itself. All threads have the same name, "Thread name" in `knowledge/cseed.md`, because the name shows in the channel list and could otherwise give away a question about safety. Discord hides a thread after one hour without a message, so that threads do not pile up. **It stays public:** everyone who can see the channel can still open it. It probably also stays if the person deletes their message.
- **In a thread**, the bot replies in that thread, whoever started it. The thread counts as allowed if its channel is in `MENTIONS_CHANNEL_IDS`. The bot asks Discord which channel that is. If it cannot find out, it stays silent and logs it.
- **Follow-up questions** must @mention the bot again. It never gets the text of other messages, in threads either.
- **If a thread cannot be started**, the bot replies in the channel. Officers are told through the alerts of the roles feature, with the name of the missing permission: at once, then once a day while it lasts, and again when it is solved. Without the roles feature, it is only in the log. If the person deleted their message, the bot says nothing and tells nobody.
- **If Discord's answer is lost**, the bot tries again. This cannot make a second thread or a second reply. If it stays unclear whether the thread was opened, the bot tries to write there before it uses the channel. If it stays unclear whether the reply arrived, the bot does not send another one.

## Permissions

The bot's role needs these in each allowed channel:

| Permission | For |
| --- | --- |
| View Channel | Seeing the mention |
| Create Public Threads | Starting the thread |
| Send Messages in Threads | Replying in it |
| Read Message History | Replying to a message, and reading earlier ones |
| Send Messages | Replying in the channel when a thread cannot be started |

At the start and every hour, the bot checks them, with the channel's own settings included, and tells officers the first problem it finds. It also reports a voice channel or another type without such threads, and a thread's ID in `MENTIONS_CHANNEL_IDS`.

A forum can be in `MENTIONS_CHANNEL_IDS` too. The bot answers in the post where it was mentioned, so it needs only View Channel, Send Messages in Threads and Read Message History there.

## Settings

| Setting | Meaning |
| --- | --- |
| `MENTIONS_CHANNEL_IDS` | The channels where the bot answers, with commas between them. Their threads count too. Without it, the bot answers nobody and does not ask Discord for messages. |
| `MENTIONS_READ_EARLIER` | `true` lets the bot read earlier messages. Off by default. |

**Read this before turning on `MENTIONS_READ_EARLIER`:**

- It works in every channel in `MENTIONS_CHANNEL_IDS`, **including a private one**. If the bot can see a private channel and its ID is in the list, the bot reads messages there. List only channels where that is fine. Private threads in a listed channel count too, if the bot is in them.
- **It stays off until the [privacy check](../CONTRIBUTING.md#privacy-check) has been passed** somewhere without members' messages. There is no test server for it yet. Never run the check on the real server. After that, tell members in those channels before you turn the setting on.
- The bot reads only after someone @mentions it, and only if the question needs the name of a program, as in "when does it start?". In a thread, it reads only that thread, never the channel. It asks for the last 10 messages and skips bots. It uses only the last two from people, and only from the last 10 minutes. It looks for a program's name in them, and stores and logs nothing.

## Approve an answer

1. Read the question, its wordings, the answer and the `Note:` in `knowledge/cseed.md`. Check the facts.
2. In a pull request, change `Status: draft` to `Status: approved`.
3. The test `the_shipped_answers_are_valid_and_approvals_fit_their_text` fails and prints the exact line to write, such as `Status: approved 0123456789abcdef`. Paste it.
4. After the merge, the new version must be built and deployed, because the file is part of the program.

All texts were approved on 2026-12-27, except "I never got the confirmation email". It stays a draft until the bot's verification is live, because it names a button that only verification has.

Six texts must always be approved. The bot does not start with channels set without them, so that it always has something for people at risk: "No clear answer", "Too many questions", "Closest questions", "Someone may need help", "Thread name" and "I don't feel safe".

The code after `approved` belongs to exactly that question, topic, wordings and answer, and to the "Same words" that affect it. If one of them changes, the test fails until an officer reads the entry again, and the bot treats the entry as a draft. A change to the lists of small words in `src/features/mentions/words.rs` withdraws every approval. The code only finds changes. It does not prove who approved them: the pull request shows that.

## Which questions get an answer

A question must have exactly the words of one wording, in the same order: "can cseed sponsor my company" is not "can my company sponsor cseed". A mention of another person counts as a word that no wording has. There are no partial matches, so the bot refuses a question that nobody expected instead of guessing. To make it answer one, add the wording.

### Buttons for the closest questions

If no wording fits, the reply has up to three buttons. Each is the question of an approved entry, chosen by a simple count of shared words in which rare words weigh more (`src/features/mentions/closest.rs`). At least one word that says something must be shared, so "hi everyone!" gets no buttons. The buttons can miss, because the bot does not understand the question.

A press shows the answer only to the person who pressed. The button holds a code for the entry and nothing about the question, so it still works after a restart. If the entry has been reworded, removed or withdrawn, the press leads to an officer.

### People at risk

If a message has a word or phrase that can mean self-harm, danger or harassment (`src/features/mentions/safety.rs`), the bot never offers program questions. It offers only "I don't feel safe". This also works for someone who is over a limit, up to 5 times an hour.

For this list only, the bot also reads words that are written in disguise, such as "k1ll", "k i l l", "k*ll", special letters and hidden characters. The list has a few phrases in Spanish, Chinese, Vietnamese and Korean. The file says which come from official pages. Someone who speaks the language should check the others.

**The list cannot notice everyone.** It noticed 36 of 40 messages that were written by someone who had not seen it, and only 10 of 20 less direct ones from a reviewer. Most of those were added. Of 10 even more indirect ones, it noticed only 1. Of the latest 40, it first noticed 27, and some were added after that. Known misses:

- Hints without a listed word, such as "im on the roof of my dorm", "i wrote letters to everyone in case im not around next week" or "take care of my cat ok".
- Calls for help in the words of an ordinary use that is let through: "the page is not responding and neither is my mom", "she stopped responding to my emails, last one was a goodbye", "i was jumped into the group, they beat me for ten minutes", "i was jumped into the group chat guys car and robbed", "i keep doing something stupid with my code and my wrists", "painful way to set up my own end" and "hearing voices wrong or right i dont know anymore".
- Questions that sound ordinary, such as "is there anyone i can talk to right now, its kinda bad tonight".
- Some letters from other alphabets, such as "Нurt myself" with a Cyrillic Н.

So every reply without a clear answer names 911 and 988. But someone over a limit whose message is missed gets that reply only once an hour, and nothing in between. In a very long message, only the start and the end are checked. It also notices harmless ones, such as "kill my process" or "a pill reminder app that counts pills", so the text must fit both: of 20 harmless messages that were written to sound alarming, it notices 11. That is on purpose. A missed call for help is worse than a false alarm. Only a few ordinary uses are let through, such as "the bot is not responding" (`HARMLESS` and `THINGS` in the same file). Do not add more of them. Officers should still read the channel.

### Evaluation

`tests/mentions_evaluation.rs` asks four sets of questions, and fails on any wrong answer. Each test run on GitHub shows the results on its page:

- `mentions_questions.txt`: the wordings were written with these in mind. Add new ones here.
- `mentions_review.txt`: from an independent review.
- `mentions_unseen.txt`: written before the wordings by someone who had not seen them. Do not add wordings because of these questions, or they stop measuring anything.
- `mentions_unseen_2.txt`: the same, written before the buttons. Do not tune the buttons on it either.
- `mentions_safety.txt` and `mentions_safety_2.txt` to `mentions_safety_4.txt`: messages of people at risk, and ordinary ones. The list was improved with the first and the last. Do not tune it on the other two.

## Limits and stored data

Each person gets 5 answers an hour and 15 a day, and everyone together gets 200 a day. Each answer is one thread, so the same limits hold for threads: someone over the limit gets one more thread that says so, and then none for an hour. A person can press 20 buttons an hour. For this, the bot stores the ID of the message or press, the Discord ID, the time and whether it refused, and deletes them after a day. It does not store which button was pressed. The log has one line for each mention or press, always the same. That someone over a limit was pointed to help is only in memory, because a stored row would say that the person may be at risk.
