# What the bot answers when someone @mentions it

The bot sends the text under `Answer:` word for word. It writes nothing itself, and there is no AI. If no answer is clear, it sends "No clear answer".

**Officers:** a `draft` is never sent. Check its facts, then change `Status: draft` to `Status: approved` in a pull request. The bot will not answer in any channel until "No clear answer" and "Too many questions" are approved. These drafts were written on 2026-12-26 from the public pages of cseed.co.

Each question looks like this:

- `## ` and the question.
- `Status:` is `draft` or `approved`.
- `Topic:` is for a question about one program. Each wording must then name that program.
- Lines that start with `- ` are other wordings. Order, small words such as "the" and "how", and plurals do not matter.
- `Answer:` and then the text, up to 1500 characters. Write links in full, and mention nobody.

The bot answers only if every word that matters in someone's question is in one wording. When it refuses a good question, add that wording, and add the question to `tests/mentions_questions.txt`. `cargo test` checks this file and names the line of any mistake.

## No clear answer

Status: draft

Answer:
I don't have an officer-approved answer for that. Please ask an officer in this server, or email questions@cseed.co.

## Too many questions

Status: draft

Answer:
That's a lot of questions, so I'm taking a break. Please try again later. If you need an answer now, ask an officer in this server or email questions@cseed.co.

## Same words

- cseed: club, c seed, uw cseed, organization
- buildspace: build space
- buildher: build her
- launchpad: launch pad
- saturdays: saturday session, saturday build session, saturdays session, cseed saturdays
- join: sign up, signup, register, become a member, become member, get in, membership
- apply: application, applying, app
- go: come, attend
- anyone: anybody, everyone
- email: e mail
- start: begin
- run: happen, happening, take place
- group: team, with friends, with a friend, with other people, together
- instagram: insta, ig
- contact: reach, get in touch with, message
- miss: skip
- freshman: freshmen, first year
- alone: solo, by myself, on my own
- idea: project idea

## What is cseed?

Status: draft

- cseed
- tell me about cseed
- what does cseed do
- what is cseed for
- what is cseed all about
- explain cseed

Answer:
cseed is a community of builders at the University of Washington and across Seattle. We bring curious people together to build, design and try something new, and all experience levels are welcome. More: https://cseed.co

## What programs does cseed have?

Status: draft

- what programs are there
- what programs do you run
- what programs does cseed run
- list of programs
- list the programs
- what programs can I join

Answer:
cseed has four programs:
• buildspace: six weeks to build a project you care about
• buildHER: events for women and non-binary students
• launchpad: buildHER's six-week winter cohort
• saturdays: a weekly build session
Each has a page on https://cseed.co

## How do I join cseed?

Status: draft

- how do I join
- where do I join
- where can I join cseed
- join form
- where is the join form
- link to join
- how do I become a cseed member
- how do I become a member of cseed
- how do I apply to cseed
- how do I apply to join
- how do I apply to join cseed

Answer:
Fill in the form at https://cseed.co/join/ with your UW email address. It takes about 2 minutes. If we email you a link, open it to finish joining. This is club membership: buildspace has its own application.

## Who can join cseed?

Status: draft

- who can join
- who is cseed for
- can anyone join
- can anyone join cseed
- is cseed open to anyone
- is cseed open to all majors
- can I join with any major
- what majors can join
- do I need to be a CS major to join
- can I join if I'm not in CS
- can I join if I'm not a CS major
- do I have to be a CS major to join cseed
- do I need experience to join
- can I join with no experience
- can I join without experience
- do I need experience to join cseed
- do I need coding experience to join
- can UW Bothell students join
- can UW Tacoma students join
- can Bothell and Tacoma students join
- can Bothell students join
- can Tacoma students join

Answer:
Membership is for University of Washington students at Seattle, Bothell and Tacoma. Every major and every experience level is welcome. Join at https://cseed.co/join/

## What is buildspace?

Status: draft
Topic: buildspace

- tell me about buildspace
- what is buildspace all about
- how does buildspace work
- what do you do in buildspace
- explain buildspace
- what is the buildspace program

Answer:
buildspace gives you six weeks to bring your own idea to life, next to people building theirs. You commit to a project, share your progress each week, get advice from mentors and show what you made at the end. More: https://cseed.co/buildspace/

## When does buildspace run?

Status: draft
Topic: buildspace

- when is buildspace
- when does buildspace start
- when does the next buildspace start
- when is the next buildspace
- when is the next buildspace cohort
- when does the next buildspace cohort start
- what quarter is buildspace
- which quarters does buildspace run
- is buildspace in the winter
- is there a winter buildspace cohort
- is there a winter buildspace
- is there a spring buildspace
- is there a fall buildspace
- does buildspace run in spring
- does buildspace run in fall
- when does buildspace run next
- does buildspace run in winter

Answer:
Fall and spring are buildspace's main cohorts. Winter is usually a break. For the dates of the next cohort, follow https://www.instagram.com/cseeduw/ or see https://cseed.co/buildspace/

## How do I apply to buildspace?

Status: draft
Topic: buildspace

- how do I join buildspace
- how do I get into buildspace
- where do I apply for buildspace
- where is the buildspace application
- where is the buildspace application form
- buildspace application link
- buildspace application form
- when do buildspace applications open
- when does the next buildspace application open
- when can I apply for buildspace
- can I still apply to buildspace
- are buildspace applications open
- is the buildspace application open yet
- are buildspace applications open now

Answer:
buildspace has its own application, separate from cseed membership. To hear first when applications open, join cseed at https://cseed.co/join/ and follow https://www.instagram.com/cseeduw/. The latest is at https://cseed.co/buildspace/

## Who can apply to buildspace?

Status: draft
Topic: buildspace

- who is buildspace for
- who can join buildspace
- can anyone apply to buildspace
- can anyone join buildspace
- is buildspace open to anyone
- is buildspace open to all majors
- is buildspace open to any major
- is buildspace open to every major
- can freshmen apply to buildspace
- can freshmen join buildspace
- can seniors apply to buildspace
- what majors can apply to buildspace
- do I need to be a CS major to apply to buildspace

Answer:
Anyone at UW can apply to buildspace, in any year and any major. Engineering, design and informatics students, and seniors in their last quarter, get priority. If you're from another major and ready to build, we're interested.

## Do I need an idea for buildspace?

Status: draft
Topic: buildspace

- do I need an idea to apply to buildspace
- do I need an idea to join buildspace
- do I need an idea before buildspace
- do I need a project for buildspace
- do I need a project to apply to buildspace
- do I have to have an idea for buildspace
- do I need to have an idea to apply to buildspace
- do I need an idea before I apply to buildspace
- do I need to have an idea before I apply to buildspace
- can I apply to buildspace without an idea
- can I apply to buildspace without a project
- can I join buildspace without an idea
- what if I have no idea for buildspace
- what if I don't have an idea for buildspace

Answer:
An idea helps, because six weeks go by fast, but you don't need to have started on it. A few buildspace spots are saved for people who are still figuring it out. By week two, everyone should have an idea and be building.

## Can I do buildspace alone or in a group?

Status: draft
Topic: buildspace

- can I do buildspace alone
- can I work alone in buildspace
- can I do buildspace in a group
- can I work in a group in buildspace
- can I apply to buildspace alone
- can I apply to buildspace in a group
- do I need a group for buildspace
- do I need a group to apply to buildspace
- how big are buildspace groups

Answer:
Either works: solo or in a group. buildspace doesn't pair people up, but you might meet a collaborator at the kickoff.

## Do I have to come to every buildspace session?

Status: draft
Topic: buildspace

- do I have to go to every buildspace session
- do I have to attend every buildspace session
- do I need to attend all buildspace sessions
- is buildspace attendance required
- is buildspace attendance mandatory
- is it mandatory to go to every buildspace session
- can I miss a buildspace session
- how many buildspace sessions can I miss
- what if I miss a buildspace session
- what happens if I miss a buildspace session
- what is the buildspace attendance policy

Answer:
Yes: buildspace has six build nights, plus demo day. If you miss more than two without a solid reason, you're out.

## How long is buildspace?

Status: draft
Topic: buildspace

- how many weeks is buildspace
- how long does buildspace last
- how long does buildspace take
- how long does buildspace run
- how long is a buildspace cohort

Answer:
buildspace lasts six weeks: six build nights, plus demo day.

## How competitive is buildspace?

Status: draft
Topic: buildspace

- is buildspace competitive
- is buildspace hard to get into
- how hard is it to get into buildspace
- is it hard to join buildspace
- how selective is buildspace
- how do you pick people for buildspace

Answer:
Space is limited, but buildspace isn't meant to be exclusive. It comes down to how many people fit in the room. We pick people who put effort into their application and show us they care.

## What do buildspace mentors do?

Status: draft
Topic: buildspace

- are there mentors in buildspace
- does buildspace have mentors
- do you get a mentor in buildspace
- who are the buildspace mentors
- how do buildspace mentors help

Answer:
buildspace mentors are at every session. They give advice and feedback, help you debug and introduce you to new tools. They cover software, hardware, design and creative work.

## What can I build in buildspace?

Status: draft
Topic: buildspace

- what are the buildspace tracks
- what tracks does buildspace have
- what projects can I do in buildspace
- what kind of projects are in buildspace
- can I build hardware in buildspace
- can I do hardware in buildspace
- can I do a hardware project in buildspace
- does my buildspace project have to be software
- does my buildspace project have to be a startup

Answer:
Anything you care about. buildspace has four tracks: software, hardware, extended reality (AR and VR), and creatives, such as film, writing, crochet and design. It isn't a startup incubator, and no project is too big or too small.

## What is buildHER?

Status: draft
Topic: buildher

- tell me about buildHER
- what is buildHER all about
- what does buildHER do
- explain buildHER
- who is buildHER for
- who can join buildHER
- what events does buildHER have

Answer:
buildHER is a safe and inclusive place for women and non-binary students to build, learn and explore entrepreneurship. It has socials, workshops and mentorship, and a yearly cohort called launchpad. More: https://cseed.co/buildher/

## What is launchpad?

Status: draft
Topic: launchpad

- tell me about launchpad
- how does launchpad work
- explain launchpad
- who is launchpad for
- who can apply to launchpad
- who can join launchpad
- how long is launchpad
- how long does launchpad last
- how long does launchpad run
- how many weeks is launchpad

Answer:
launchpad is buildHER's six-week cohort for women and non-binary builders. You can work on anything, from a personal project to a startup. More: https://cseed.co/launchpad/

## When does launchpad run?

Status: draft
Topic: launchpad

- when is launchpad
- when does launchpad start
- when is the next launchpad cohort
- when is the launchpad cohort
- when does the next launchpad cohort start
- what quarter is launchpad
- how do I apply to launchpad
- how do I join launchpad
- where do I apply for launchpad
- when do launchpad applications open
- when can I apply for launchpad
- are launchpad applications open

Answer:
launchpad runs every winter quarter, and applications open in the winter. See https://cseed.co/launchpad/ for the latest.

## What are saturdays?

Status: draft
Topic: saturdays

- tell me about saturdays
- what is the saturday session
- how do saturdays work
- what do you do at saturdays
- what do people do at saturdays
- explain saturdays

Answer:
saturdays is cseed's weekly build session: bring your laptop, work on a project or find one, and meet other builders. There is little structure and no cohort to join. Sign up at https://luma.com/uwcseed

## When are saturdays?

Status: draft
Topic: saturdays

- what time are saturdays
- what time is the saturday session
- what time do saturdays start
- when do saturdays run
- what time do saturdays run
- when do saturdays start
- what time do saturdays end
- when do saturdays end
- how long are saturdays
- what are the hours for saturdays
- when is the next saturdays
- are saturdays every week
- are saturdays weekly
- when are saturdays held
- are saturdays held every week
- are saturdays held weekly

Answer:
saturdays run weekly, 12 PM to 3 PM. Check https://luma.com/uwcseed before you go, because plans can change.

## Where are saturdays?

Status: draft
Topic: saturdays

- where are saturdays held
- where do I go for saturdays
- where do saturdays run
- where do saturdays meet
- what is the location of saturdays
- what is the address for saturdays
- what building are saturdays in
- are saturdays on campus

Answer:
saturdays are at Foundations in Capitol Hill, not on campus. The event page has the details: https://luma.com/uwcseed

## How do I sign up for saturdays?

Status: draft
Topic: saturdays

- how do I go to saturdays
- do I need to sign up for saturdays
- do I have to RSVP for saturdays
- where do I RSVP for saturdays
- do I need a project for saturdays
- do I need an idea for saturdays
- can I come to saturdays without a project
- do I need an idea to go to saturdays
- do I need a project to go to saturdays
- what should I bring to saturdays
- should I bring anything to saturdays
- do I need to bring anything to saturdays
- what do I need to bring to saturdays

Answer:
Sign up for saturdays at https://luma.com/uwcseed. Bring your laptop. You don't need a project: you can find one there.

## When is the next event?

Status: draft

- when is the next cseed event
- what events are coming up
- what is coming up
- what events do you have
- are there events this week
- are there any events this week
- what events are happening
- are there any events coming up
- what are the upcoming events
- upcoming cseed events
- what cseed events are coming up
- where can I see events
- where can I find events
- where do I find cseed events
- event calendar
- cseed event calendar
- where is the event calendar
- where is the calendar
- where can I find the calendar
- calendar link
- is there an event calendar
- event schedule
- when is the next meeting
- when is the next cseed meeting
- when are cseed events
- how do I sign up for events
- where do I RSVP for events

Answer:
Upcoming events and sign-ups are on our calendar: https://luma.com/uwcseed

## Where can I follow cseed?

Status: draft

- cseed instagram
- instagram link
- linkedin link
- what is your instagram
- what is the instagram
- do you have an instagram
- do you have instagram
- cseed linkedin
- what is your linkedin
- do you have a linkedin
- cseed social media
- what are your socials
- cseed socials
- social media links
- where can I follow you

Answer:
Instagram: https://www.instagram.com/cseeduw/
LinkedIn: https://www.linkedin.com/company/cseeduw/

## How do I contact cseed?

Status: draft

- how can I contact you
- who do I contact with questions
- what is your email
- what is the cseed email
- how do I email cseed
- who can I email with questions
- how do I contact an officer
- who do I contact
- who should I contact
- who should I contact with questions
- how do I contact the officers
- how do I talk to an officer

Answer:
Ask an officer in this server, or email questions@cseed.co.

## Who runs cseed?

Status: draft

- who are the officers
- who are the cseed officers
- who is on the cseed team
- who leads cseed
- who is the president
- who is the cseed president
- who is in charge
- who is in charge of cseed

Answer:
Meet the student team and our advisors at https://cseed.co/about-us/

## What are the rules?

Status: draft

- what is the code of conduct
- where is the code of conduct
- cseed code of conduct
- what are the cseed rules
- where are the rules
- where can I read the rules
- where can I read the code of conduct
- how do I report someone
- how do I report a member
- how do I report harassment
- who do I report a problem to
- who do I report harassment to

Answer:
Our code of conduct is at https://cseed.co/code-of-conduct/. If something goes against it, please tell any officer. We keep reports as confidential as possible. For an urgent safety concern, contact SafeCampus or UWPD.

## How can I support cseed?

Status: draft

- how do I donate
- how do I donate to cseed
- where can I donate
- can I donate to cseed
- how can I give to cseed
- how can I sponsor cseed
- can a company sponsor cseed
- how can my company sponsor cseed
- how do I become a sponsor

Answer:
Thank you! See https://cseed.co/giving-month/ or email partnerships@cseed.co.
