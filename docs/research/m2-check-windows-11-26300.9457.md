# The M2 check in Windows 11 26300.9457 on a copy of the M1 VM

This page records the lab run of the first bullet of the [M2 check](../roadmap.md#m2-server-core) for [#779](https://github.com/Tsukidy/deployarr/issues/779), on 2026-12-29. A lab session followed the how-to [Run the server on the lab host and point the M1 VM's agent at it](../lab/m1-m2-runs.md#run-the-server-on-the-lab-host-and-point-the-m1-vms-agent-at-it). `deployarr-server` ran on the lab host. The agent ran in a throwaway copy of the `uefi` VM that [#658 used](m1-check-windows-11-26300.9457.md).

Paths in code font that start with `runs/` are relative to `~/deployarr-lab` on the lab host. They are outside the repository. `runs/779/results.md` is the run's summary.

## Result

- The agent registered with the server, received the sample sequence `M1-THREE-RESTARTS`, and finished it through its three restarts. The server shows the deployment as `succeeded` (`runs/779/server/deployments.json`).
- The agent's log shows each of the 8 enabled steps once, in order. `runs/779/tools/check_log.py` printed `RESULT PASS` (`runs/779/run2/check.txt`). The check file holds its five lines.
- The web UI showed each step in the second that the server received its start, on pages that were open before the agent registered or from the moment its deployment appeared, with no reload. Six of the eight steps showed as the current step. Set the check file and the third restart took about 10 milliseconds each and never showed as the current step ([The UI during the run](#the-ui-during-the-run)).
- The sequence ran twice, and passed both times. Run 1 has no UI record after its third step, because the session's own watch script stopped ([The two runs](#the-two-runs)). Run 2 is the counted run.
- No step, agent, or server failure happened, so the run filed no issue.

## Setup

| Item | Value |
| --- | --- |
| Lab host | `ubuntu-deploy-test`, Ubuntu 26.04, Linux 7.0.0-48, one host boot for the whole run (`runs/779/run2/boot-id-end.txt`) |
| VM | `uefi`, with `LAB_DIR=/home/user/deployarr-lab/runs/779/lab-b` in run 2. Its disk is a qcow2 overlay on the M1 VM's `/home/user/deployarr-lab-m1/uefi/disk.qcow2`, with copies of `vars.fd` and `tpm/`. The SHA-256 of each file of the M1 VM is the same before and after the run (`runs/779/host/kept-compare-before-after.txt`). |
| Windows | Windows 11 Pro 26300.9457, with the time zone set to UTC |
| Network | The default lab network, uplink off, no PXE server. The VM had `10.41.0.176` from the lab's dnsmasq. |
| Browser | Headless Chromium 161.0.8219.4 through Playwright on the lab host, set to accept the server's certificate |
| Versions | `qemu-system-x86` 1:10.2.1+ds-1ubuntu3.3, `ovmf` 2025.11-3ubuntu7.3, `swtpm` 0.10.1+ds-1ubuntu3, `xorriso` 1.5.6, `gh` 2.46.0, `curl` 8.18.0 |

The builds come from Rust workflow run [`52394956417`](https://github.com/Tsukidy/deployarr/actions/runs/52394956417) for commit `73d33f3e721032e6bec151eafb8c18bd9a046415` on `main`. The sequence and its script come from a checkout of that commit (`runs/779/host/howto-build.txt`, `runs/779/host/howto-admin.txt`):

| File | Artifact ID | SHA-256 of the file |
| --- | --- | --- |
| `deployarr-server` | 18090224417 | `8c4e28e0464ffdd5cd312b0f2276382bdbcca5a673dfd0cef303484440dd6935` |
| `ui/deployarr_ui_bg.wasm` | 18092870605 | `1c2745680231e32718111fcacbadfbd94350dd67afd8586b0a8f1287fe7ddae5` |
| `deployarr-agent.exe` | 18093685076 | `8f7b11e690088c8aeef57febb6a4c63efa19bb9790ec887666206b294ce8ad1d`, and the same on the VM's disk |
| `tools/lab/m1/sequence.json` | | `537bd10aa2b169638a09bf957d2b4728200b81e5ff6e9ff34b678cefed7abdb2` |
| `tools/lab/m1/content/append.ps1` | | `9eeb0c2bcb9558b0427dc55336e1c3d110cc5079be8224a42c3bc3b2f36c0863` |

## The two runs

| | Run 1 | Run 2 |
| --- | --- | --- |
| Deployment | `e0dc03f4-d821-46ea-9499-7afb1256ca22` | `2b07d2c3-2d8f-45e2-a65a-75bed9159dc4` |
| VM copy | `lab-a` | `lab-b`, a new copy |
| Server | new data folder | the same server, still running, with run 1's deployment in its list |
| Agent log and check file | `RESULT PASS` | `RESULT PASS` |
| UI record | stops at 14:05:35, after the third step | whole |

Run 1's watch script expected a click on a deployment to stay in one browser document. The click loads the deployment's page as a new document, which dropped the script's observer, and the script stopped (`runs/779/fixes/01-ui-watch.txt`). The script then installed its observer in each document, and run 2 repeated the check.

## Timeline of run 2

Host times are UTC on the lab host. The VM's clock was less than 0.5 seconds behind the host before the install and almost 3 seconds behind after the third restart (`runs/779/run2/clock.txt`, `runs/779/run2/steps/03-ready.png`, `runs/779/run2/steps/11-after.png`). QEMU's `RTC_CHANGE` events show that the VM's hardware clock lost time at restarts. So the times of the agent's log are not host times.

| Host time | Event | Source |
| --- | --- | --- |
| 14:10:35 | Both UI pages open | `runs/779/run2/ui/nav.jsonl` |
| 14:10:39 | VM start | `runs/779/run2/qmp-events.log` |
| 14:12:36.848 | The new deployment shows in the UI | `runs/779/run2/live.txt` |
| 14:12:36.915 at the latest | The session sent Enter for `install --config` | `runs/779/run2/install-utc.txt` |
| 14:12:48, 14:13:30, 14:13:54 | The three guest resets | `runs/779/run2/qmp-events.log` |
| 14:14:26.532 | The UI shows `succeeded` | `runs/779/run2/live.txt` |
| 14:16:50 | Guest shutdown, typed by the session | `runs/779/run2/qmp-events.log` |

With `LAB_DISK_FIRST=1`, the sequence took 1 minute 50 seconds, against 14 minutes 8 seconds in the [M1 check](m1-check-windows-11-26300.9457.md#timeline), whose boots each tried the network first. `serial.log` shows Windows Boot Manager as the only boot entry of each of the four boots, with the media CD attached and no `bootindex` on it.

## The UI during the run

Two pages were open. The list page stayed on Deployments from before the registration to the end. The other page clicked the new deployment within 0.2 seconds of its first show, and stayed on the deployment's page to the end. Neither page was reloaded after that. Each page's `performance.timeOrigin` stayed the same. An observer in the page noted each change of its text with the browser's clock, which is the server's clock, and the session also read each page's text at least every 1.3 seconds.

`Received` is the server's `received_at` for the step's start and end events, in whole seconds. The last two columns are the first time that the deployment's page showed the start and the end under the step's name (`runs/779/run2/live.txt`). For less than 10 milliseconds before that, the UI showed the first two steps by their action and node ID, as [Deployments screen](../architecture/web-ui.md#deployments-screen) says it does while the sequence version loads:

| Step | Start received | End received | Page shows the start | Page shows the end |
| --- | --- | --- | --- | --- |
| Set the check file | 14:12:37 | 14:12:37 | 14:12:37.124 | 14:12:37.124 |
| Write 3 with cmd.exe | 14:12:37 | 14:12:37 | 14:12:37.071, on the list page | 14:12:37.124 |
| First restart: Restart step | 14:12:37 | 14:13:06 | 14:12:37.140 | 14:13:06.247 |
| Write 5 with PowerShell | 14:13:06 | 14:13:21 | 14:13:06.247 | 14:13:21.211 |
| Second restart: exit code 3010 | 14:13:21 | 14:13:21 | 14:13:21.211 | 14:13:21.336 |
| Write 7 with cmd.exe | 14:13:48 | 14:13:49 | 14:13:48.811 | 14:13:49.460 |
| Third restart: Restart step | 14:13:49 | 14:13:49 | 14:13:49.494 | 14:13:49.495 |
| Write 9 with PowerShell | 14:14:12 | 14:14:26 | 14:14:12.183 | 14:14:26.518 |

- Each step showed in the same second as the server received its start.
- Six steps showed as the deployment's current step, from their start event to their end event. Set the check file and the third restart took about 10 milliseconds each in the agent's log. Neither page showed them as the current step. The deployment's page opened after Set the check file had ended. It showed the third restart as not ended for 1 millisecond, probably after the step had ended in the VM (inferred).
- The first restart's end reached the server only after the restart, 29 seconds later. The UI showed that step as the current one during the restart. In run 1, the end arrived before the restart. [Agent](../architecture/agent.md#agent) says that the events of a run that restarts Windows wait in the queue file.
- During each restart, the UI kept the deployment at `running`. No `not heard from` showed.

![The list page while step 5 runs, after the first restart](captures/m2-check-windows-11-26300.9457-ui-step-5.png)

![The deployment's page while the last step runs](captures/m2-check-windows-11-26300.9457-ui-step-9.png)

![The deployment's page after the end](captures/m2-check-windows-11-26300.9457-ui-finished.png)

## The steps

Each row is a step of the how-to. "As written" means that the command and its stated outcome matched.

| Step | Result | Evidence |
| --- | --- | --- |
| Get the server build 1 to 3 | As written. `deployarr-server` arrives with its executable bit set. | `runs/779/host/howto-build.txt` |
| Download again | As written. With the old file there, `gh` 2.46.0 stopped with `file exists` and exit code 1. After the `rm -rf`, the three downloads passed. The config files and the data folder stayed. | `runs/779/host/howto-stop.txt` |
| Start the server 1 to 3 | As written. SIGINT stopped the server. A second start listed the two deployments. | `runs/779/host/howto-server.txt`, `runs/779/server/server.log`, `runs/779/host/howto-stop.txt` |
| Start the server 4, ufw | Not run. `sudo ufw status` said `inactive`. | `runs/779/host/howto-server.txt` |
| Save the sequence 1 to 3 | As written. A second add of the record got the `refused` answer. | `runs/779/host/howto-admin.txt` |
| Open the UI 1 | Changed. The headless browser accepted the certificate by a setting. One without the setting stopped with `ERR_CERT_AUTHORITY_INVALID`. At `10.41.0.1`, the UI answered 403. The SSH forward was not run. | `runs/779/host/howto-ui.txt` |
| Open the UI 2 | As written | `runs/779/host/howto-ui.txt`, `runs/779/run2/ui/` |
| Copy the agent 1, the ISO | As written | `runs/779/host/howto-admin.txt` |
| Copy the agent 2, the VM start | Changed. `LAB_DIR` was the copy's folder, with the transfer disk of [Attach the transfer disk](../lab/m1-m2-runs.md#attach-the-transfer-disk) and three `-qmp` sockets added. | `runs/779/run2/cmdline.txt` |
| Copy the agent 3, `xcopy` | As written, with `E:` for the CD, because the transfer disk took `D:` | `runs/779/run2/steps/02-volumes.png`, `runs/779/run2/steps/03-ready.png` |
| Register the agent 1, `remove` | As written, on a VM whose M1 run had finished. The older agent of #658 had left `C:\Deployarr` there with an empty `scripts` folder. The command printed `Removed the DeployarrAgent service and C:\Deployarr, where they were present.` | `runs/779/run1/steps/04-volumes.png`, `runs/779/run2/steps/03-ready.png` |
| Register the agent 2, `del` | As written. A second `del` in run 1 said that it could not find the file. | `runs/779/run1/steps/07-removed.png` |
| Register the agent 3, `install --config` | As written. The message stayed on the screen for less than a second before the first restart began. | ![The install command's message](captures/m2-check-windows-11-26300.9457-install.png) |

The run also carried its files out by [Carry files out of the M1 VM](../lab/m1-m2-runs.md#carry-files-out-of-the-m1-vm). `manage-bde -off` in the boot that copied the files gave `Fully Decrypted`, and the guide's two `7z` commands read the files on the host with no second boot (`runs/779/run2/steps/13-bde.png`, `runs/779/run2/howto-xfer-read.txt`). `certutil` in the VM gave the same SHA-256 for the log and the check file as the host's copies.

## After the run

- The `DeployarrAgent` service, the `C:\Deployarr` folder, and `HKLM\SOFTWARE\Deployarr` do not exist (`sc-query.txt`, `dir-deployarr.txt`, and `reg-deployarr.txt` in `runs/779/run2/xfer-out/files/`).
- The log's last lines are `Deployment 2b07d2c3-2d8f-45e2-a65a-75bed9159dc4 finished`, `Sent the deployment's events, its result, and this log to the server`, and `Deleted the DeployarrAgent service, if it was installed, and the Deployarr folder C:\Deployarr`.
- The log is `C:\Windows\Temp\Deployarr\deployarr-agent.log` in the VM, and `runs/779/run2/xfer-out/files/deployarr-agent.log` on the host. The agent appends to the file. So its first 6,820 bytes are the log of #658's run, with the same SHA-256. The bytes after them are [this run's log](captures/m2-check-windows-11-26300.9457-deployarr-agent-log.txt), 33 lines, all `type="1"`.
- The log that the server stored for the deployment has 13,415 bytes. It is the start of the VM's file, up to the `finished` line, so it holds the lines of #658's deployment too (`runs/779/server/uploaded-log.txt`).

## Not covered

- The second bullet of the M2 check, the same integration test on Linux and on Windows, which CI runs.
- A browser on another PC through the SSH forward, and a lab host with ufw on.
- `deployarr-agent remove` after a run that failed.
- The server on Windows or as a systemd service in the lab.
- A lost connection between the agent and the server, and a server restart during a deployment.

## What changes in deployarr

These changes go to `docs/architecture/` in a separate pull request.

- [Agent](../architecture/agent.md#agent) says that the CMTrace log goes to the server whole. The file also holds the lines of earlier deployments on the same Windows. The design should say so, or the agent should send only the lines of its own deployment. The owner decides.
- [Deployments screen](../architecture/web-ui.md#deployments-screen) should say what a restart looks like. The step that restarts Windows can show as the current step until the PC is back, because its end waits in the agent's queue file.
