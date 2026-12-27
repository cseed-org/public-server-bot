# Privacy

This page says what the cseed Discord bot knows about you. It is written for the new version of the bot, which is replacing an older one. What the older one does is in the [README](README.md).

## What the bot stores

The bot has its own database. It holds no names, no email addresses and no messages.

| What | Why | For how long |
| --- | --- | --- |
| The Discord ID of everyone in the server, and how far the invitation to verify got | To invite new people once, and never twice | Until officers delete it. A bare list of the IDs that the bot has met stays even then |
| Each time you ask for a code: your Discord ID, the time, a scrambled form of the address, and whether it counts towards the address's own limits | To limit how many codes are sent | 30 days |
| Your current code, scrambled, and the ID of the membership it is for | To check the code you enter | 10 minutes after it is sent. It is deleted within about 6 hours after that, or as soon as you use it |
| Each wrong code: your Discord ID, the time, and a scrambled form of the address, but not what you typed | To stop guessing | The address part for 30 days at most. The rest until you have verified and the address part is gone, or until officers delete it |
| Once you verify: your Discord ID, the ID of your membership, and when | To know that you are a member, and that one membership has one account | Until officers delete it |
| Each time the bot gives or takes away a role: your Discord ID, the role, the time and the reason | So that officers can check what the bot did | Until officers delete it |
| That the bot still owes you a role: your Discord ID, and when it tries next | So that you get the role even if Discord was down | Until you have the role, or leave the server |
| Requests to officers about you: your Discord ID, the role, which help button you pressed, and which officer decided | So that officers can answer them | Until officers delete it |
| That you entered the right code for a membership that is linked to another account | So that officers can help you | 30 days, or until you leave the server |
| A notice about that to the officers, if it cannot be sent at once: your Discord ID, and that of the other account | So that officers still get it | Until it is sent, for 30 days at most, or until you leave the server |

"Scrambled" means that the bot stores a code made from the address with a secret key. The key is not in the database. Without it, nobody can turn the code back into your address.

**If you leave the server**, the bot deletes your unused code, a reminder you asked for, and a role it still owed you. It keeps the rest as the table says.

## What the bot never stores or reads

- It never stores your email address or your name. It has your address only while it looks you up and sends the code.
- It never stores the code itself, or the wrong codes you type.
- It does not read messages in the server that do not @mention it. Discord may deliver an event for them, but the bot drops it before anything can store or log it.
- **Not active yet:** answers when someone @mentions the bot. Today it does nothing with such a message. This page will say what happens to them before that is turned on.

## Who else gets some of it

- **The cseed website** already has the membership list. When you ask for a code, the bot sends it the address you typed and gets back a membership ID, or nothing. For **Use my cseed name**, it sends your membership ID and gets back your name, which it then sets as your nickname. The bot also regularly sends it the IDs of linked memberships, to learn which still exist. It never sends your Discord ID there.
- **The officer dashboard** gives the bot the list of people in Launchpad, by Discord ID, so that they get their roles. The bot does not store that list.
- **Resend** sends the emails. If your address belongs to a member, Resend gets the address, your Discord username and the code. It [keeps emails for 30 days](https://resend.com/docs/knowledge-base/account-quotas-and-limits), and we cannot delete a single one sooner. If the address belongs to nobody, Resend gets nothing.
- **Discord** carries everything you do with the bot, and has [its own privacy policy](https://discord.com/privacy).

## What others in the server can see

Your roles. Everyone in the server can see that you have the Member role or a Launchpad role. If you press **Use my cseed name**, everyone sees that name too. In the server's channels, only you can see the bot's answers to you. Officers see requests for help, role changes and notices about a second account in their channel.

## How to have your data deleted

Ask any officer, or write to questions@cseed.co. You don't have to give a reason. An officer can then delete everything in the table above that is about you.

This remains afterwards:

- **Your Discord ID**, in the list of people the bot has met. Without it, the bot would invite you again.
- **Messages in the officer channel** about your role changes or a second account. Officers can delete those by hand. The bot takes your name out of help requests there itself, or asks officers to delete them.
- **Emails at Resend**, for up to 30 days.
- **Backups.** There are none yet. Once there are, deleted data can stay in one until that backup is deleted. This page will then say for how long.
- **Your roles and your cseed membership.** Deleting the bot's data does not change them. If you are still in Launchpad, the bot gives you those roles again and stores that.

Questions? Write to questions@cseed.co.
