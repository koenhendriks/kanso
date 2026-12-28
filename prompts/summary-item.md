<!--
Kanso starts Claude with this prompt when you press c on a whole item of the
Dashboard's daily summary (Tab selects one). It runs in the worktree of the
first merge request or ticket the item is about, with its details in the
system prompt; an item about a mail runs in Kanso's mail folder.

Variables: {item} {why} {items} {kind} {priority}
Comments like this one are left out of the prompt.
-->
Today's summary of my work has this item ({kind}, priority {priority}): {item}

{why}

It is about:

{items}

Help me with this item as a whole, not only its first part. When your system prompt describes a merge request or ticket, this directory is its worktree; look the others up yourself, with glab or in their own repository. Start by telling me where each part stands, what is needed from me and in which order. Don't change any code and don't post, approve or send anything unless I ask.
