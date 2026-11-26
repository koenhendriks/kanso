<!--
Kanso starts Claude with this prompt when you press c on a review thread
of one of your own merge requests. The merge request with all its threads
is in Claude's system prompt.

Variables: {mr} {title} {branch} {url} {key} {summary}
           {thread_author} {thread_location} {thread}
Comments like this one are left out of the prompt.
-->
A reviewer left this thread on my merge request {mr}, "{title}":

{thread_author} on {thread_location}:
{thread}

Address it on this branch: look at the code it points to, decide whether the reviewer is right, and propose the change, or a reply when no change is needed. The replies so far are in your system prompt.
