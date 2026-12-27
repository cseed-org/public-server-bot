# Answers to @mentions

When someone @mentions the bot in an allowed channel, it replies with a text that officers approved, from [knowledge/cseed.md](../knowledge/cseed.md). There is no AI. If no text clearly fits, it offers the closest approved questions as buttons, or points to an officer.

## Settings

| Setting | Meaning |
| --- | --- |
| `MENTIONS_CHANNEL_IDS` | The channels where the bot answers, with commas between them. Without it, the bot answers nobody and does not ask Discord for messages. |
| `MENTIONS_READ_EARLIER` | `true` lets the bot read earlier messages. Off by default. |

**Read this before turning on `MENTIONS_READ_EARLIER`:**

- It works in every channel in `MENTIONS_CHANNEL_IDS`, **including a private one**. If the bot can see a private channel and its ID is in the list, the bot reads messages there. List only channels where that is fine.
- First pass the privacy check on the test server, and tell members in those channels.
- The bot reads only after someone @mentions it, and only if the question needs the name of a program, as in "when does it start?". It asks for the last 10 messages and skips bots. It uses only the last two from people, and only from the last 10 minutes. It looks for a program's name in them, and stores and logs nothing.

## Approve an answer

1. Read the question, its wordings, the answer and the `Note:` in `knowledge/cseed.md`. Check the facts.
2. In a pull request, change `Status: draft` to `Status: approved`.
3. The test `the_shipped_answers_are_valid_and_approvals_fit_their_text` fails and prints the exact line to write, such as `Status: approved 0123456789abcdef`. Paste it.
4. After the merge, the new version must be built and deployed, because the file is part of the program.

Approve "No clear answer" and "Too many questions" first. The bot does not start with channels set until both are approved. Then approve "I don't feel safe" and "Someone may need help", so that people at risk are pointed to help. The bot offers no buttons for other questions until "Closest questions" is approved.

The code after `approved` belongs to exactly that question, topic, wordings and answer, and to the "Same words" that affect it. If one of them changes, the test fails until an officer reads the entry again, and the bot treats the entry as a draft. A change to the lists of small words in `src/features/mentions/words.rs` withdraws every approval. The code only finds changes. It does not prove who approved them: the pull request shows that.

## Which questions get an answer

A question must have exactly the words of one wording. There are no partial matches, so the bot refuses a question that nobody expected instead of guessing. To make it answer one, add the wording.

### Buttons for the closest questions

If no wording fits, the reply has up to three buttons. Each is the question of an approved entry, chosen by a simple count of shared words in which rare words weigh more (`src/features/mentions/closest.rs`). At least one word that says something must be shared, so "hi everyone!" gets no buttons. The buttons can miss, because the bot does not understand the question.

A press shows the answer only to the person who pressed. The button holds a code for the entry and nothing about the question, so it still works after a restart. If the entry has been reworded, removed or withdrawn, the press leads to an officer.

### People at risk

If a message has a word or phrase that can mean self-harm, danger or harassment (`src/features/mentions/safety.rs`), the bot never offers program questions. It offers only "I don't feel safe". If that entry is not approved, it points to an officer. This also works for someone who is over a limit, up to 5 times an hour.

**The list cannot notice everyone.** It noticed 35 of 40 messages that were written by someone who had not seen it. It also notices harmless ones, such as "kill my process", so the text must fit both. Officers should still read the channel.

### Evaluation

`tests/mentions_evaluation.rs` asks four sets of questions, and fails on any wrong answer. Each test run on GitHub shows the results on its page:

- `mentions_questions.txt`: the wordings were written with these in mind. Add new ones here.
- `mentions_review.txt`: from an independent review.
- `mentions_unseen.txt`: written before the wordings by someone who had not seen them. Do not add wordings because of these questions, or they stop measuring anything.
- `mentions_unseen_2.txt`: the same, written before the buttons. Do not tune the buttons on it either.
- `mentions_safety.txt` and `mentions_safety_2.txt`: messages of people at risk, and ordinary ones. The list was improved with the first. Do not tune it on the second.

## Limits and stored data

Each person gets 5 answers an hour and 15 a day, and everyone together gets 200 a day. A person can press 20 buttons an hour. For this, the bot stores the ID of the message or press, the Discord ID, the time and whether it refused, and deletes them after a day. It does not store which button was pressed. That someone over a limit was pointed to help is only in memory, because a stored row would say that the person may be at risk.
