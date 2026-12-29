# Privacy

This page says what the cseed Discord bot knows about you. An older bot ran here before this one. Its own data has been deleted. This bot took over and keeps only which people it had met, and who of them wanted no messages.

## What the bot stores

The bot's database holds no names, no email addresses and no messages. Every row below includes your Discord ID.

**Until deletion** means until 30 days after you leave the server, or until officers delete it. After 30 days, the bot normally takes up to a day more to delete, or longer if it or that part of it was off.

The bot normally deletes verification data up to about 6 hours after its 30 days are over.

| What | Why | For how long |
| --- | --- | --- |
| How far your invitation to verify got. This covers everyone in the server, and everyone whom the older bot had met, even if they have left | To invite new people once | Until deletion. A bare list of the IDs that the bot has met stays even then |
| Each request for a code: the time, a scrambled form of the address, and whether it counts towards the address's own limits | To limit codes | 30 days |
| Your current code, scrambled, and the ID of its membership | To check the code you enter | It works for 10 minutes, counted from just before the email goes out. It is deleted as soon as you use it, or normally within about 6 hours after that |
| Each wrong code: the time and a scrambled form of the address, not what you typed | To stop guessing | The address part for 30 days. The rest until deletion, or until you have verified, the address part is gone and the wrong code is a day old |
| Once you verify, or once the website says that your account belongs to a membership: the ID of that membership, and when | To know that you are a member, and that one membership has one account | Until deletion |
| Each role the bot gives or takes away: the role, the time and the reason | So that officers can check the bot | Until deletion |
| A role the bot still owes you: when it tries next | So that you get it even if Discord was down | Until you have it, or leave the server |
| That the bot still has to ask the website about you, since when, and why: you joined, or you had the Member role when the bot lost its database. In the second case, also whether the bot linked you again | So that you get your role, or the bot learns your membership again, even if the website was down | Until the website has answered, you have the Member role, you leave the server, or a day has passed and the bot runs. After a lost database, until it has answered about everyone, or you leave |
| Requests to officers about you: the role, which help button you pressed, and which officer decided | So that officers can answer | Until deletion |
| That you entered the right code for a membership linked to another account | So that officers can help you | 30 days, or until you leave the server |
| A notice about that to officers, if it cannot be sent at once: also the other account's Discord ID | So that officers still get it | Until it is sent, for 30 days, or until you leave the server |
| Each @mention of the bot where its answers are on: your message's ID, the time, and whether you were over the limit. Not what you asked | To limit answers | About a day. If the answers are turned off before that, until they are turned on again, or until deletion |
| Each press of a button under such an answer: the same, with the press's ID. Not which button | To limit answers | The same |
| That owners listed you in the dashboard as someone who may see the officer channel | To check that nobody else can see it | Until owners take you off the list and the bot has taken that over |
| If you leave while the bot stores any of this: when it noticed, and when the 30 days started | To delete your data | Until you come back, or your data is deleted |

"Scrambled" means made with a secret key that is not in the database. Without the key, nobody can turn it back into your address.

**When the bot sees you leave the server**, it deletes your unused code, a reminder you asked for, a role it still owed you, and a question about you that the website has not answered. If it was off when you left, some of that can stay until the 30 days are over. Then it deletes everything else in the table about you, except what [remains](#what-remains). If you come back earlier, it keeps the rest.

It can take even longer:

- They start when the bot notices that you left. If many people seem to have left at once, officers must confirm it first.
- They start again if the bot could not check for more than 12 hours, because you may have come back.
- Just before deleting, the bot asks Discord whether you are really gone. If Discord does not say, it waits and asks again.

## What the bot never stores

- Your email address or your name. It has your address only while it looks you up and sends the code.
- The code itself, or wrong codes you type.
- What you write when you @mention it, or which answer you got.
- Messages that do not @mention it. It does not read them either, except as "Earlier messages" below says. Discord may deliver an event for them, but the bot drops it before anything can store or log it.

## When you @mention the bot

The bot answers only in channels that the officer dashboard's owners or whoever runs the bot chose, and in their threads. Elsewhere, it does nothing with your message.

- **What you write:** The bot itself compares it with a fixed list of questions, and with words that can mean danger. It uses no AI, sends the text to nobody, and does not store or log it.
- **The answer is public.** It is in a public thread on your message, in the thread where you asked, or, if the bot cannot start a thread, in the channel. Everyone who can see the channel can read both, also if they are about your safety. Only you see what a button under the answer shows.
- **If you may be in danger**, the bot shows you where to get help. It does not store or log that, or tell officers. If you ask too often, or the bot's database fails, it still does this up to 5 times an hour, and answers the help button as often. To count that, it remembers your Discord ID for at most two hours, only while it runs and never in the database. The bot does not notice every such message.
- **Earlier messages:** The bot does not read them unless whoever runs it turns on the setting `MENTIONS_READ_EARLIER`, which is off by default. Then, if your question does not say which program you mean, the bot asks Discord for up to 10 earlier messages there, including other people's. It uses at most two, from the last 10 minutes, only to find a program's name. It does not store or log them.

## Who else gets some of it

- **The cseed website** already has the membership list.
  - When the bot sees you join and does not know your membership, it sends your Discord ID to the website, for up to about a day, to learn whether it belongs to one. If it does, and neither the website nor the bot has another account for that membership, you get the Member role, and the bot stores the membership again, also if officers had deleted it. The website does not store the question.
  - When you ask for a code, the bot sends it the address you typed and gets back a membership ID, or nothing.
  - For **Use my cseed name**, it sends your membership ID, gets back your name, and sets that as your nickname.
  - It regularly sends linked memberships' IDs, to learn which still exist.
  - If this is turned on, it sends your Discord ID and username once you have verified, and later a changed username, normally within about 6 hours. The website keeps them with your membership, so that officers can see which account is yours. They stay after you leave the server and after the bot has deleted its own data, until [you ask for that](#how-to-have-your-data-deleted), another account verifies with your membership, or your membership is deleted.
- **The officer dashboard** gives the bot the Launchpad list, by Discord ID, for the roles. The bot does not store that list.
  - The bot tells the dashboard its settings. If they let you see the officer channel by your Discord ID, they include it, also if it is only in the bot's own setup.
  - Your member card shows officers your Discord ID and username, copied from your membership once a day. Officers can find you by username, and export the member list with both as a file. If an officer connects an AI assistant to the dashboard, it can read them too.
- **Resend** sends the emails. If your address belongs to a member, it gets the address, your Discord username and the code. It [keeps emails for 30 days](https://resend.com/docs/knowledge-base/account-quotas-and-limits), and we cannot delete one sooner. If the address belongs to nobody, Resend gets nothing.
- **Discord** carries everything you do with the bot, and has [its own privacy policy](https://discord.com/privacy).

## What others in the server can see

- **Everyone** sees your roles, so also that you are a member or in Launchpad, and your name if you press **Use my cseed name**.
- **Only you** see the bot's answer to a button or a command. When an officer decides about your request, the message about it changes for everyone who can see the officers' channel.
- **Officers** see your member card, and in their channel requests for help, role changes and notices about a second account. The server's owner, its administrators, and anyone allowed in the bot's settings can see that channel too.

## How to have your data deleted

Ask any officer, or write to questions@cseed.co. You don't have to give a reason. An officer can then delete everything in the table that is about you, except what [remains](#what-remains).

**This does not take your Discord ID and username off your membership**, where officers still see them. If you want that too, say so, and the officer passes it on to whoever manages the website's database. You keep your membership and your Member role. If you verify again, they come back. The dashboard can show them until its next copy, normally within a day. They also stay in backups until those are deleted, and in files that officers exported before.

### What remains

This stays, also when the bot deletes your data because you left. Officers can delete messages and threads by hand.

- **Your Discord ID**, in the list of people the bot has met. Without it, the bot would invite you again.
- **Your Discord ID in the list of people who may see the officer channel**, if owners put you there. Only an owner can take you off, in the dashboard, and the bot follows normally within about 5 minutes. If your ID is in the bot's own setup, whoever runs the bot must remove it.
- **Messages in the officer channel** about your role changes or a second account. The bot takes your name out of help requests there itself, or asks officers to delete them.
- **If you are an officer, your name on what you decided.** Messages in the officer channel about other people's requests can still say that you decided them.
- **The bot's answers to your @mentions, and their threads.** Discord hides a thread after an hour without a message, but it stays public, maybe even if you delete your message.
- **Emails at Resend**, for up to 30 days.
- **Your account on your membership.** The bot's database has no backups. If it is ever lost, the bot asks the website which membership belongs to each person with the Member role, and stores what it learns. This includes you if officers deleted the bot's data about you, but your Discord ID is still on your membership.
- **Your roles and your cseed membership**, with your Discord ID and username. If you are still in Launchpad but do not have the role, the bot gives it to you again and stores that.

Questions? Write to questions@cseed.co.
