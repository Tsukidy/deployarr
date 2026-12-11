# Plan

This page says where deployarr stands and which work comes next. [Roadmap](roadmap.md) says what each milestone builds and the check that ends it. Each milestone's epic holds its tickets.

## Where we are

| Milestone | State | Epic |
| --- | --- | --- |
| M0. Workspace and core model | Every ticket is closed, and CI passes on Linux and Windows. The epic is still open. | [#5](https://github.com/Tsukidy/deployarr/issues/5) |
| M1. Engine and agent in a running Windows | The current focus. Its tickets are published. | [#6](https://github.com/Tsukidy/deployarr/issues/6) |
| M4. PXE | Its prototype and lab runs go on beside M1, as the roadmap's M1 section says. | [#9](https://github.com/Tsukidy/deployarr/issues/9) |
| M2. Server core | Next. It has no tickets yet. | [#7](https://github.com/Tsukidy/deployarr/issues/7) |
| M-A. Add-on host | Starts when M2 passes. Its runtime spike, [#87](https://github.com/Tsukidy/deployarr/issues/87), is ready now. | [#81](https://github.com/Tsukidy/deployarr/issues/81) |
| M3. Bare-metal deployment from boot media | Starts when M2 passes. | [#8](https://github.com/Tsukidy/deployarr/issues/8) |
| M5 to M9 | Later, in roadmap order. | [#10](https://github.com/Tsukidy/deployarr/issues/10) to [#14](https://github.com/Tsukidy/deployarr/issues/14) |

## Current focus: M1

M1 is done when its check in the roadmap passes. Every ticket of the M1 epic serves that check.

- Critical path: [#648](https://github.com/Tsukidy/deployarr/issues/648), then [#650](https://github.com/Tsukidy/deployarr/issues/650), [#656](https://github.com/Tsukidy/deployarr/issues/656), [#657](https://github.com/Tsukidy/deployarr/issues/657), and the lab run [#658](https://github.com/Tsukidy/deployarr/issues/658).
- The lab run also waits on [#654](https://github.com/Tsukidy/deployarr/issues/654), and on the lab tickets [#633](https://github.com/Tsukidy/deployarr/issues/633) and [#634](https://github.com/Tsukidy/deployarr/issues/634).
- Ready to start: [#648](https://github.com/Tsukidy/deployarr/issues/648), [#649](https://github.com/Tsukidy/deployarr/issues/649), [#634](https://github.com/Tsukidy/deployarr/issues/634), and on the lab host [#633](https://github.com/Tsukidy/deployarr/issues/633).

## Order of work

A session takes the first free ticket on the [frontier](agents/issue-tracker.md#frontier) in this order:

1. The current focus, the M1 epic.
2. The docs organization tickets, [#659](https://github.com/Tsukidy/deployarr/issues/659) to [#663](https://github.com/Tsukidy/deployarr/issues/663). They let a manager agent give each subagent only the doc sections its work needs.
3. The work beside the focus: the M4 epic, and the M-A runtime spike [#87](https://github.com/Tsukidy/deployarr/issues/87).
4. Every other epic, in roadmap order, and then tickets with no epic, in issue number order.

## When the focus runs out of tickets

- When every open ticket of the focus is held or blocked, and the next milestone has no tickets, a session with the owner present offers to break the next milestone into tickets, as [Write tickets](agents/agent-brief.md#write-tickets) says. The next milestone is M2.
- A session with no owner present says so in its final report.

## Keep this page current

- The session that publishes a milestone's tickets adds that milestone's critical path here.
- The pull request that passes a milestone's check marks the milestone done here, and makes the next milestone in roadmap order the focus.
- Any other change to the order of work needs the owner's approval in the session.
