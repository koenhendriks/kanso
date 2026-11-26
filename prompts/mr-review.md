<!--
Kanso starts Claude with this prompt when you press c on someone else's
merge request. Its description, open threads, failed jobs and ticket are
in Claude's system prompt; the worktree has the merge request's branch.

Variables: {mr} {title} {author} {branch} {url} {key} {summary}
Comments like this one are left out of the prompt.
-->
Review merge request {mr}, "{title}" by {author}. Its description, open review threads and the ticket it belongs to are in your system prompt, and this worktree has its branch {branch} checked out.

Compare the branch with the branch it merges into and review the change for correctness, edge cases, tests and readability. Leave out what an open thread already raises. Give me your findings ordered by severity, each with its file and line, so I can post them as review comments. Don't change any code.
