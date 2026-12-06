# Damask Harness

**English** · [Українська](README.uk.md)

**A coding agent that runs entirely on your own computer.** Describe a task in plain words. Damask reads your project, runs commands, edits files and checks the result. No cloud, no subscription, and your code never leaves your machine: the model runs locally.

It works best with **[Damask Engine](https://github.com/maximus2526/Damask)**, an engine that runs Qwen4‑35B on an ordinary 12 GB graphics card at 134–159 tokens per second. Ollama, LM Studio, llama.cpp, vLLM, PolyStrata and any other OpenAI-compatible server work too.

[![30-second demo: install, complex-task settings, a real run](docs/damask-harness-30s.gif)](docs/damask-harness-30s.mp4)

*30-second demo on an RTX 5070 12 GB: installing models, setting up a complex task, and a real run (shown at 2× speed). [Watch as MP4](docs/damask-harness-30s.mp4).*

---

## Getting started (3 steps)

### 1. Run the app

Open `damask-harness.exe`. There is nothing to install: it is a single ~7 MB file. The interface is in English by default; Ukrainian is available in **Settings → Interface → Language**.

### 2. Get a model

Two ways:

- **Easiest: Damask Engine.** Open **⬇ Models**: there is a button on the empty screen, in the System panel, or press Ctrl+K. Click "Install Damask Engine", then "Download" next to the recommended model. A dropped connection is fine: the download resumes where it stopped.
- **Already have Ollama or LM Studio?** Just start it. Damask finds the server and connects by itself.

![Model manager](docs/screenshot-models.png)

Models you already have are greyed out and get a "Delete" button. An uncensored variant is available too.

### 3. Give it a task

Pick the project folder (📁 under the input box) and say what to do. For example:

> Run the tests and fix the ones that fail

Damask shows which files it read and what it changed. Under every answer you see the model speed: decode and prefill in tokens per second.

![Working in chat](docs/screenshot-chat.png)

---

## What it can do

### Agent tools

| Tool | What it does |
|---|---|
| `bash` | Runs any command in the project folder (build, tests, git, scripts). Has a timeout and can be stopped at any moment |
| `read` | Reads a file, or a range of lines in a large one |
| `write` | Creates or overwrites a file |
| `edit` | Replaces a fragment of a file, even when indentation differs. `edits=[…]` applies several changes at once: all or nothing |
| `ls` | Lists a folder, optionally recursively |
| `grep` | Searches the code by pattern, by file extension, case-insensitive if needed |
| `todo` | Keeps the task plan, shown in the Plan panel |
| `fetch` | Downloads a web page (off by default, turn it on in Settings) |
| MCP | Any external tools via MCP servers (stdio). Connected once, kept alive between requests |

Small local models often get tool calls wrong. Damask understands calls written as text (`<tool_call>`), broken JSON, and other tool and argument names (`read_file`, `file_path`, `old_string`…).

### Working on larger tasks

- **Plan first.** Turn on **⟳ Autonomous** (or Ctrl+Enter). Damask first writes a plan and does not touch any files. Review it, edit it, then click **▶ Run plan**. It then works on its own until every step is done and checked with a build and tests.
- **Flexible plan.** Steps can be added, edited (double-click), reordered and ticked off. The plan also works in a normal chat, without autonomous mode.
- **Timed mode.** After the plan is done, the agent keeps improving the result until the time you gave it runs out.
- **Taskbar notification.** If the window is in the background when a long job finishes, its taskbar button flashes.

### Safety and control

- **Rewind any change.** Hover your message and click ↶ (or type `/undo`). Files and the conversation return to the state before that message. A copy of every file is saved before the agent changes it. Changes made through `bash` can't be rewound.
- **Access mode.** 🔒 *Ask* asks for permission before every command or file change; ⚡ *Auto* works without stopping.
- **Stop at any moment** with the stop button or Esc.

### Chat

- **Message queue.** You can keep typing while the agent works. New messages appear in the chat and are sent together as soon as it is free.
- **Mention files with `@`.** Type `@` and pick a file: its content is added to the request.
- **Images.** Attach screenshots (📎 or drag and drop) if the model supports vision.
- **Thinking level** (none, low, medium, high) for models that can reason, and a collapsible view of their reasoning.
- **Edit and regenerate.** Edit your message and send it again, or regenerate the last answer.
- **Sessions like in chat apps:** history grouped by day, auto-naming from the first request, search, rename, export to Markdown.

### Project context

- `AGENTS.md` or `CLAUDE.md` in the project root (build commands, rules) is read automatically.
- Skills: `.damask/skills/<name>/SKILL.md`.
- Custom commands: `.damask/commands/<name>.md` (or `%APPDATA%\Damask Harness\commands`) becomes `/<name>`. Arguments go into `$ARGUMENTS` and `$1…$9`.
- Small context footprint: a ~900-token first request (system prompt + tool definitions), against ~1,300 for Pi and ~7,100 for OpenCode on the same task ([how it was measured](docs/CONTEXT.md)). At 75% of the context window, old tool outputs are masked first; a summary is made only when needed.

### Models and your PC

- **Model manager:** installs Damask Engine and downloads the Qwen4 variants it supports, from the engine's own `models.json` list. Resumes after a dropped connection.
- **Auto-connect:** finds local servers on the usual ports at startup. Switching server or model is one click on the status button in the top bar.
- **Monitoring:** CPU, RAM, GPU, VRAM and disk through NVML, without extra processes. Start and stop local models with your own scripts. Damask won't start a model when the GPU is busy.
- **Shared port:** if two engines are set to the same port, only the one that actually listens on it shows as online.
- **Lightweight:** ~120 MB of RAM and 0% CPU when idle.

### The mascot

An anvil with lively eyes. It follows your cursor, blinks now and then, and its face shows what the agent is doing: thinking, reading, writing, running a command, waiting for permission, happy or upset after an error.

![Mascot moods](docs/mascot-moods.png)

---

## Keyboard shortcuts

| Keys | Action |
|---|---|
| Enter / Shift+Enter | send / new line |
| Ctrl+Enter | autonomous mode (plan → run) |
| ↑ | repeat the last request |
| Esc | close a window or stop the agent |
| Ctrl+K | command palette |
| Ctrl+T | new session |
| Ctrl+, | settings |

## Slash commands

| Command | What it does |
|---|---|
| `/undo` | rewind the last change |
| `/retry` | regenerate the last answer |
| `/compact` | compress the context now |
| `/clear` | clear the session history |
| `/model <name>` | switch the model |
| `/think none\|low\|medium\|high` | thinking level |
| `/cwd` | pick the project folder |
| `/export` | save the session as Markdown |
| `/complex <task>` | a large task: plan, then run |
| `/help` | list of commands |

---

## FAQ

**What hardware do I need?**
Damask Engine needs an NVIDIA card with 12 GB of VRAM and 24–32 GB of RAM. Smaller models through Ollama or LM Studio also run on weaker PCs.

**Does my code go anywhere?**
No. Everything runs on your computer. The internet is only needed to download models, and for `fetch` if you turn it on.

**Where are settings and history stored?**
In `%APPDATA%\Damask Harness\`: `config.json` and `sessions\<id>.json`. Set `DAMASK_HOME` for a portable setup. Saving is atomic. A damaged file is never silently overwritten: a `*.bak-<time>` copy is kept and a warning is shown.

**How do I give the agent project rules?**
Put an `AGENTS.md` (or `CLAUDE.md`) file with build commands and rules in the project root. Damask reads it automatically.

---

## For developers

Build (requires Rust):

```powershell
cargo build --release
```

```powershell
cargo test
```

Code layout:

| File | What it does |
|---|---|
| `src/agent.rs` | agent loop, plan, context compression |
| `src/openai.rs` | streaming model responses |
| `src/tools.rs`, `src/mcp.rs` | agent tools and MCP |
| `src/models.rs` | model manager and downloads |
| `src/discover.rs`, `src/backends.rs` | finding and controlling servers |
| `src/sysmon.rs` | PC monitoring |
| `src/i18n.rs` | interface language (English / Ukrainian) |
| `src/gui/` | interface (egui) |

The list of models supported by the engine comes from [`models.json` in Damask Engine](https://github.com/maximus2526/Damask/blob/main/models.json). A copy lives in `assets/damask-models.json`.

Environment variables for UI tests:

- `MK_OPEN=settings[:N]|connect|system|palette|complex|auto`;
- `MK_SEND=<text>`, where `|||` separates several messages;
- `MK_MODELS=1` opens the model manager;
- `MK_AUTOEXEC=1` runs the plan right after planning.

## License

[MIT](LICENSE).
