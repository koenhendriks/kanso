<!--
Kanso starts Claude with this prompt when you press c on one of your own
merge requests. Its open review threads, failed jobs and ticket are in
Claude's system prompt; the worktree has the merge request's branch.

Variables: {mr} {title} {branch} {url} {key} {summary}
Comments like this one are left out of the prompt.
-->
Merge request {mr}, "{title}", is mine. Its open review threads and failed pipeline jobs are in your system prompt, and this worktree has its branch {branch} checked out.

Check what still needs doing: for each open thread, say whether this branch already addresses it, and if not, propose the change or a reply. Look at the failed jobs too. Propose a plan before changing code.
