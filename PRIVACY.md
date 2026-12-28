# Privacy

This page says what the cseed Discord bot knows about you. An older bot ran here before this one, and the data it stored has been deleted.

## What the bot stores

The bot has its own database. It holds no names, no email addresses and no messages.

| What | Why | For how long |
| --- | --- | --- |
| The Discord ID of everyone in the server, and how far the invitation to verify got. This includes people whom the older bot had met, also if they have left since, and whether they wanted no messages | To invite new people once, and never twice | Until 30 days after you leave the server, or until officers delete it. A bare list of the IDs that the bot has met stays even then |
| Each time you ask for a code: your Discord ID, the time, a scrambled form of the address, and whether it counts towards the address's own limits | To limit how many codes are sent | 30 days |
| Your current code, scrambled, and the ID of the membership it is for | To check the code you enter | It works for 10 minutes, counted from just before the email goes out. It is deleted later, or as soon as you use it |
| Each wrong code: your Discord ID, the time, and a scrambled form of the address, but not what you typed | To stop guessing | The address part for 30 days at most. The rest until you have verified, the address part is gone and a day has passed, until 30 days after you leave the server, or until officers delete it |
| Once you verify: your Discord ID, the ID of your membership, and when | To know that you are a member, and that one membership has one account | Until 30 days after you leave the server, or until officers delete it |
| Each time the bot gives or takes away a role: your Discord ID, the role, the time and the reason | So that officers can check what the bot did | Until 30 days after you leave the server, or until officers delete it |
| That the bot still owes you a role: your Discord ID, and when it tries next | So that you get the role even if Discord was down | Until you have the role, or leave the server |
| Requests to officers about you: your Discord ID, the role, which help button you pressed, and which officer decided | So that officers can answer them | Until 30 days after you leave the server, or until officers delete it |
| That you entered the right code for a membership that is linked to another account | So that officers can help you | 30 days, or until you leave the server |
| A notice about that to the officers, if it cannot be sent at once: your Discord ID, and that of the other account | So that officers still get it | Until it is sent, for 30 days at most, or until you leave the server |
| Each time you @mention the bot in a channel where officers turned on its answers: your Discord ID, the ID of your message, the time, and whether you were over the limit. Not what you asked | To limit how often the bot answers | About a day. If officers turn the answers off before that, until they turn them on again or delete it, or until 30 days after you leave the server |
| Each time you press a button under such an answer: your Discord ID, the ID of the press, the time, and whether you were over the limit. Not which button | To limit how often the bot answers | The same |
| If owners list you in the dashboard as someone who may see the officer channel: your Discord ID | To check that nobody else can see that channel | Until owners take you off the list there and the bot has taken that over |
| If you leave the server while the bot stores any of this: your Discord ID, when the bot noticed, and when the 30 days started | To delete your data 30 days later | Until you come back, or until your data is deleted |

Where the table gives a time limit, the bot deletes within about 6 hours after it, or later if it was off.

"Scrambled" means a code made from the address with a secret key that is not in the database. Without the key, nobody can turn it back into your address.

**If you leave the server**, the bot deletes your unused code, a reminder you asked for, and a role it still owed you. If it was off when you left, some of that can stay until the 30 days are over. After 30 days, it deletes everything else in the table that is about you, except what [remains afterwards](#what-remains). If you come back within the 30 days, the bot keeps the rest as if you had not left.

It can take longer than 30 days:

- They start when the bot notices that you left. If many people seem to have left at once, officers have to confirm it first.
- If the bot could not check for more than 12 hours, they start again, because you may have come back.
- Just before deleting, the bot asks Discord whether you are really gone. If Discord does not say, it waits and asks again.

## What the bot never stores or reads

- Your email address or your name. It has your address only while it looks you up and sends the code.
- The code itself, or the wrong codes you type.
- What you write when you @mention it, or which answer you got.
- Messages in the server that do not @mention it, except as "Earlier messages" below says. Discord may deliver an event for them, but the bot drops it before anything can store or log it.

## When you @mention the bot

The bot answers only in channels where officers turned this on, and in their threads. Everywhere else, it does nothing with your message.

- **What you write:** The bot compares it with a fixed list of questions, and with a list of words that can mean danger. It does this itself, without AI. It sends the text to nobody, and does not store or log it.
- **The answer is public.** It is in a public thread on your message, in the thread where you asked, or, if the bot cannot start a thread, in the channel. Everyone who can see the channel can read your message and the answer, also if they are about your safety. If you press a button under the answer, only you can see what it shows.
- **If you may be in danger**, the bot shows you where to get help. It does not store or log that, and it does not tell officers. If you ask too often, it still does this up to 5 times an hour. To count that, it remembers your Discord ID for at most two hours, but only while it runs and never in the database. The bot does not notice every such message.
- **Earlier messages:** The bot does not read them. Officers can turn that on with a setting, `MENTIONS_READ_EARLIER`, which is off by default. Then, if your question does not say which program you mean, the bot asks Discord for up to 10 earlier messages in that channel or thread, including those of other people. It uses at most two of them, from the last 10 minutes, and only to find the name of a program. It does not store or log them.

## Who else gets some of it

- **The cseed website** already has the membership list.
  - When you ask for a code, the bot sends it the address you typed and gets back a membership ID, or nothing.
  - For **Use my cseed name**, it sends your membership ID and gets back your name, which it then sets as your nickname.
  - It regularly sends the IDs of linked memberships, to learn which still exist.
  - If this is turned on, it sends your Discord ID and username once you have verified, and later a changed username, normally within about 6 hours. The website keeps them with your membership, so that officers can see which Discord account is yours. They stay there after you leave the server, and after the bot has deleted its own data about you, until [you ask for that](#how-to-have-your-data-deleted).
- **The officer dashboard** gives the bot the list of people in Launchpad, by Discord ID, so that they get their roles. The bot does not store that list.
  - The bot tells the dashboard which settings it uses, so that owners can see them there. If officers allow you to see the officer channel by your Discord ID, that includes this ID, also if it is only in the bot's own setup.
  - The dashboard shows officers your Discord ID and username on your member card. It copies them from your membership once a day. Officers can find you by your username, and can export the list of members, with both, as a file. If an officer connects an AI assistant to the dashboard, it can read them too.
- **Resend** sends the emails. If your address belongs to a member, Resend gets the address, your Discord username and the code. It [keeps emails for 30 days](https://resend.com/docs/knowledge-base/account-quotas-and-limits), and we cannot delete a single one sooner. If the address belongs to nobody, Resend gets nothing.
- **Discord** carries everything you do with the bot, and has [its own privacy policy](https://discord.com/privacy).

## What others in the server can see

- **Everyone** can see your roles, so also that you are a member or in Launchpad. If you press **Use my cseed name**, everyone sees that name too.
- **Only you** can see the bot's answer when you press a button or use a command. When you @mention the bot, everyone who can see the channel can see its answer. When an officer decides about your request, the message about it changes for everyone who can see the officers' channel.
- **Officers** see your Discord ID and username on your member card in the officer dashboard. In their channel, they see requests for help, role changes and notices about a second account. The server's owner, its administrators, and anyone whom officers or owners allow with a setting can see that channel too.

## How to have your data deleted

Ask any officer, or write to questions@cseed.co. You don't have to give a reason. An officer can then delete everything in the table above that is about you, except what [remains](#what-remains).

**This does not take your Discord account off your membership.** Your Discord ID and username stay there, and officers still see them. If you want those deleted too, say so when you ask. They are then taken off without ending your membership, and you keep your Member role. If you verify again later, they come back. The dashboard can still show them until it copies the memberships again, normally within a day. They also stay in backups until those are deleted, and in files that officers exported before.

### What remains

This stays, also when the bot deletes your data because you left:

- **Your Discord ID**, in the list of people the bot has met. Without it, the bot would invite you again.
- **Your Discord ID in the list of people who may see the officer channel**, if owners put you on it. Only an owner can take you off that list, in the dashboard. The bot then takes that over, normally within about 5 minutes. If your ID is in the bot's own setup, whoever runs the bot has to remove it there.
- **Messages in the officer channel** about your role changes or a second account. Officers can delete those by hand. The bot takes your name out of help requests there itself, or asks officers to delete them.
- **If you are an officer, your name on what you decided.** Messages in the officer channel about other people's requests can still say that you decided them. Officers can delete those by hand.
- **The bot's answers to your @mentions, and the threads it started for them.** Discord hides such a thread after an hour without a message, but it stays public. They may stay even if you delete your message. Officers can delete them by hand.
- **Emails at Resend**, for up to 30 days.
- **Backups.** There are none yet. Once there are, deleted data can stay in one until that backup is deleted. This page will then say for how long.
- **Your roles and your cseed membership**, with your Discord ID and username. Deleting the bot's data does not change them. If you are still in Launchpad but do not have the role, the bot gives it to you again and stores that.

Questions? Write to questions@cseed.co.
