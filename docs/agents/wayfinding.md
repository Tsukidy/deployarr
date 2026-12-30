# Wayfinding operations

The `wayfinder` skill in the `mattpocock-skills` plugin reads this page, through [Wayfinding operations](issue-tracker.md#wayfinding-operations) on the issue tracker page. A person starts it by typing `/wayfinder`. The skill charts an effort too big for one session as a map of decision tickets, then resolves the tickets one at a time. This page expresses its operations through the rules on the [Issue tracker](issue-tracker.md) page. Where the skill and these pages differ, follow these pages.

## Maps and their tickets

- A map is one issue labeled `wayfinder:map`. Like an epic, it carries no category or state label, and the Triage label workflow leaves it without `needs-triage`.
- A map has no parent. Its body has the sections the skill gives it: Destination, Notes, Decisions so far, Not yet specified, and Out of scope. Its Notes name the milestone it serves, if any.
- Each ticket on a map is a sub-issue of the map. It carries exactly one category label, exactly one state label, and exactly one `wayfinder:<type>` label from the table below. The type sets the state a ticket starts with.
- Blocking follows [Blocking](issue-tracker.md#blocking). Publishing each blocker before the tickets it blocks, as that section says, takes the place of the skill's second wiring pass.
- Other sessions edit the same map and tickets. Read an issue again right before you edit its body, then edit it as [Edit an issue body](issue-tracker.md#edit-an-issue-body) says.

| Type label | State label |
| --- | --- |
| `wayfinder:research` | `ready-for-agent` |
| `wayfinder:prototype` | `ready-for-human` |
| `wayfinder:grilling` | `ready-for-human` |
| `wayfinder:task` | `ready-for-agent` when an agent can do it alone, otherwise `ready-for-human` |

A ticket's body follows this layout, in place of the skill's ticket body. The link under "Read first" leads a session that takes the ticket from the general frontier to this page.

```markdown
## Parent

- #<map number>

## Question

The decision or investigation this ticket resolves.

Read first:

- [docs/agents/wayfinding.md](https://github.com/Tsukidy/deployarr/blob/main/docs/agents/wayfinding.md)

## Blocked by

- #<blocking issue number>
```

## Chart a map

- Before you create the map or any ticket, show the owner the map body and the numbered list of tickets, with each ticket's type, state, and blockers. Create them only after the owner approves the list in the session, as [Write tickets](agent-brief.md#write-tickets) says.
- Create the map with the `wayfinder:map` label. Then create its tickets as sub-issues of the map, blockers first, as in [Create an issue](issue-tracker.md#create-an-issue).
- The tickets you create do not join your [work list](issue-tracker.md#work-list), as Work list says for every issue you file. They wait on the [frontier](issue-tracker.md#frontier) for a later session. Your report names them and tells the owner to start a new session for them.

## Work through a map

- A map's `ready-for-agent` tickets are on the general [frontier](issue-tracker.md#frontier) like any ticket. They have no epic, so they take issue number order there.
- The map's frontier is its open sub-issues that have a `## Blocked by` section, are unblocked, and are held by no session under [Claim](issue-tracker.md#claim), whatever their state label, in the map's sub-issue order. The rule in [Frontier](issue-tracker.md#frontier) for the `lab` label applies to it too. The session on the lab host takes only the tickets labeled `lab` from it, and every other session skips them. List the sub-issues with `issue_read`, `method: get_sub_issues`, and `perPage: 100`, on the map. If a page is full, read the next one. With `gh`, run `gh api repos/Tsukidy/deployarr/issues/<map>/sub_issues --paginate`.
- A session whose prompt names a map takes the first ticket on the map's frontier, unless the prompt names a ticket. It treats that ticket as an issue its prompt names, for [Take a ticket](issue-tracker.md#take-a-ticket) and for [Claim](issue-tracker.md#claim). So it keeps the ticket's state label, and it stops and tells the owner if it loses the claim. In Claim step 4 it skips only the `ready-for-agent` part of the label test. If the ticket gained or lost the `lab` label, it releases the ticket as that step says, then stops and tells the owner. A ticket that the prompt names directly skips the whole label test, as Claim says. The claim comments and the assignment in Claim take the place of the skill's "assign it first" step.
- A `needs-triage` ticket still needs the owner's direct approval, as [Take a ticket](issue-tracker.md#take-a-ticket) says. Naming the map is not direct approval of a ticket on it. A `needs-info` ticket needs the same approval, because the Close needs-info workflow swaps its label for `needs-triage` after your claim comment, as [Who applies each label](triage-labels.md#who-applies-each-label) says. Before you claim a `needs-triage` or `needs-info` ticket from the map's frontier, ask the owner in the session to approve it by number. Without that approval, stop and tell the owner.
- A session resolves at most one map ticket that is not a research ticket, and any number of research tickets, as the skill says. So a run over the frontier puts any number of research tickets on its [work list](issue-tracker.md#work-list), but at most one other map ticket, the first in issue number order. Its report names the other map tickets it left off and tells the owner to start a new session for them.

## Resolve a map ticket

These steps apply to every session that resolves a ticket on a map, including a session that took it from the general frontier without running `/wayfinder`.

1. Record the owner's answers as `Owner input:` comments on the ticket, as [Take a ticket](issue-tracker.md#take-a-ticket) says.
2. Post the answer as a resolution comment on the ticket. Link any asset, such as a prototype, a research page, or a pull request.
3. Make any change to the repository through a pull request from the branch that [Branches in a cloud session](issue-tracker.md#branches-in-a-cloud-session) gives you, in place of the skill's `research/<name>` branch.
   - A research ticket that reads a source writes its findings on that source's page under `docs/research/`, as [Rules for a research page](../research/README.md#rules-for-a-research-page) says. Its pull request leaves the pages under `docs/architecture/` alone and closes the ticket. The design changes that the page ends with follow in a separate pull request, for the map ticket that decides them or for a new ticket that [New map tickets](#new-map-tickets) adds.
   - Any other ticket whose decision changes the design or the plan updates the pages under `docs/architecture/` or `docs/roadmap.md` in its pull request, as [Leave the docs current](../../AGENTS.md#leave-the-docs-current) requires. An ADR, if the decision needs one, goes in the same pull request, as [Record a decision](domain.md#record-a-decision) says.
4. Close the ticket as completed. When the resolution goes through a pull request, the pull request closes it instead, with `Closes #<number>`.
5. Add one line for the ticket to the map's Decisions so far, as `- [<ticket title>](<ticket link>): <one-line gist of the answer>`. Keep the rest of the map body.

When the resolution goes through a pull request, do steps 2 and 5 when you mark the pull request ready for review.

## Rule a ticket out of scope

- To rule out the ticket you hold, comment why it sits past the destination. Then close it as not planned with `wontfix` and release your claim, as [Take a ticket](issue-tracker.md#take-a-ticket) does for a ticket that is not planned.
- To rule out another ticket on the map, ask the owner in the session. If the owner agrees, post that answer on the ticket as an `Owner input:` comment. Then claim the ticket as in [Claim](issue-tracker.md#claim), with its own branch name as [Branches in a cloud session](issue-tracker.md#branches-in-a-cloud-session) says, and treat it as an issue the owner approved in the session. Once you hold it, rule it out as the ticket you hold. If you cannot claim it, because another session holds it or a blocker is open, stop and tell the owner. A session that later takes a ticket with such an `Owner input:` comment rules it out as the ticket it holds. With no owner in the session, name the ticket in your resolution comment instead.
- Before you close a ticket to rule it out, find the open issues that list it under `## Blocked by`. Read the map's other open tickets. An issue outside the map can wait on a map ticket too, so also search as in [Tools](issue-tracker.md#tools), with `is:open` and the ticket's number in place of `<words>`. Read the `## Blocked by` section of each result. For a map ticket, these steps take the place of [Before a not-planned close](issue-tracker.md#before-a-not-planned-close).
- For each map ticket that lists it, remove that line in a body edit, and write `None (can start immediately).` if no line is left. Keep the line only when the owner agrees in the session that the waiting ticket should not happen either. Post that answer on the waiting ticket as an `Owner input:` comment, and name that ticket in your comment. Once you close the ticket you rule out, choose one of two paths for the waiting ticket. Claim the waiting ticket, and rule it out as the bullet above on ruling out another ticket says. Or leave the waiting ticket to the next session that takes it. That session rules it out as the ticket it holds, with the search for waiting issues, the blocker line rules, and the Out of scope line, in place of the not-planned close in [Take a ticket](issue-tracker.md#take-a-ticket). With no owner in the session, choose one of two paths. Remove the line, and name the waiting ticket in your comment. Or leave the ticket you rule out open, and get the owner's answer as [Take a ticket](issue-tracker.md#take-a-ticket) says for an owner who is not in the session.
- For an issue outside the map that lists it, ask the owner in the session whether to remove the line, keep it, or leave the ticket open. Post the answer on that issue as an `Owner input:` comment, then do what the owner said. With no owner in the session, do not close the ticket. Get the owner's answer as [Take a ticket](issue-tracker.md#take-a-ticket) says for an owner who is not in the session.
- Add one line for each ticket you rule out to the map's Out of scope section, with the gist, the reason, and a link to the ticket. It gets no line in Decisions so far.
- A ticket that a decision makes moot follows the same steps, without the line on the map. Its comment links the ticket whose decision makes it moot, in place of why it sits past the destination. This takes the place of the skill's delete.

## New map tickets

- New tickets, including fog that a resolution makes specifiable, follow [Chart a map](#chart-a-map). The owner approves the numbered list in the session before you create them.
- With no owner in the session, write the tickets you would add into the map's Not yet specified section instead, for the next session with the owner.
- When the owner is not in the session, a question for the owner can block the ticket you hold. That question is not a new map ticket. The two bullets above do not apply to it. Open it as [Take a ticket](issue-tracker.md#take-a-ticket) says. Make it a sub-issue of the epic for the milestone that the map's Notes name, as [Write tickets](agent-brief.md#write-tickets) says. When the map serves no milestone, the question has no parent.
