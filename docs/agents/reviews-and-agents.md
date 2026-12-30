# Reviews and agents

This page holds the rules for how a session runs pull request reviews, subagents, and workflow agents. [Branches and pull requests](../../AGENTS.md#branches-and-pull-requests) links it.

## Cargo builds by agents that run at once

A session never lets two agents that run at the same time share one cargo target folder, through one checkout or through one `CARGO_TARGET_DIR`. Neither `.cargo/config.toml` nor the `env` environment sets a target folder, so cargo builds into the `target` folder of the checkout it runs in. A shared folder lets one agent's test run pick up another agent's build, so local test results stop being reliable.

Two worktrees or checkouts never share one cargo target folder either, also when one agent uses them one after the other. Cargo can take the first worktree's build as current for the second. A check in the second worktree then passes on the first one's code, and gives no sign of it ([the test on #1335](https://github.com/Tsukidy/deployarr/issues/1335#issuecomment-8190094315)). Plain commands such as `cargo check`, `cargo clippy`, and `cargo test` can do this. So can `cargo xtask`, because `xtask` takes the repository's path from the worktree that it was built in.

- Each subagent or workflow agent that runs `cargo` while another agent may run it too sets its own `CARGO_TARGET_DIR` before its first `cargo` command. A folder in the session scratchpad, such as `cargo-target-issue-361` for the agent that works issue #361, is an example.
- An agent that works in more than one worktree sets a `CARGO_TARGET_DIR` for each one, before its first `cargo` command there. When no other agent uses that worktree, it can leave the variable unset instead, and cargo then builds into the worktree's own `target` folder. An agent that still has the first worktree's folder in the variable changes or unsets it.
- The session that starts such an agent names that folder in the agent's prompt, because the agent does not read this page. When it gives the agent more than one worktree, it names a folder for each.

## Pull request reviews

These rules hold at every effort level, and with ultracode on.

- Each pull request gets one review round, sized to the diff. A diff of a few lines gets a small review. A larger or riskier diff gets a deeper review.
- The round ends when each of its findings is applied or rejected. Do not start another round to look for new findings.
- A finding gets a second check, such as a skeptic who tries to refute it, only when it changes a decision, a claim, or code.
- Wording fixes go in without another review round.
- When an owner answer changes the diff after the round, only the changed lines get one more review, sized to that change.

This round is the review that [Branches and pull requests](../../AGENTS.md#branches-and-pull-requests) asks you to run before you mark the pull request ready and merge it, as [Merge a pull request](issue-tracker.md#merge-a-pull-request) says. A deeper review uses a few deep agents, not many shallow ones, as `CLAUDE.md` prefers.

### Examples

| Diff | Review |
| --- | --- |
| A few lines that add one rule to a page in `docs/agents/` | One reviewer reads the diff against the ticket's acceptance criteria and checks that no other rule contradicts it. |
| An owner answer that rewrites one sentence after the round | One reviewer reads that sentence against the answer. |
| A research page with many new claims and citations | A few reviewers split the claims, and each opens the citations it checks. A skeptic checks each finding that changes a claim. |

## Work that agents find

A subagent or a workflow agent returns the work it finds outside its task to the session that started it, unless its prompt tells it to file that work itself. The session files each item that still holds on the latest `main`, that no open issue tracks, and that `.out-of-scope/` does not reject, as [Write tickets](agent-brief.md#write-tickets) says, before its final report. An item it files as a `needs-triage` issue needs no go-ahead from the owner. A new ticket on a wayfinder map and a question that blocks the session's own ticket follow Write tickets too, with the owner's approval where that section asks for it. The session tells each agent in its prompt to return such work, because the agent does not read this page.

## GitHub work in a cloud session

When a cloud session gives work on issues or pull requests to a subagent or a workflow agent, it says in that agent's prompt to:

- load the `mcp__github__*` tools it needs with ToolSearch, and use them for issues and pull requests;
- use `gh` only for REST search, as [Tools](issue-tracker.md#tools) on the issue tracker page shows, unless those tools fail to load or connect. Then it uses REST `gh api` for every operation, as [REST fallback](issue-tracker.md#rest-fallback) shows.

The agent's Bash tool description points it to `gh` for GitHub work, and its `mcp__github__*` tools start unloaded. Without these two lines, the agent reaches for `gh` first.

This rule is for cloud sessions only. A local session and its agents can use `gh`, as [Tools](issue-tracker.md#tools) says.

## Prompt checklist

A manager agent follows this checklist to write the prompt of each subagent or workflow agent it starts. Each item links the rule it comes from.

- The ticket's number and body, and its agent brief comment if it has one. See [Take a ticket](issue-tracker.md#take-a-ticket) and [Agent brief](agent-brief.md#agent-brief).
- The read-first sections, as `python3 tools/doc_section.py` commands or as the text they print, never as whole files. See [Ticket layout](agent-brief.md#ticket-layout) and the [context map](context-map.md#context-map).
- The row of the [context map](context-map.md#context-map) for the work.
- The agent's own cargo target folder, when it runs `cargo` while another agent may, and one folder for each worktree, when it gets more than one. See [Cargo builds by agents that run at once](#cargo-builds-by-agents-that-run-at-once).
- In a cloud session, the GitHub tool lines, when the agent works on issues or pull requests. See [GitHub work in a cloud session](#github-work-in-a-cloud-session).
- The line that tells the agent to return the work it finds outside its task, or to file it itself. See [Work that agents find](#work-that-agents-find).
- Input the owner gave for the ticket, and a branch the owner names as gone. See [Take a ticket](issue-tracker.md#take-a-ticket) and [Stale claims](issue-tracker.md#stale-claims).
- For an agent that picks its own ticket, a label or a wayfinder map that limits the pick. See [Frontier](issue-tracker.md#frontier) and [Work through a map](wayfinding.md#work-through-a-map).
