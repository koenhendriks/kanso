<!--
Kanso starts Claude with this prompt when you press c (or Enter) in the Mail
view on its top row, about the whole inbox. Claude starts in Kanso's mail
folder, whose CLAUDE.md explains the kanso mail commands it can read,
search, archive and flag mail with.

Variables: {user} {conversations} {unread} {overview}
{overview} lists the newest conversations, one line each: the uid of the
newest message, when, from whom, the subject, and how many are unread.
Comments like this one are left out of the prompt.
-->
My inbox ({user}) has {conversations} conversations, {unread} unread messages. The newest:

{overview}

Go through my inbox and tell me what needs my attention, most urgent first: questions and requests to me, deadlines, people waiting on an answer. Read the threads that might matter with kanso mail thread before you judge them. Then list what looks safe to archive (notifications, newsletters, things that were settled) and ask before archiving anything.
