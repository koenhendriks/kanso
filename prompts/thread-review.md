<!--
Kanso starts Claude with this prompt when you press c on a review thread
of someone else's merge request. The merge request with all its threads
is in Claude's system prompt.

Variables: {mr} {title} {author} {branch} {url} {key} {summary}
           {thread_author} {thread_location} {thread}
Comments like this one are left out of the prompt.
-->
I'm reviewing merge request {mr}, "{title}" by {author}. It has this thread:

{thread_author} on {thread_location}:
{thread}

Look at the code it points to and help me reply: is the point valid, and does this branch address it yet? The replies so far are in your system prompt. Don't change any code.
