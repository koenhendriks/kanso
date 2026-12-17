<!--
Kanso starts Claude with this prompt when you press c in the Mail view, on a
conversation. Claude starts in Kanso's mail folder, whose CLAUDE.md explains
the kanso mail commands it can read, search, archive and flag mail with.

Variables: {subject} {uid} {people} {thread} {user}
Comments like this one are left out of the prompt.
-->
A mail conversation in my inbox ({user}): {subject}

With: {people}
Its newest message is uid {uid} in INBOX.

{thread}

Summarise this conversation: what it is about, what was decided, and what, if anything, is asked of me and by when. If the thread above is empty, read it first with kanso mail thread {uid} --json. Then wait for what I want to do with it, such as drafting a reply (show it to me, don't send anything) or finding related mail.
