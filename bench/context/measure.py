"""Count what each agent sends to the model: system prompt, tool definitions, user text.

Usage: python measure.py log_damask log_pi log_opencode
Each argument is a folder written by logserver.py. Requests without tools (for example
OpenCode's session-title call) are listed but left out of the summary table.
Tokens are counted with tiktoken o200k_base: a stand-in for the Qwen tokenizer, so
absolute numbers can differ by roughly 10-15%, the ratios between agents do not.
"""
import glob
import json
import os
import sys

import tiktoken

enc = tiktoken.get_encoding("o200k_base")


def tokens(s):
    return len(enc.encode(s))


def text_of(content):
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "\n".join(p.get("text", "") for p in content if isinstance(p, dict))
    return ""


rows = []
for folder in sys.argv[1:]:
    name = os.path.basename(os.path.normpath(folder)).removeprefix("log_")
    for f in sorted(glob.glob(os.path.join(folder, "*.json"))):
        r = json.load(open(f, encoding="utf-8"))
        msgs = r.get("messages", [])
        system = "\n".join(text_of(m.get("content")) for m in msgs if m.get("role") in ("system", "developer"))
        user = "\n".join(text_of(m.get("content")) for m in msgs if m.get("role") == "user")
        tools = r.get("tools") or []
        tools_json = json.dumps(tools, ensure_ascii=False)
        names = [t.get("function", {}).get("name") for t in tools]
        s, t, u = tokens(system), tokens(tools_json), tokens(user)
        print(f"{name} {os.path.basename(f)}: {len(tools)} tools {names}")
        print(f"  system {len(system)} chars / {s} tok | tools {len(tools_json)} chars / {t} tok | user {u} tok")
        if tools:
            rows.append((name, s, t, u, s + t + u))

print()
print(f"{'agent':<10}{'system':>8}{'tools':>8}{'user':>6}{'total':>8}")
for name, s, t, u, total in rows:
    print(f"{name:<10}{s:>8}{t:>8}{u:>6}{total:>8}")
