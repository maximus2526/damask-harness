# Damask Harness

**English** · [Українська](README.uk.md)

**A coding agent that runs on your own computer.** Describe a task in plain words. Damask reads your project, runs commands, edits files and checks the result. With a local model there is no cloud and no subscription, and your code stays on your machine. Cloud APIs are optional: you add them yourself if you want them.

It works best with **[Damask Engine](https://github.com/maximus2526/Damask)**, an engine that runs Qwen4‑35B on an ordinary 12 GB graphics card at 134–159 tokens per second. Ollama, LM Studio, llama.cpp, vLLM, PolyStrata and any other OpenAI-compatible server work too.

[![30-second demo: install, complex-task settings, a real run](docs/damask-harness-30s.gif)](docs/damask-harness-30s.mp4)

*30-second demo on an RTX 5070 12 GB: installing models, setting up a complex task, and a real run (shown at 2× speed). [Watch as MP4](docs/damask-harness-30s.mp4).*

---

## Getting started (3 steps)

### 1. Run the app

Open `damask-harness.exe`. There is nothing to install: it is a single ~10 MB file. The interface is in English by default; Ukrainian is available in **Settings → Interface → Language**.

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
| `edit` | Replaces a fragment of a file, even when indentation differs |
| `multi_edit` | Applies several replacements to one file at once: all or nothing |
| `ls` | Lists a folder, optionally recursively |
| `grep` | Searches the code by pattern, by file extension or glob, case-insensitive if needed |
| `glob` | Finds files by name pattern (`*`, `?`, `**`) |
| `todo` | Keeps the task plan, shown in the Plan panel |
| `subagent` | Hands a read-only search of the code to a child agent with its own context and gets back only a short summary, so the main context stays small |
| `screenshot`, `show_image` | Takes a screenshot of the screen or a window, or shows a local image in the chat |
| `web_search` | Searches the web through DuckDuckGo and returns a few short results (off by default) |
| `fetch` | Downloads a web page as clean Markdown (off by default) |
| MCP | Any external tools via MCP servers, over stdio or Streamable HTTP. Connected once, kept alive between requests |

`bash` runs through `cmd` by default; the model can ask for PowerShell instead. The two web tools are turned on together in Settings.

Small local models often get tool calls wrong. Damask understands calls written as text (`<tool_call>`), broken JSON, and other tool and argument names (`read_file`, `file_path`, `old_string`…).

### Working on larger tasks

- **Plan first.** Turn on **⟳ Autonomous** (or Ctrl+Enter). Damask first writes a plan and does not touch any files. Review it, edit it, then click **▶ Run plan**. It then works on its own until every step is done and checked with a build and tests.
- **Flexible plan.** Steps can be added, edited (double-click), reordered and ticked off. The plan also works in a normal chat, without autonomous mode.
- **Timed mode.** After the plan is done, the agent keeps improving the result until the time you gave it runs out.
- **Taskbar notification.** If the window is in the background when a long job finishes, its taskbar button flashes.

### Orchestra: several agents on one task

Open it with `/orchestra` or from the command palette. It works in three steps:

1. **Team.** Pick an orchestrator model and workers. Each worker has a role (coder, researcher, verifier or reviewer) and can use its own server and model, local or cloud.
2. **Plan.** The orchestrator splits the goal into tasks that depend on each other.
3. **Run.** Tasks that don't depend on each other run in parallel, wave by wave. Each worker can get its own git worktree, so workers don't overwrite each other's files. A finished task can be verified automatically and retried if the check fails. At the end the orchestrator writes a summary.

### Safety and control

- **Rewind any change.** Hover your message and click ↶ (or type `/undo`). Files and the conversation return to the state before that message. A copy of every file is saved before the agent changes it. Changes made through `bash` can't be rewound.
- **Access mode.** 🔒 *Ask* asks for permission before every command or file change; ⚡ *Auto* works without stopping.
- **Stop at any moment** with the stop button or Esc.

### Chat

- **Message queue.** You can keep typing while the agent works. New messages appear in the chat and are sent together as soon as it is free.
- **Mention files with `@`.** Type `@` and pick a file: its content is added to the request.
- **Images.** Attach screenshots (📎, drag and drop, or paste with Ctrl+V) if the model supports vision.
- **Thinking level** (none, low, medium, high) for models that can reason, and a collapsible view of their reasoning.
- **Edit and regenerate.** Edit your message and send it again, or regenerate the last answer.
- **Sessions like in chat apps:** history grouped by day, auto-naming from the first request, search, rename, export to Markdown.
- **Search in the chat** with Ctrl+F.
- **Fork a session** with `/fork`: you get a copy of the conversation and can try another direction without losing the first one.
- **See what changed** with `/diff`: the project's git diff opens in a window.
- **Context inspector** (`/context`): shows what fills the context window: system prompt, project rules, tools, MCP tools, messages, tool outputs and images.

### Project context

- `AGENTS.md` or `CLAUDE.md` in the project root (build commands, rules) is read automatically.
- Skills: `.damask/skills/<name>/SKILL.md`.
- Custom commands: `.damask/commands/<name>.md` (or `%APPDATA%\Damask Harness\commands`) becomes `/<name>`. Arguments go into `$ARGUMENTS` and `$1…$9`.
- Hooks: `.damask/hooks.json` runs your own commands before or after a tool call (details below).
- Small context footprint. In v1.0 the first request (system prompt + tool definitions) was ~900 tokens, against ~1,300 for Pi and ~7,100 for OpenCode on the same task ([how it was measured](docs/CONTEXT.md)). Later versions added tools, so the number is now higher; it has not been measured again. The context inspector shows the current split. At 75% of the context window, old tool outputs are masked first; a summary is made only when needed.

### Hooks

```json
{
  "pre_tool":  [{ "tool": "bash",  "command": "python scripts/check_cmd.py" }],
  "post_tool": [{ "tool": "write", "command": "cargo fmt -- {path}" }]
}
```

- `tool` is a tool name, or `*` for every tool. `{tool}`, `{path}` and `{cwd}` are replaced with the tool name, the file the call is about, and the project folder.
- **`pre_tool`** runs just before the tool. If the command exits with an error, the tool call is blocked and the model sees the command's output.
- **`post_tool`** runs after a successful `write`, `edit`, `multi_edit` or `bash`. Its output is added to the tool result, so the model sees, for example, linter messages.
- A hook has 120 seconds; after that, or when you press Stop, it is killed.
- **You are asked before hooks run** in a project for the first time, even in Auto mode, and again whenever `hooks.json` changes. So a cloned repository can't run commands on your PC without you seeing them.
- Commands run through `cmd`. Use `{path}`, not `%DAMASK_PATH%`, and avoid `!` in the command.

### Models and your PC

- **Model manager:** installs Damask Engine and downloads the Qwen4 variants it supports, from the engine's own `models.json` list. Resumes after a dropped connection.
- **Context presets for Damask Engine:** 64k, 128k and 256k.
- **Cloud providers (optional):** presets for OpenCode Go, OpenRouter, OpenAI, DeepSeek, Google Gemini, Groq and xAI, next to the local ones. Add your API key in **Settings → Connection** and switch between providers in one click.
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
| Ctrl+F | search in the chat |
| Ctrl+V | paste an image from the clipboard |
| Ctrl+, | settings |

## Slash commands

| Command | What it does |
|---|---|
| `/undo` | rewind the last change |
| `/retry` | regenerate the last answer |
| `/compact` | compress the context now |
| `/context` | open the context inspector |
| `/orchestra` | open the multi-agent Orchestra |
| `/diff [file]` | show the project's git diff |
| `/fork` | copy the session into a new one |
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
With a local model, no: everything runs on your computer, and the internet is only needed to download models. Two things send data out, and both are off until you turn them on: a cloud provider (your requests, with the code the agent reads, go to that provider) and the web tools. `web_search` sends the search query to DuckDuckGo. `fetch` contacts the page's own site; when a public page comes back empty or blocked, its address is also sent to the `r.jina.ai` reader service. Addresses on your own machine or local network are never sent there.

**Where are settings and history stored?**
In `%APPDATA%\Damask Harness\`: `config.json` and `sessions\<id>.json`. Set `DAMASK_HOME` for a portable setup. Saving is atomic. A damaged file is never silently overwritten: a `*.bak-<time>` copy is kept and a warning is shown.

**Where are API keys stored?**
In `config.json` in the data folder, as plain text, without encryption. Session files and Markdown exports don't contain keys. Keep that in mind before you share or back up the folder.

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
| `src/orchestra.rs` | multi-agent Orchestra |
| `src/project.rs` | project context: rules, skills, commands, hooks |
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
