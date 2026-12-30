# Plan

This page says where deployarr stands and which milestone is the current focus. [Roadmap](roadmap.md) says what each milestone builds and the check that ends it. Each milestone's epic holds its tickets, and a [full epic](agents/issue-tracker.md#when-an-epic-is-full) has a second epic under it.

## Where we are

| Milestone | State | Epic |
| --- | --- | --- |
| M0. Workspace and core model | Done. Every ticket is closed. | [#5](https://github.com/Tsukidy/deployarr/issues/5) |
| M1. Engine and agent in a running Windows | Done. Every ticket is closed. | [#6](https://github.com/Tsukidy/deployarr/issues/6) |
| M2. Server core | Done. Every ticket is closed. | [#7](https://github.com/Tsukidy/deployarr/issues/7) |
| M-A. Add-on host | Runs alongside M3 and M4. Its runtime spike, [#87](https://github.com/Tsukidy/deployarr/issues/87), is done, and `wit/` and the add-on host's runtime are on `main`. | [#81](https://github.com/Tsukidy/deployarr/issues/81) |
| M3. Bare-metal deployment from boot media | The current focus. | [#8](https://github.com/Tsukidy/deployarr/issues/8), and its second epic [#1364](https://github.com/Tsukidy/deployarr/issues/1364) |
| M4. PXE | Runs alongside M3. Its prototype is done, and the PXE services are being built. | [#9](https://github.com/Tsukidy/deployarr/issues/9) |
| M5 to M9 | Later, in roadmap order. | [#10](https://github.com/Tsukidy/deployarr/issues/10) to [#14](https://github.com/Tsukidy/deployarr/issues/14) |

## Current focus

The current focus is M3.

- Critical path: the tickets that lead to the lab run [#957](https://github.com/Tsukidy/deployarr/issues/957), which deploys Windows 11 from the boot ISO. M3's other lab runs wait on it.
- The [frontier](agents/issue-tracker.md#frontier) decides which tickets are free now.

## When the focus has no free ticket

In a session whose prompt names no label, when no ticket of the current focus is on your frontier and the next milestone has no tickets, a session with the owner present asks the owner whether to break the next milestone into tickets, before it takes other work.

## Move the focus

This section covers every milestone, both the current focus and one that finishes while another milestone is the focus. The tickets of a [second epic](agents/issue-tracker.md#when-an-epic-is-full) count as tickets of the milestone's epic here. A milestone is not done while either epic has an open ticket.

The pull request that closes the last open ticket of a milestone's epic first confirms that each bullet of the milestone's check in the roadmap maps to a ticket closed as completed, or to the ticket this pull request closes. If every bullet does, it marks the milestone done here. If one does not, the session tells the owner which bullet has no completed ticket.

The focus moves only when the milestone that is done is the focus. The pull request that marks it done also makes the next milestone in roadmap order that is not done the focus. A milestone that finishes while another one is the focus leaves [Current focus](#current-focus) as it is, and the focus later skips it. For example, when M5 finishes before M4, the focus stays on M4 and never goes to M5.

When the last open ticket of a milestone's epic closes with no pull request, such as a question that the owner answers, the next docs pull request that a ticket allows makes the same check and marks the milestone done. It also moves the focus if that milestone is the focus. If no open ticket allows it, the session that finds the milestone still unmarked files a ticket for this work.

The pull request that marks the milestone done also closes the milestone's epic, with its own `Closes #<number>` line. This holds for the pull request that closes the last open ticket and for the later docs pull request. Tickets of later milestones list the epic under `## Blocked by`, so they stay blocked until it closes.

While a bullet of the check has no completed ticket, the milestone is not done. The pull request then has no `Closes` line for the milestone's epic, and that epic stays open.

When the last open ticket was in a second epic, the pull request that closes the ticket and marks the milestone done closes both epics, each with its own line.
