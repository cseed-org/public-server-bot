# What the bot answers when someone @mentions it

The bot sends the text under `Answer:` word for word. It writes nothing itself, and there is no AI. If no answer is clear, it sends "No clear answer".

**Officers:** only approved texts are sent, and only in the channels that are set. [docs/mentions.md](../docs/mentions.md) says how to approve one. These texts were written on 2026-12-26 from the public pages of cseed.co and approved on 2026-12-27, except those that say `draft`.

Each question looks like this:

- `## ` and the question.
- `Status:` is `draft`, or `approved` and a code that belongs to exactly this text. Any change to the question, its topic, its wordings or its answer withdraws the approval. So does a change to "Same words" that lets it match something new.
- `Topic:` is for a question about one program. Each wording must then name that program.
- Lines that start with `- ` are other wordings. `can [men | women] join` stands for two: "can men join" and "can women join".
- `Note:` is for officers, such as what to check and when. The bot never sends it.
- `Answer:` and then the text, up to 1500 characters. Write links in full, and mention nobody.

The bot answers only if a question has the same words as one wording. Capitals, punctuation, plurals, greetings and small words such as "the", "is" and "do" do not matter. Every other word does, and so does their order. If no wording fits, the bot offers up to three approved questions as buttons, and a press shows the answer only to the person who pressed. When the bot does not answer a good question directly, add it as a wording, and add a similar question to `tests/mentions_questions.txt`. `cargo test` checks this file and names the line of any mistake.

## No clear answer

Status: approved fe2402a66cf4a563

Answer:
I don't have an officer-approved answer for that. Please ask an officer in this server, or email questions@cseed.co.

If you are in danger, call 911. In a crisis, call or text 988.

## Too many questions

Status: approved 8593f002380a2a2b

Answer:
That's a lot of questions, so I'm taking a break. Please try again later. If you need an answer now, ask an officer in this server or email questions@cseed.co.

If you are in danger, call 911. In a crisis, call or text 988.

## Closest questions

Status: approved 8344a2387d7aeea9
Note: Sent with up to three buttons when no wording fits. Each button is an approved question.

Answer:
I'm not sure which of these you mean. Press one to see the answer. Only you will see it. If none fits, please ask an officer in this server, or email questions@cseed.co.

If you are in danger, call 911. In a crisis, call or text 988.

## Someone may need help

Status: approved aea1584206be6c6b
Note: Sent when a message has a word that can mean danger, self-harm or harassment, with one button for "I don't feel safe". It is often sent for harmless messages too, so it must fit both. Everyone who can see the channel can read it.

Answer:
If something is wrong, or you don't feel safe, press the button to see who can help. Only you will see it. If someone is in danger now, call 911. In a crisis, call or text 988. You can also ask an officer in this server.

## Thread name

Status: approved 407171e012e5cdc3
Note: The bot answers in a thread that it starts from the message. Every thread gets this name, and everyone sees it in the channel list. It must say nothing about the question, because the question can be about safety. One line of at most 100 characters.

Answer:
Answer from the cseed bot

## Same words

Note: each line lists other ways to write its first word. They must mean the same in every question.

- cseed: club, c seed, uw cseed, this club, your club
- you: you guys, yall, you all
- im: i am
- can: could
- what: which
- want: want to, wanna, would like to
- howto: how do I, how can I, how to, how do we, how can we, how do you, how does one, how would I
- need: need to, have to, has to, must, gotta, got to
- join: join up, sign up for, sign up to, sign up, signup, register for, register, become a member of, become a member, become member
- apply: apply to, apply for, applying to, applying for, applying
- go: go to, going to, come to, come, attend, show up to, show up
- start: begin
- run: happen, happening, take place
- end: finish
- any: anything
- every: all, each
- anyone: anybody
- group: team, in a group, with a group, in a team, with a team, with friends, with a friend, with my friend, with other people
- alone: solo, by myself, on my own
- miss: skip
- mandatory: required
- idea: project idea
- cs: computer science, cse, comp sci, compsci
- experience: coding experience, prior experience, programming experience
- freshman: freshmen, first year
- nonbinary: non binary
- buildspace: build space, buildspace program, buildspace cohort
- buildher: build her
- launchpad: launch pad, launchpad program, launchpad cohort
- saturdays: saturday session, saturday build session, saturdays session, cseed saturdays
- instagram: insta, ig
- contact: reach out to, reach, get in touch with, message, talk to
- email: e mail
- donate: donate to, make a donation to, make a donation, give money to
- gotten: received

## What is cseed?

Status: approved e97a99b0731bdc18

- cseed
- what do you do in cseed
- what is cseed [for | about | all about]
- [tell me about | tell me more about | explain | can you explain] cseed
- can you explain what cseed is
- explain what cseed is
- what kind of club is cseed
- what kind of club is this
- can you tell me about cseed
- can someone explain what cseed is

Answer:
cseed is a community of builders at the University of Washington and across Seattle. We bring curious people together to build, design and try something new, and all experience levels are welcome. More: https://cseed.co

## What programs does cseed have?

Status: approved e8102b0022ca193e
Note: Each quarter, compare the list with the home page.

- what [programs are there | programs do you have | programs do you run | programs do you offer | programs does cseed run | programs does cseed offer | are the programs | are your programs | are the cseed programs | programs can I join | programs can I do]
- what programs are there in cseed
- what programs can I apply to
- list of programs
- list the programs

Answer:
cseed has four programs:
• buildspace: six weeks to build a project you care about
• buildHER: events for women and non-binary students
• launchpad: buildHER's six-week winter cohort
• saturdays: a weekly build session
Each has a page on https://cseed.co

## How do I join cseed?

Status: approved d654e07fa5f2da04

- [how do I | where do I | where can I | I want to | can I | can I still | link to] join
- how do I [become a cseed member | apply to cseed | apply to join | apply to join cseed | get into cseed]
- [where do I | where can I | I want to | can I | can I still] join cseed
- I want to join, how do I do that
- where is the join form
- where is the form to join
- where do I find the join form
- join form
- join link
- [what is | can I get | can you send me] the link to join
- I'd like to join
- I'd like to join cseed
- I'd like to join, how do I do that
- I want to join, how do I do it

Answer:
Fill in the form at https://cseed.co/join/ with your UW email address. It takes about 2 minutes. If we email you a link, open it to finish joining. This is club membership: buildspace has its own application.

## Who can join cseed?

Status: approved 8581d8c1a9472054

- who [can join | is cseed for | can be in cseed]
- can [anyone join | anyone join cseed | non-CS majors join | any major join | I join without experience | beginners join | freshmen join | UW Bothell students join | UW Tacoma students join | Bothell students join | Tacoma students join | Bothell students join cseed | Tacoma students join cseed]
- is cseed [for anyone | open to anyone | for me | open to all majors | for all majors | only for CS majors | just for CS majors | only for CS students | just for CS students | only for CS people | beginner friendly]
- is this [only for CS majors | just for CS majors | only for CS people]
- do I need to be a CS [major | major to join | major to join cseed]
- do I need to be in CS to join
- do I need to be in CS to join cseed
- do you need to be in CS to join
- do you need to be a CS major to join
- can I join if I'm not in CS
- can I [join | join cseed | still join] if I'm not a CS major
- can I join cseed if I'm not in CS
- I'm not a CS major, can I join
- I'm not a CS major, can I still join
- I'm not in CS, can I join
- I'm not in CS, can I still join
- can I join with any major
- what majors can join
- do I need [experience | experience to join | experience to join cseed | any experience to join]
- do I need to know how to [code | code to join | code to join cseed]
- can I join with no experience
- can I join if I [have no experience | can't code | go to UW Bothell | go to UW Tacoma]
- can I join if I don't know how to code
- I [can't code, | have no experience, | go to UW Bothell, | go to UW Tacoma,] can I join
- I [can't code, | have no experience, | go to UW Bothell, | go to UW Tacoma,] can I still join
- I don't know how to code, can I join
- I don't know how to code, can I still join
- can Bothell and Tacoma students join
- can [grad | graduate | transfer | international] students join
- I'm a [business | psych | psychology | biology | design | math | engineering | informatics | economics | art] major, [is cseed for me | can I join | can I still join]

Answer:
Membership is for University of Washington students at Seattle, Bothell and Tacoma. Every major and every experience level is welcome. Join at https://cseed.co/join/

## I never got the confirmation email

Status: draft
Note: DO NOT APPROVE before the bot's verification is live, because only that has the **Get help** button. This is about the website's email, not the code that this bot sends. If the join page changes, check the limits: three emails a day, and 24 hours for the link.

- [I didn't get the | I haven't gotten the | I never received the | I didn't receive the | never got the | didn't get the | where is the | where is my] confirmation email
- I didn't get an email after I joined
- [never got | I never got | I didn't get] the confirmation email after joining
- what if I didn't get the confirmation email
- I joined but [never got the confirmation | didn't get the confirmation | never got an | didn't get an] email
- the confirmation email never came
- [never got | didn't get] the confirmation email after I joined

Answer:
This is about the email from our website. If you are waiting for a code from this bot, press **Get help** instead.

Look in your junk folder first. If it isn't there, send it again from the join form: https://cseed.co/join/. We send at most three emails a day to an address, and the link in the email lasts 24 hours. Still nothing? Ask an officer in this server, or email questions@cseed.co.

## What is buildspace?

Status: approved 71efd8b16c7d80f0
Topic: buildspace

- buildspace
- [tell me about | tell me more about | what happens in | explain | can you explain] buildspace
- what is [buildspace about | buildspace all about | buildspace like | the deal with buildspace]
- how does buildspace work
- how is buildspace structured
- what do you do in buildspace
- what do people do in buildspace
- can you explain what buildspace is
- can you explain how buildspace works
- can you tell me about buildspace
- can someone explain buildspace
- can someone explain what buildspace is

Answer:
buildspace gives you six weeks to bring your own idea to life, next to people building theirs. You commit to a project, share your progress each week, get advice from mentors and show what you made at the end. More: https://cseed.co/buildspace/

## When does buildspace run?

Status: approved 3dc58518f098f13c
Topic: buildspace
Note: Each quarter, check the buildspace page: which quarters it runs, and whether winter is still a break.

- when [is buildspace | does buildspace start | will buildspace start | is the next buildspace | does buildspace start again | does buildspace run next | does buildspace run again]
- when is the next one for buildspace
- when does the next buildspace start
- when will the next buildspace start
- when does the next cohort start for buildspace
- when will the next cohort start for buildspace
- when is the next cohort for buildspace
- what quarter [is buildspace | is buildspace in | does buildspace run | does buildspace run in]
- is [buildspace every quarter | buildspace in winter | buildspace in spring | buildspace in fall | buildspace winter quarter | buildspace spring quarter | buildspace fall quarter | there buildspace in winter | there buildspace in spring | there buildspace in fall | there a winter buildspace | there a spring buildspace | there a fall buildspace | there buildspace winter quarter | there buildspace spring quarter | there buildspace fall quarter]
- does buildspace run [every quarter | in winter | in spring | in fall | winter quarter | spring quarter | fall quarter]

Answer:
Fall and spring are buildspace's main cohorts. Winter is usually a break. For the dates of the next cohort, follow https://www.instagram.com/cseeduw/ or see https://cseed.co/buildspace/

## How do I apply to buildspace?

Status: approved 1c556933747b9d9e
Topic: buildspace
Note: Before and after each application round, check that the page still has the latest dates.

- [how do I join | I want to join | I want to do | how do I do | where do I join | link to apply to | can I apply to | can I join | can I still join | are applications open for | are apps open for | when do applications open for | when do apps open for] buildspace
- how do I get into buildspace
- [I want to | where do I | where can I | can I still | when can I | when do I] apply to buildspace
- [where is | where can I find | where do I find | link to] the buildspace application
- [where is the application | when do applications open | are applications open yet | when do apps open | are apps open yet] for buildspace
- where is the buildspace application form
- where is the application form for buildspace
- buildspace [application | application link | application form]
- what is the link to apply to buildspace
- can I apply to buildspace now
- when [do buildspace applications | will buildspace applications | do buildspace apps] open
- when does the next buildspace application open
- are buildspace [applications open | applications open yet | applications open now | applications open right now | applications still open | apps open | apps open yet]

Answer:
buildspace has its own application, separate from cseed membership. To hear first when applications open, join cseed at https://cseed.co/join/ and follow https://www.instagram.com/cseeduw/. The latest is at https://cseed.co/buildspace/

## Who can apply to buildspace?

Status: approved fd6e3db3ab10fad3
Topic: buildspace

- who is buildspace for
- [who can join | who can do | who can be in | who is eligible for | am I eligible for | who gets priority for | can anyone apply to | can anyone join | can anyone do | can any major join | can non-CS majors join | what majors can join | what majors can do | can freshmen apply to | can freshmen join | can freshmen do | can sophomores apply to | can sophomores join | can sophomores do | can juniors apply to | can juniors join | can juniors do | can seniors apply to | can seniors join | can seniors do] buildspace
- is buildspace [for me | for anyone | open to anyone | open to all majors | open to any major | open for all majors | open for any major | for all majors | only for CS majors | just for CS majors]
- [can any major | can non-CS majors | what majors can] apply to buildspace
- can I [apply to | join | do] buildspace if I'm not a CS major
- do I need to be a CS major [to apply to | to join | to do | for] buildspace
- do I need to be in CS for buildspace
- what year do I need to be in for buildspace
- can I apply to buildspace as a [freshman | sophomore | junior | senior]
- can I do buildspace as a [freshman | sophomore | junior | senior]
- I'm a [freshman, can I | freshman, can I still | sophomore, can I | sophomore, can I still | junior, can I | junior, can I still | senior, can I | senior, can I still] do buildspace
- I'm a [freshman, can I | freshman, can I still | sophomore, can I | sophomore, can I still | junior, can I | junior, can I still | senior, can I | senior, can I still] apply to buildspace
- I'm a [business | psych | psychology | biology | design | math | engineering | informatics | economics | art] major, can I [apply to | join | do] buildspace

Answer:
Anyone at UW can apply to buildspace, in any year and any major. Engineering, design and informatics students, and seniors in their last quarter, get priority. If you're from another major and ready to build, we're interested.

## Do I need an idea for buildspace?

Status: approved 6426d0051c6b504f
Topic: buildspace

- do I need [an idea | a project | to have an idea | to have a project] to apply to buildspace
- do I need [an idea to join | an idea to do | an idea before | an idea before joining | a project for | a project to join | a project to do | a project before | a project before joining] buildspace
- do I need [an idea | a project | to have an idea | to have a project] before I apply to buildspace
- do I need to have [an idea for | an idea to join | an idea to do | an idea before | an idea before joining | a project for | a project to join | a project to do | a project before | a project before joining] buildspace
- can I [apply to buildspace without | join buildspace without | join buildspace without having | do buildspace without | do buildspace without having] an idea
- can I [apply to | join | do] buildspace without a project
- can I apply to buildspace without having an idea
- can I [apply to | join | do | still apply to | still join | still do] buildspace with no idea
- can I [apply to | join | do | still apply to | still join | still do] buildspace if I don't have an idea
- can I [apply to | join | do | still apply to | still join | still do] buildspace if I don't have an idea yet
- can I [apply to | join | do | still apply to | still join | still do] buildspace if I have no idea
- I don't have an idea, can I [apply to | join | do | still apply to | still join | still do] buildspace
- I don't have an idea yet, can I [apply to | join | do | still apply to | still join | still do] buildspace
- what if I have no idea for buildspace
- what if I don't have an idea for buildspace
- what if I don't have an idea yet for buildspace
- do I need to know what I want to build before buildspace

Answer:
An idea helps, because six weeks go by fast, but you don't need to have started on it. A few buildspace spots are saved for people who are still figuring it out. By week two, everyone should have an idea and be building.

## Can I do buildspace alone or in a group?

Status: approved 8145b0ef572bc4df
Topic: buildspace

- can I [do buildspace alone | apply to buildspace alone | join buildspace alone | work alone in buildspace | work alone on buildspace]
- can [I do | I apply to | I join | we do | we apply to] buildspace in a group
- can I do buildspace alone or do I need a group
- is buildspace alone or in a group
- can I work in a group in buildspace
- can I work in a group for buildspace
- can my friend and I [do buildspace | do buildspace together | apply to buildspace | apply to buildspace together | join buildspace together]
- do I need a group [for | to apply to | to do | to join] buildspace
- do I need to have a group for buildspace
- do you do buildspace alone or in a group

Answer:
Either works: solo or in a group. buildspace doesn't pair people up, but you might meet a collaborator at the kickoff.

## Do I have to come to every buildspace session?

Status: approved f0006b758d392781
Topic: buildspace

- do I need to go to [every buildspace meeting | every session for buildspace | every meeting for buildspace | everything for buildspace | buildspace every week]
- do I have to go to every buildspace build night
- is it mandatory to go to every buildspace session
- is [buildspace attendance mandatory | attendance mandatory for buildspace | attendance mandatory in buildspace | buildspace mandatory every week]
- can I miss [a buildspace session | a session of buildspace | buildspace | a week of buildspace]
- how many buildspace sessions can I miss
- how many sessions can I miss for buildspace
- how many sessions of buildspace can I miss
- how many times can I miss buildspace
- what if I [miss | can't go to | can't make it to] a buildspace session
- what if I miss buildspace
- what happens if I miss [a buildspace session | buildspace | a session of buildspace]
- what happens if I can't make it to a buildspace session
- what is the buildspace attendance policy
- what is the attendance policy for buildspace

Answer:
Yes: buildspace has six build nights, plus demo day. If you miss more than two without a solid reason, you're out.

## How long is buildspace?

Status: approved 0b1f683102b0febd
Topic: buildspace

- how many [weeks is buildspace | weeks does buildspace last | weeks does buildspace take | weeks does buildspace run | weeks long is buildspace | sessions does buildspace have | sessions are in buildspace]
- how long does buildspace [last | take | run | go | go for | run for | last for]
- how many sessions are there in buildspace

Answer:
buildspace lasts six weeks: six build nights, plus demo day.

## How competitive is buildspace?

Status: approved 2c14f261d4ccee52
Topic: buildspace

- is buildspace [competitive | selective | hard to get into | hard to join]
- how selective is buildspace
- how hard is buildspace to get into
- [is it hard to | is it competitive to | is it difficult to | do most people | does everyone | does everyone who applies] get into buildspace
- is it hard to join buildspace
- how hard is it to get into buildspace
- how hard is it to join buildspace
- how difficult is it to get into buildspace
- how [do you pick people | do you choose people | are people picked | are people chosen] for buildspace

Answer:
Space is limited, but buildspace isn't meant to be exclusive. It comes down to how many people fit in the room. We pick people who put effort into their application and show us they care.

## What do buildspace mentors do?

Status: approved 1da16271c859b0be
Topic: buildspace

- what do the mentors do in buildspace
- what do mentors do for buildspace
- are there mentors in buildspace
- are there mentors for buildspace
- does buildspace have mentors
- do [you get a mentor | I get a mentor | we get a mentor | I get help] in buildspace
- how do buildspace mentors help

Answer:
buildspace mentors are at every session. They give advice and feedback, help you debug and introduce you to new tools. They cover software, hardware, design and creative work.

## What can I build in buildspace?

Status: approved f147097ce22055b0
Topic: buildspace
Note: Each quarter, compare the four tracks with the buildspace page.

- [what can you build | what can I make | what do people build | what do people make | what should I build | what are the tracks | what tracks are there | what projects are | can I build anything | can I build hardware | can I do hardware | can I do art | can I do design] in buildspace
- what are the buildspace tracks
- what are the tracks for buildspace
- what tracks does buildspace have
- what [projects can I do | projects can I build | kind of projects are] in buildspace
- what kind of projects can I do in buildspace
- what kinds of projects can I build in buildspace
- can I do hardware for buildspace
- can I [do a hardware project | build a hardware project | make a film] in buildspace
- is buildspace [only software | only for software | just software | only for startups | just for startups]
- does it have to be software for buildspace
- does it have to be a startup for buildspace
- does my buildspace project have to be software
- does my buildspace project have to be a startup
- does my project have to be software for buildspace
- does my project have to be a startup for buildspace

Answer:
Anything you care about. buildspace has four tracks: software, hardware, extended reality (AR and VR), and creatives, such as film, writing, crochet and design. It isn't a startup incubator, and no project is too big or too small.

## What is buildHER?

Status: approved f86c7bf86e0dc10f
Topic: buildher

- buildHER
- [tell me about | tell me more about | explain | can you explain] buildHER
- what [is buildHER about | is buildHER all about | is buildHER like | does buildHER have | events does buildHER have]
- what do you do in buildHER
- how does buildHER work
- can you explain what buildHER is
- does buildHER have events
- can you tell me about buildHER
- can someone explain buildHER
- can someone explain what buildHER is

Answer:
buildHER is a safe and inclusive place for women and non-binary students to build, learn and explore entrepreneurship. It has socials, workshops and mentorship, and a yearly cohort called launchpad. More: https://cseed.co/buildher/

## Who is buildHER for?

Status: approved 157e7f3db112ccbb
Topic: buildher

- [can guys join | can guys apply to | can guys do | can guys go to | can men join | can men apply to | can men do | can men go to | can boys join | can boys apply to | can boys do | can boys go to | can anyone join | can anyone apply to | can anyone do | can anyone go to | can women join | can women apply to | can women do | can women go to | can girls join | can girls apply to | can girls do | can girls go to | can non-binary people join | can non-binary people do | can non-binary students join | can non-binary students do | who can join | who can apply to | who can do | who can go to | who can be in | am I eligible for | who is eligible for] buildHER
- can non-binary [people apply | people go | students apply | students go] to buildHER
- is buildHER [for me | for anyone | open to anyone | only for women | just for women | only for girls | just for girls | for women | for guys | for men | open to guys | open to men]
- can I [join | do | apply to] buildHER if I'm a guy
- I'm a guy, can I [join | do | apply to] buildHER
- do I need to be a [woman to join | woman to apply to | woman to do | girl to join | girl to apply to] buildHER
- I'm nonbinary, [can I join | can I do | can I apply to | am I welcome in | am I welcome at] buildHER
- can I join buildHER if I'm nonbinary
- am I welcome at buildHER if I'm nonbinary

Answer:
buildHER is for women and non-binary students who want to build, learn and explore entrepreneurship. More: https://cseed.co/buildher/

## What is launchpad?

Status: approved cac0097086867d95
Topic: launchpad

- launchpad
- [tell me about | tell me more about | explain | can you explain | how long is | how many weeks is] launchpad
- what is launchpad [about | all about | like]
- how [does launchpad work | long does launchpad last | long does launchpad run | long does launchpad take]
- what [do you do | do people do | can I build] in launchpad
- can you explain what launchpad is
- how many weeks does launchpad last
- can you tell me about launchpad
- can someone explain launchpad
- can someone explain what launchpad is

Answer:
launchpad is buildHER's six-week cohort for women and non-binary builders. You can work on anything, from a personal project to a startup. More: https://cseed.co/launchpad/

## Who is launchpad for?

Status: approved 346bd4eddd2d9de2
Topic: launchpad

- [can guys join | can guys apply to | can guys do | can guys go to | can men join | can men apply to | can men do | can men go to | can boys join | can boys apply to | can boys do | can boys go to | can anyone join | can anyone apply to | can anyone do | can anyone go to | can women join | can women apply to | can women do | can women go to | can girls join | can girls apply to | can girls do | can girls go to | can non-binary people join | can non-binary people do | can non-binary students join | can non-binary students do | who can join | who can apply to | who can do | who can go to | who can be in | am I eligible for | who is eligible for] launchpad
- can non-binary [people apply | people go | students apply | students go] to launchpad
- is launchpad [for me | for anyone | open to anyone | only for women | just for women | only for girls | just for girls | for women | for guys | for men | open to guys | open to men]
- can I [join | do | apply to] launchpad if I'm a guy
- I'm a guy, can I [join | do | apply to] launchpad
- do I need to be a [woman to join | woman to apply to | woman to do | girl to join | girl to apply to] launchpad
- I'm nonbinary, [can I join | can I do | can I apply to | am I welcome in | am I welcome at] launchpad
- can I join launchpad if I'm nonbinary
- am I welcome at launchpad if I'm nonbinary

Answer:
launchpad is for women and non-binary builders who want to make anything, from a personal project to a startup. More: https://cseed.co/launchpad/

## When does launchpad run?

Status: approved af0e7a494e9fcfcf
Topic: launchpad
Note: Each fall, check the launchpad page: the quarter, and when applications open.

- [when is | when is the next | what quarter is | how do I join | I want to join | I want to do | link to apply to | are applications open for | are apps open for] launchpad
- when [does launchpad start | will launchpad start | does launchpad start again | do launchpad applications open | will launchpad applications open | do launchpad apps open]
- when does the next launchpad start
- when does the next cohort start for launchpad
- when will the next cohort start for launchpad
- when is the next cohort for launchpad
- what quarter [is launchpad in | does launchpad run | does launchpad run in]
- [is launchpad in | is launchpad every | does launchpad run in] winter
- does launchpad run every quarter
- [how do I | I want to | where do I | where can I | when can I | when do I] apply to launchpad
- how do I get into launchpad
- where is the launchpad application
- [where is the application | when do applications open | are applications open yet | when do apps open] for launchpad
- launchpad application
- launchpad application link
- are launchpad [applications open | applications open yet | applications open now | applications still open | apps open | apps open yet]

Answer:
launchpad runs every winter quarter, and applications open in the winter. See https://cseed.co/launchpad/ for the latest.

## How is buildspace different from launchpad?

Status: approved 148f171203f4a7d4
Note: Each quarter, check both pages: the quarters, and who each is for.

- how are buildspace and launchpad different
- [what is the difference | whats the diff | difference] between [buildspace and launchpad | launchpad and buildspace]
- are buildspace and launchpad the same
- are buildspace and launchpad the same thing
- is buildspace the same as launchpad
- is launchpad different from buildspace
- how is buildspace different than launchpad
- buildspace vs launchpad
- launchpad versus buildspace

Answer:
Both are six weeks of building your own project.
• buildspace is open to anyone at UW, and its main cohorts are in fall and spring: https://cseed.co/buildspace/
• launchpad is part of buildHER. It is for women and non-binary builders, and runs every winter quarter: https://cseed.co/launchpad/

## What are saturdays?

Status: approved b94307d5f5aefc76
Topic: saturdays
Note: The site calls saturdays an experiment. Each quarter, check that it still runs and that this still describes it.

- saturdays
- [tell me about | tell me more about | explain | can you explain] saturdays
- what [is saturdays about | is saturdays all about | are saturdays like]
- how do saturdays work
- what [do you do | do people do | do we do | happens | is there to do] at saturdays
- can you explain what saturdays is
- can you tell me about saturdays
- can someone explain saturdays
- can someone explain what saturdays is

Answer:
saturdays is cseed's weekly build session: bring your laptop, work on a project or find one, and meet other builders. There is little structure and no cohort to join. Sign up at https://luma.com/uwcseed

## When are saturdays?

Status: approved 537e11c44f081a23
Topic: saturdays
Note: Before each quarter, check the time on the saturdays page and on Luma.

- what time [are saturdays | is saturdays at | do saturdays start | do saturdays end | do saturdays run | do saturdays meet]
- when [do saturdays start | do saturdays end | do saturdays run | do saturdays meet | are saturdays held | is the next saturdays]
- how [long are saturdays | long do saturdays last | long do saturdays go | long do saturdays run | late do saturdays go | late do saturdays run | late are saturdays | often are saturdays | often do saturdays run]
- until when do saturdays go
- from when until when are saturdays
- what are the hours for saturdays
- what are the hours of saturdays
- are saturdays [every week | held every week | weekly | held weekly]
- do saturdays run every week

Answer:
saturdays run weekly, 12 PM to 3 PM. The event page has the details: https://luma.com/uwcseed

## Where are saturdays?

Status: approved d830f2997daed232
Topic: saturdays
Note: Before each quarter, check the place on the saturdays page and on Luma.

- where [are saturdays at | are saturdays held | do saturdays run | do saturdays meet | is Foundations for saturdays]
- where do I [go for | go to | need to go for] saturdays
- what is the [location of | location for | address of | address for] saturdays
- what building are saturdays in
- is saturdays on campus
- is saturdays held on campus
- saturdays location
- saturdays address
- how do I get to saturdays

Answer:
saturdays are at Foundations in Capitol Hill. The event page has the details: https://luma.com/uwcseed

## How do I sign up for saturdays?

Status: approved b7cffbd36a8c075d
Topic: saturdays

- [how do I go | how do I RSVP | where do I RSVP | link | what do I bring | what should I bring | should I bring anything | who can go | can anyone go] to saturdays
- [how do I RSVP | where do I RSVP | where can I RSVP | link | what is the link | what do I need] for saturdays
- where do I sign up for saturdays
- where can I sign up for saturdays
- saturdays link
- do I need [a project | an idea | a laptop | to be in buildspace] for saturdays
- do I need [a project | an idea | to have a project | to have an idea | to be in buildspace | to do buildspace] to go to saturdays
- can I go to saturdays [without a project | without an idea | with no project]
- can I go to saturdays if I don't have a project
- can I go to saturdays if I don't have an idea
- I don't have a project, can I go to saturdays
- I don't have a project, can I still go to saturdays
- I don't have an idea, can I still go to saturdays
- what do I need to bring to saturdays
- do I need to bring anything to saturdays
- do I need to bring my laptop to saturdays
- should I bring my laptop to saturdays
- can I go to saturdays if I'm not in buildspace
- is saturdays open to anyone
- can I just go to saturdays

Answer:
Sign up for saturdays at https://luma.com/uwcseed. Bring your laptop. You don't need a project: you can find one there. It's open to people from all walks who like to build.

## When is the next event?

Status: approved c7c000851492e248

- when is the next cseed event
- when [is your next event | is the next meeting | are meetings | are cseed meetings | does cseed meet | do you meet]
- what [is the next event | is coming up | events are coming up | events do you have | events are there | events are happening | is the event schedule]
- what is the next cseed event
- [when are | when are cseed | what are the upcoming | any | any upcoming | are there any upcoming | upcoming | upcoming cseed | where can I see | where can I find | where do I find] events
- when is the next cseed meeting
- what events do you have coming up
- what cseed events are coming up
- [what events are there | what events are happening | what are the events | are there events | are there any events | is there anything | is there anything happening | anything happening | any events] this week
- [any | are there any | do you have any] events coming up
- do you have any events this week
- where [can I see upcoming | do I see upcoming | do I find upcoming | can I find upcoming | do I find cseed | do I RSVP for | can I RSVP for] events
- where can I see what events are coming up
- [event | cseed event | cseed | link to the | where is the | where is the event | is there a | is there an event | do you have a] calendar
- calendar
- calendar link
- where can I [find the | find the event | see the] calendar
- is there a calendar for events
- do you have an event calendar
- event schedule
- how do I sign up for events
- how do I RSVP for events
- where do I sign up for events

Answer:
Upcoming events and sign-ups are on our calendar: https://luma.com/uwcseed

## Where can I follow cseed?

Status: approved 0c7bfabf0383a6a7

- where can I follow you
- how do I follow you
- how do I follow cseed
- instagram
- [cseed | link to | link to your | what is your | what is the | what is the cseed | what is cseed on | do you have an | does cseed have an | is there an | are you on] instagram
- instagram link
- linkedin
- [cseed | link to your | what is your | what is the | what is the cseed | do you have a | does cseed have a | are you on] linkedin
- linkedin link
- [social | cseed social | do you have social | does cseed have social | what is your social] media
- social media links
- [what are your | what are the | what are cseed's | cseed | do you have] socials
- socials

Answer:
Instagram: https://www.instagram.com/cseeduw/
LinkedIn: https://www.linkedin.com/company/cseeduw/

## How do I contact cseed?

Status: approved fe66ad6324da8c0c

- how do I [contact you | email you | email cseed | contact an officer | ask an officer]
- who [do I contact | should I contact | can I contact | do I ask | do I ask questions | can I ask questions | can I ask | should I ask | do I email | can I email]
- who [do I contact | should I contact | can I contact | do I email | can I email | should I email] with questions
- who do I contact if I have a question
- who do I contact if I have questions
- who do I ask if I have questions
- who do I ask if I have a question
- where can I ask questions
- where do I ask questions
- what is [your email | the email | the cseed email | your email address]
- cseed email
- email address
- is there an email for questions
- is there an email I can contact
- who do I contact for help
- how do I ask an officer a question
- I have a question for an officer
- can I contact an officer

Answer:
Ask an officer in this server, or email questions@cseed.co.

## Who runs cseed?

Status: approved f23ddb543dc497bb

- who [runs this | are the officers | are your officers | are the cseed officers | are the current officers | is on the team | leads cseed | is in charge | is in charge here | is the president | is your president | is the cseed president | are the advisors | are the cseed advisors | is behind cseed]
- who is [on the cseed team | on the officer team | in charge of cseed | the president of cseed]
- where can I [see the officers | see the team | meet the team]

Answer:
Meet the student team and our advisors at https://cseed.co/about-us/

## What are the rules?

Status: approved 0b0dd5c4003d2ce5

- rules
- what are the [cseed rules | rules for cseed | rules of cseed | rules here]
- where [are | can I read | can I find | can I see] the rules
- are there rules
- are there any rules
- code of conduct
- [cseed | what is the | what is your | what is the cseed | where is the | do you have a | is there a | does cseed have a | link to the] code of conduct
- where can I [read | find | see] the code of conduct
- how do I report someone
- how do I report a member
- who do I report someone to

Answer:
Our code of conduct is at https://cseed.co/code-of-conduct/. If something goes against it, please tell any officer. We keep reports as confidential as possible. For an urgent safety concern, contact SafeCampus or UWPD. In an emergency, call 911.

## I don't feel safe

Status: approved 6fdb44a237321b15
Note: Keep these wordings narrow, and the answer calm and plain. Each quarter, check the numbers and hours at their sources, last read on 2026-12-26: 911 and SafeCampus at https://www.washington.edu/safecampus/, the after-hours guide at https://www.washington.edu/safecampus/after-hours-resources/, and 988 at https://988lifeline.org/get-help/. The last paragraph is from the code of conduct.

- I [feel unsafe | want to kill myself | want to hurt myself | want to die | feel suicidal | have suicidal thoughts | don't want to live | was assaulted | was sexually assaulted | got assaulted | was harassed | got harassed | was sexually harassed | was harassed at cseed | was harassed at saturdays | was harassed at buildspace | want to report harassment]
- I'm [not safe | in danger | going to kill myself | thinking about suicide | thinking of suicide | thinking about killing myself | thinking of killing myself | thinking about hurting myself | suicidal | feeling suicidal | having suicidal thoughts | hurting myself | self harming | being threatened | being stalked | being harassed | being bullied]
- someone [is in danger | hurt me | is hurting me | hit me | attacked me | assaulted me | threatened me | is threatening me | is stalking me | harassed me | is harassing me | keeps harassing me | harassed me at cseed | harassed me at saturdays | harassed me at buildspace | made me uncomfortable | made me feel uncomfortable | made me feel unsafe]
- my friend [is in danger | is suicidal | wants to kill themselves | is thinking about suicide]
- I want to end my life
- I don't want to [live anymore | be alive | be alive anymore]
- I'm depressed and want to give up
- I'm feeling depressed and want to give up
- I'm depressed and want to die
- I was harassed [by a member | at a cseed event | at an event]
- [a member is harassing | a member harassed | an officer harassed] me
- I was harassed at [cseed, | a cseed event, | an event, | saturdays, | buildspace,] what do I do
- someone [harassed me | made me uncomfortable | made me feel uncomfortable | made me feel unsafe] at a cseed event
- someone [harassed me | made me feel uncomfortable | made me feel unsafe] at an event
- someone made me [uncomfortable at cseed | feel uncomfortable at cseed | feel unsafe at cseed | uncomfortable at an event | uncomfortable at saturdays | feel uncomfortable at saturdays | feel unsafe at saturdays | uncomfortable at buildspace | feel uncomfortable at buildspace | feel unsafe at buildspace]
- I was harassed, what do I do
- what do I do if [I was harassed | someone harassed me | someone is harassing me]
- [someone | a member | an officer] at [cseed | saturdays | buildspace] made me [uncomfortable | feel uncomfortable | feel unsafe]
- how do I report harassment
- where do I report harassment
- who do I report harassment to
- who do I tell about harassment
- someone is harassing me at [cseed | a cseed event | an event | saturdays | buildspace]

Answer:
If you or someone else is in danger, call 911.

If you are thinking about suicide or self-harm, call or text 988. The 988 Lifeline is free, confidential and always open.

If you were harassed or don't feel safe, UW SafeCampus can help: 206-685-7233, Monday to Friday, 8 AM to 5 PM, except UW holidays. For nights and weekends, it lists who can help here: https://www.washington.edu/safecampus/after-hours-resources/

If it happened in cseed, you can also tell any officer. Reports are kept as confidential as possible.

## How can I support cseed?

Status: approved 9aacf9b432917be5
Note: The giving page is a campaign with a goal for March 31, 2027. After that date, check the link. Each quarter, check whether gifts have become tax-deductible.

- how do I [donate | donate to cseed | give to cseed | help cseed | sponsor cseed | sponsor you | sponsor a cseed event | become a sponsor | become a cseed sponsor]
- [where do I | where can I | can I | I want to | link to] donate
- [where do I | where can I | can I | I want to] donate to cseed
- I want to support cseed
- [I want to | can a company | can my company | can companies | how does a company | how can a company | how can my company | my company wants to] sponsor cseed
- donation link
- donate
- [can my company | how can my company | my company wants to] sponsor you
- who do I contact [about sponsoring cseed | about sponsoring | about sponsorship | to sponsor cseed]
- my company wants to sponsor [cseed, who do I | cseed, who do we | you, who do I | you, who do we] contact

Answer:
You can give at https://cseed.co/giving-month/. Gifts are not tax-deductible at this time. To sponsor cseed, email partnerships@cseed.co.

## Is my gift to cseed tax-deductible?

Status: approved c1156367e4b277c2
Note: Each quarter, and before any campaign, check the giving page: this changes when the IRS approves the application.

- is [my donation tax-deductible | my gift tax-deductible | a donation tax-deductible | donating tax-deductible | donating to cseed tax-deductible | cseed a 501c3 | cseed a nonprofit | cseed a non-profit | cseed tax-exempt]
- [is my donation | is a donation | are gifts] to cseed tax-deductible
- are gifts tax-deductible
- can I deduct my [donation | donation from my taxes | gift]
- can I write off my donation
- do I get a tax deduction for donating
- do I get a tax deduction if I donate

Answer:
No, not at this time. The CSEED Foundation is a Washington nonprofit corporation, but not yet a 501(c)(3) tax-exempt organization. It is preparing its application. See https://cseed.co/giving-month/
