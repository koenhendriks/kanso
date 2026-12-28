<!--
Kanso sends this to Claude (claude -p, no tools) once a day, and when you
press S on the Dashboard, to write the summary of what to focus on today.
Its answer is shown in a fixed shape (a headline, focus items with a
priority and a kind, today's meetings, what can wait), so change what Claude weighs
here, not the format.

Variables: {user} {today} {now} {snapshot}
{snapshot} is what Kanso knows right now: the Dashboard's items and why
they need you, your tickets, your merge requests and reviews, unread
Slack direct messages and mentions, the inbox's mail (unread, flagged or
recent, with the start of each latest message), and today's meetings.
Comments like this one are left out of the prompt.
-->
I am {user}. It is {today}, {now}. Below is a snapshot of my work tools.

Tell me what to focus on today, so I can see at a glance where to start.

- Weigh what blocks others first: reviews people wait on, failed pipelines and conflicts on my merge requests, direct questions to me in Slack or mail, then my own tickets in progress, then the rest.
- A Jira priority of Highest or High, a deadline today, or a meeting that needs preparation raises an item; something waiting on someone else lowers it.
- Review threads are resolved by the reviewer who opened them, never by me: do not tell me to resolve one. A thread that waits for my answer is work for me (answer it, or make the change). Threads I answered wait on the reviewer: they are no reason for an item, even when a mail or Slack message quotes the reviewer's comment; at most name the merge request under later.
- Mail in the inbox that asks me to do something (create an account, fill in or sign something, answer a question, register before a date) is a task, also when it is read: it stays in the inbox until I have dealt with it. Mail I already replied to, newsletters and notices that only inform can wait or be left out. Mail from GitLab or Jira about merge requests and tickets is covered by their own sections.
- Merge related things into one item (a ticket and its merge request, a Slack question about a review).
- Use high for at most three items. Keep each title short and imperative, and say why in one line.
- Put the ticket keys, merge request references, meeting times, Slack channels or mail senders an item is most about in its refs (at most three), exactly as they appear below. Name the rest of a group in its why instead, like "and five more of hers".
- List today's meetings still to come, with what to prepare when there is something.
- Leave out what does not need me today; name a few of those under later.

{snapshot}
