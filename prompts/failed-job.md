<!--
Kanso starts Claude with this prompt when you press c on a failed pipeline
job. The end of the job's log and the merge request are in Claude's system
prompt; the worktree has the merge request's branch.

Variables: {mr} {title} {branch} {url} {key} {summary}
           {job} {stage} {job_url}
Comments like this one are left out of the prompt.
-->
The {job} job (stage {stage}) failed in the pipeline of merge request {mr}, "{title}". The end of its log is in your system prompt.

Find out why it failed, reproduce it locally if you can, and fix it on this branch. If the failure has nothing to do with this change (a flaky test, the runner, an outage), tell me that instead of changing code.
