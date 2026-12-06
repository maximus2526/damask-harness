# How much context does each agent spend before your task starts?

On a 12 GB card every token of context costs prefill time and KV cache. A coding agent adds its own fixed overhead to every request: its system prompt and the definitions of its tools. This page measures that overhead for Damask Harness, Pi and OpenCode on the same task, and shows how to repeat the measurement.

## Result

Measured on 2026-12-06 on Windows 11. Each agent got the same three-file project ([bench/context/sample-project](../bench/context/sample-project)) and the same task: *"List the files in this project and tell me what it does."* The numbers are the first request each agent sent to the model.

| Agent | System prompt | Tool definitions | Task | **Total** | Tools sent |
|---|---|---|---|---|---|
| **Damask Harness 1.0.0** | 208 | 681 | 13 | **902** | 7: bash, read, write, edit, ls, grep, todo |
| Pi 1.6.1 | 586 | 714 | 13 | **1,313** | 4: read, bash, edit, write |
| OpenCode 1.19.6 | 2,035 | 5,028 | 14 | **7,077** | 10: bash, edit, glob, grep, read, skill, task, todowrite, webfetch, write |

Tokens are counted with `tiktoken` `o200k_base`, a stand-in for the Qwen tokenizer. Absolute numbers for Qwen can differ by roughly 10–15%; the ratios between agents stay the same.

In short: Damask Harness sends about 30% less than Pi and about 8× less than OpenCode before any work begins.

## What this does and doesn't measure

- **It measures the fixed part** that is sent again with every request of a task: system prompt plus tool definitions.
- **It does not measure a whole task.** In long tasks most of the context is tool output (file contents, command output). Each agent trims and compacts that differently, and this test does not compare it.
- **Out-of-the-box settings.** Pi and OpenCode ran with empty, temporary configuration: no extensions, no user skills, no MCP servers. Your own setup can be larger. For example, OpenCode also loads skills from `~/.claude/skills` by default, and on the machine used here that added about 36,000 characters, for ~16,300 tokens in total.
- **OpenCode makes one more request** per new session to generate a title (~500 tokens). It has no tools and is not counted in the table.
- **No project instructions.** The sample project has no `AGENTS.md` / `CLAUDE.md`. All three agents add such files to the prompt when they exist.

## Repeat it

You need Python 3 with `tiktoken` (`pip install tiktoken`). Everything runs locally; no model is needed. The log server answers every request with a short text and no tool calls, so each agent stops after its first turn.

**1. Start one log server per agent**, each writing to its own folder:

```powershell
cd bench\context
```

```powershell
Start-Process python -ArgumentList 'logserver.py 1301 log_damask'; Start-Process python -ArgumentList 'logserver.py 1302 log_pi'; Start-Process python -ArgumentList 'logserver.py 1303 log_opencode'
```

**2. Damask Harness.** Use a separate data folder so your own settings are not touched. Start the app once with `DAMASK_HOME` set to an empty folder, close it, and edit `config.json` in that folder:

- `api.base_url`: `http://127.0.0.1:1301/v1`;
- `ui.auto_connect`: `false`;
- `sessions[0].cwd`: the full path of `bench\context\sample-project`.

Then start it again with the same `DAMASK_HOME` and send the task.

**3. Pi.** Make an empty folder for its settings with this `models.json`:

```json
{
  "providers": {
    "bench": {
      "baseUrl": "http://127.0.0.1:1302/v1",
      "api": "openai-completions",
      "apiKey": "x",
      "models": [
        {"id": "qwen4-35b", "name": "bench", "contextWindow": 32768, "maxTokens": 4096, "reasoning": false, "input": ["text"]}
      ]
    }
  }
}
```

Then, from `sample-project`:

```powershell
$env:PI_CODING_AGENT_DIR = "<that folder>"; $env:PI_OFFLINE = "1"; pi -p --no-session --model bench/qwen4-35b "List the files in this project and tell me what it does."
```

**4. OpenCode.** Point every config and data folder at an empty temporary folder, turn off loading of Claude Code files and external skills, and pass the provider inline. From `sample-project`:

```powershell
$t = "<empty folder>"; $env:HOME = $t; $env:USERPROFILE = $t; $env:XDG_CONFIG_HOME = "$t\config"; $env:XDG_DATA_HOME = "$t\data"; $env:XDG_CACHE_HOME = "$t\cache"; $env:XDG_STATE_HOME = "$t\state"; $env:OPENCODE_DISABLE_CLAUDE_CODE = "1"; $env:OPENCODE_DISABLE_EXTERNAL_SKILLS = "1"; $env:OPENCODE_DISABLE_AUTOUPDATE = "1"; $env:OPENCODE_DISABLE_MODELS_FETCH = "1"; $env:OPENCODE_DISABLE_LSP_DOWNLOAD = "1"; $env:OPENCODE_CONFIG_CONTENT = '{"provider":{"bench":{"npm":"@ai-sdk/openai-compatible","name":"bench","options":{"baseURL":"http://127.0.0.1:1303/v1","apiKey":"x"},"models":{"qwen4-35b":{"name":"qwen4-35b","limit":{"context":32768,"output":4096}}}}},"model":"bench/qwen4-35b"}'; opencode run -m bench/qwen4-35b "List the files in this project and tell me what it does."
```

Leave out the two `OPENCODE_DISABLE_*` skill lines to see the size with your own skills.

**5. Count:**

```powershell
python measure.py log_damask log_pi log_opencode
```

It prints every recorded request and a summary table of the requests that carry tools.
