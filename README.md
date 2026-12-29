<p align="center"><img src="docs/hero.png" alt="AskTap: your agents are stuck waiting on you. Unblock them all from one screen." width="100%"></p>

# AskTap

**Run many projects at once, in many AIs, and see in one place which agent needs you.**

## The problem

You are building six things at once. Two run in Claude Code on this Mac, one in Codex, one in a background session on another machine, two in the cloud. Each one stops now and then to ask you something, and you are in another window. So you Alt-Tab through terminals and browser tabs to find out which one is waiting, and what it asked. The more projects you run, the more of their time goes to waiting for you.

## What AskTap does

- Every question, permission prompt and finished run from your agents lands on one page: **the desk**.
- You answer there. The answer goes back into the same session as your next message, and the agent gets back to work.
- The open-source version runs on your own computer, for Claude Code and Codex. No account, no cloud, no tracking.
- The hosted version (paid, in development, not available yet) adds one board for Claude Code and Codex across your computers and your phone, with search and take over and hand back. Cloud sessions, other AIs and one message to a group of agents are planned, not built.

## Five quests

Each clip shows one job AskTap does. The badge says what you can use today.

| | Quest | Where |
|---|---|---|
| 1 | **Every project, one board.** Columns for what needs you, filters for project, agent and computer. | Hosted, in development |
| 2 | **Unblock an agent.** Answer on the desk; the agent carries on in the same session. | **Open source, today** |
| 3 | **One command, many agents.** Tell all of them, or a group, in one message. | Hosted, coming |
| 4 | **Find it, open it.** Search every card, see where the work lives, copy the command that opens it. | Hosted, in development |
| 5 | **Take over, hand back.** Pause an agent that keeps asking, fix it yourself, let it carry on. | Hosted, in development |

<a href="docs/quests/quest1.mp4?raw=true"><img src="docs/quests/quest1.gif" alt="Quest 1: the hosted board with columns Needs your hands, Decide, Needs me and Waiting, and filters for project, agent and computer" width="100%"></a>

<a href="docs/quests/quest2.mp4?raw=true"><img src="docs/quests/quest2.gif" alt="Quest 2: on the open-source desk, answer Claude Code's migration question and see its reply" width="100%"></a>

<a href="docs/quests/quest3.mp4?raw=true"><img src="docs/quests/quest3.gif" alt="Quest 3: pick the payments group, type one message and send it to three sessions; two delivered, one goes out when it is free" width="100%"></a>

<a href="docs/quests/quest4.mp4?raw=true"><img src="docs/quests/quest4.gif" alt="Quest 4: search the board for orders, then open a card that keeps coming back and copy claude attach to reach its session" width="100%"></a>

<a href="docs/quests/quest5.mp4?raw=true"><img src="docs/quests/quest5.gif" alt="Quest 5: the Needs your hands sheet with Take over and I fixed it, carry on" width="100%"></a>

<sub>Quest 2 is a real run of this version. Quests 1, 4 and 5 are real screens of the hosted version, which is in development and not available yet, with example data. Quest 3 is a design; it isn't built yet.</sub>

## Watch: install, connect, run, decide in 35 seconds

<a href="docs/asktap-demo.mp4?raw=true"><img src="docs/asktap-demo.gif" alt="Install AskTap, connect Claude Code and Codex, start three agents in three projects, see their three pending decisions on the desk, answer one and watch Claude Code carry on, shown as a five-level game" width="100%"></a>

<sub>Recorded on 24 Dec 2026 with this version: real Claude Code and Codex sessions in three small test projects and real desk screens. Terminal lines are shortened from the real runs, and the agent commands are shown as you would type them. Click it for the version with sound.</sub>

## Set up and play in five levels

<img src="docs/levels.png" alt="Level 1 Install, Level 2 Connect, Level 3 Run agents, Level 4 See decisions, Level 5 Decide" width="100%">

### Level 1 · Install

```sh
curl -fsSL https://raw.githubusercontent.com/Essentialisms/asktap/main/install.sh | sh
```

One small program in `~/.local/bin`. It changes nothing else.

### Level 2 · Connect

```sh
asktap
```

A page opens in your browser. It lists the Claude Code and Codex it found and every file it will change. Press **Connect** and your desk opens. Nothing changes before you press it.

Prefer the terminal? `asktap connect` asks the same thing there. After setup, `asktap` alone opens your desk.

### Level 3 · Run agents

```sh
claude --bg "Add a status column migration to orders"
codex exec "Sharpen the landing-page hero"
```

Start work in as many projects as you like, the way you already do. Sessions that were already open show up after you send them a message.

### Level 4 · See decisions

```sh
asktap open
```

Every question and permission request from every agent lands on one page, with the project it came from. Questions and permission requests come before finished runs, and the one that has waited longest is on top.

### Level 5 · Decide

Press **Answer**, write your decision, press **Send**. It goes into the same session as your next message, and the agent picks up where it stopped. No agents running yet? Try `asktap ask "Does this work?"` in another terminal.

## What it changes

| Where | What |
| --- | --- |
| `~/.claude/settings.json` | Adds 5 hooks: `Notification`, `Stop`, `UserPromptSubmit`, and `PreToolUse` and `PostToolUse` for questions only. Your own hooks stay. |
| `~/.codex/config.toml` | Sets `notify`. If you had a command there, it still runs. |
| `~/.asktap` | The program, its data, and a backup of the files above. |
| Login item | Starts the desk at login: a LaunchAgent on macOS, a systemd user service on Linux. Skip it with `--no-login-item`. |

An agent that isn't installed is skipped.

## Undo

```sh
asktap disconnect
```

Every file goes back, byte for byte. If you edited a file in the meantime, only AskTap's lines come out and your edits stay. `~/.asktap` and the login item are removed. To remove the program too: `rm ~/.local/bin/asktap`.

## How it behaves

- **It never slows your agent.** A hook writes one small file and exits, in milliseconds. If AskTap is stopped, broken or deleted, hooks still exit 0 and never get in the way.
- **The suggested answers come from the session that asks.** With each message you send, the `UserPromptSubmit` hook adds a short note for Claude Code: when it needs you, it ends with a line like `Answers: Ship it today (Recommended) | Wait for Monday`. AskTap shows those with the question. Without that line it suggests nothing, and you can always write your own.
- **An answer can't grant anything.** It is text, sent as your next message. The agent keeps its own permission rules, and AskTap can't approve a permission prompt.
- **An answer arrives once, or you hear why not.** It is on disk before the page says "saved". It waits while the agent is busy, retries after errors, and survives a restart or a crash.
- **An answer never lands on the wrong question.** If the agent asked something new while you were typing, nothing is sent and you see the new question.

## Which sessions can be answered

| Session | Question shows up | Answer from AskTap |
| --- | --- | --- |
| Claude Code in the background (`claude --bg`) | Yes | Yes |
| Claude Code, terminal closed | Yes | Yes, it resumes in the background |
| Claude Code, open in a terminal | Yes | Waits. Answer in the terminal, or close it and the answer goes through |
| Codex | Yes, each finished turn | Experimental, through `codex exec resume` |
| Any agent with MCP | When it calls `ask_human` | Yes |
| Scripts and CI | When they call the webhook | Yes |

Runs with `claude -p` are left alone. Set `ASKTAP_OFF=1` to keep any other session off your desk.

## Other agents: MCP

`asktap mcp` is an MCP server with one main tool, `ask_human`. In Claude Code:

```sh
claude mcp add asktap -- asktap mcp
```

In other tools, add a stdio server with the command `asktap` and the argument `mcp`.

## Scripts: the webhook

```sh
KEY=$(cat ~/.asktap/token)
ID=$(curl -s http://127.0.0.1:4747/api/asks -H "Authorization: Bearer $KEY" \
  -H 'Content-Type: application/json' \
  -d '{"text": "Deploy build 42?", "from": "CI", "choices": ["Deploy it", "Not today"]}' | sed 's/.*"id":"\([^"]*\)".*/\1/')
curl -s "http://127.0.0.1:4747/api/asks/$ID?wait=50" -H "Authorization: Bearer $KEY"
```

The second call returns as soon as you answer, or after 50 seconds. Repeat it until `state` is no longer `open`.

## On your phone

The desk only answers on your own machine at first. To open it from a phone on the same network:

```sh
asktap connect --listen 0.0.0.0
asktap link
```

The connection is plain HTTP, so do this on a network you trust, or over a private one such as Tailscale. The link works once.

## If asktap won't run

**"asktap" can't be opened, or Apple could not verify it.** You downloaded the file from the Releases page in a browser, so macOS holds it back until you approve it. The install line above doesn't have this problem, so the easiest fix is to run that instead. To keep the file you downloaded, run this in Terminal, in the folder where `asktap` is:

```sh
xattr -d com.apple.quarantine ./asktap
codesign --force --sign - ./asktap
./asktap version
```

Or try to run it once, then open System Settings › Privacy & Security, scroll down to the message about asktap, and click **Open Anyway**.

**`asktap: command not found`.** The program is in `~/.local/bin`, which isn't on your PATH yet. Add it, then open a new terminal window:

```sh
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc
```

Or run it with its full path: `~/.local/bin/asktap connect`.

## When something is off

`asktap status` shows what is connected. The log is `~/.asktap/asktap.log`. To report a security problem, see [SECURITY.md](SECURITY.md).

## Build it yourself

```sh
cargo build --release
cargo test
```

It needs Rust 1.88 or newer. macOS and Linux only for now.

## Licence

The connector and hooks are MIT. The desk is AGPL-3.0. See [LICENSE.md](LICENSE.md).
