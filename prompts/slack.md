<!--
Kanso starts Claude with this prompt when you press c in the Slack view: on
a message (with its thread when it has one), in an open thread, or on a
conversation in the list (its latest messages). When they name a ticket or
merge request Kanso knows, Claude starts in its worktree with its details
in the system prompt.

Variables: {channel} {thread} {key} {summary} {mr} {title} {url}
Comments like this one are left out of the prompt.
-->
This is from {channel} on Slack:

{thread}

Help me answer it. When it is about code, look at the code in this repository first. Don't change any code unless I ask.
