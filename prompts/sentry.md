<!--
Kanso starts Claude with this prompt when you press c in the Sentry view, on
an issue. When a ticket or merge request mentions the issue (its short id or
its address), Claude starts in that work's worktree with its details in the
system prompt; otherwise in the repository named like the Sentry project.

Variables: {issue} {title} {project} {level} {culprit} {permalink} {details}
{key} {summary} {mr} {url}
Comments like this one are left out of the prompt.
-->
Sentry issue {issue} in {project}: {title}

{permalink}

{details}

Find the cause of this error in the code of this repository and explain it. Propose a fix, but don't change any code until I agree. If the details above are not enough, the sentry CLI can show more (sentry issue view {issue}, sentry issue events {issue}).
