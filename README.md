<div align="center">

# EVO

**A self-improving AI agent harness written in Rust.**

EVO works on coding and automation tasks in your terminal, verifies its own results,
and uses every run to refine its memory, skills and strategy.

[![Rust](https://img.shields.io/badge/Rust-2021-000000?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![License](https://img.shields.io/badge/License-Apache_2.0-blue?style=flat-square)](LICENSE)
[![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-2b7489?style=flat-square)](#requirements)
[![Version](https://img.shields.io/badge/Version-0.1.0-6f42c1?style=flat-square)](Cargo.toml)

[Features](#features) · [Quick start](#quick-start) · [Usage](#usage) · [Configuration](#configuration) · [Development](#development) · [License](#license)

</div>

---

## Features

### Agent runtime

- **Plan → act → verify → learn** — every task is planned, executed with tools, checked, and (unless disabled) fed back into the learning loop.
- **Automatic build & test loop** — after file edits, EVO runs the project's detected build or test commands and feeds failures back to the model.
- **Checkpoints, diffs and undo** — workspace snapshots are taken automatically before edits, so you can review or revert what a task changed.
- **Resumable long tasks** — pause, resume or cancel tasks; paused, failed and cancelled tasks keep their state and can be continued later.
- **Esc to cancel** — press `Esc` during a running task to interrupt the current model or tool call and save partial progress.
- **Context management** — old chat history and oversized tool output are compacted automatically when the context fills.
- **Provider fallback** — when the active provider is rate-limited, EVO falls back to another configured provider.

### Terminal experience

- Quantum-inspired animated banner (probability-cloud collapse and interference divider), with a static fallback when output is piped.
- `evo chat` with live slash suggestions, input history, resume, auto-compaction and in-chat provider switching.
- Probability-wave spinner, gradient answer panels and `✔ verified` / `⚠ unverified` badges.
- Web dashboard, REST API and WebSocket events via `evo serve`.

### Tools & integrations

- File, restricted shell, Python, HTTP, headless browser, MCP servers and scheduled tasks.
- Desktop tools on Windows to see and control apps on your screen.
- Local or Docker sandbox for shell and Python execution.
- SQLite storage by default, with optional Qdrant vector memory and PostgreSQL mirroring.
- Subagents and parallel worker swarms (up to 10 workers) for large tasks.

### Self-improvement

- Episodic and semantic memory with local embeddings.
- Reusable skills learned from successful runs.
- Evolution proposals for memory, skills and strategy, gated by benchmark evaluations and reversible with rollback.
- Built-in benchmark suite via `evo eval run`.

### Providers

| Provider | Env variable | Notes |
| --- | --- | --- |
| `openrouter` *(default)* | `OPENROUTER_API_KEY` | `free` mode (zero-price models only) or `default` (paid and free mixed). |
| `openai` | `OPENAI_API_KEY` | |
| `anthropic` | `ANTHROPIC_API_KEY` | |
| `gemini` | `GEMINI_API_KEY` | |
| `groq` | `GROQ_API_KEY` | OpenAI-compatible endpoint at `https://api.groq.com/openai/v1`. Default model: `openai/gpt-oss-120b`. |
| `ollama` | `OLLAMA_API_KEY` *(optional)* | Local models, no key needed. |

---

## Requirements

**Required**

- **Rust (stable)** with Cargo — install from <https://rustup.rs>.
- **A C compiler**, because the SQLite library is built from source:
  - Windows: "Build Tools for Visual Studio" with the C++ workload (the Rust MSVC toolchain asks for it).
  - macOS: `xcode-select --install`.
  - Linux: `sudo apt install build-essential` (or `gcc` and `make` on your distro).
- **Git**, to clone the repository.
- **An API key** for one provider. The default is OpenRouter; Ollama runs local models and needs no key.

**Optional**

- **Chrome, Chromium or Edge** for the browser tools. Set `EVO_BROWSER` to the browser path to pick one yourself.
- **Python** if you want the Python tool to run snippets.
- **Docker** for sandboxed shell and Python execution.
- **Qdrant** for a vector memory store (default is local SQLite).
- **PostgreSQL** to mirror records to a database.

> [!NOTE]
> Desktop tools are Windows-only. All other tools work on Windows, macOS and Linux.

---

## Quick start

### 1. Clone and build

```bash
git clone https://github.com/Ayush-singh141/EVO-Self-Improving-AI-Agent-Harness.git evo
cd evo
cargo build --release
```

The binary is at `target/release/evo.exe` on Windows, and `target/release/evo` on macOS and Linux.

### 2. Add `evo` to your PATH

**Windows (PowerShell)**

```powershell
New-Item -ItemType Directory -Force "$env:USERPROFILE\bin" | Out-Null
Copy-Item target\release\evo.exe "$env:USERPROFILE\bin\evo.exe"
[Environment]::SetEnvironmentVariable("Path", "$env:USERPROFILE\bin;" + [Environment]::GetEnvironmentVariable("Path", "User"), "User")
```

**macOS and Linux**

```bash
mkdir -p ~/.local/bin
cp target/release/evo ~/.local/bin/evo
```

Then add `~/.local/bin` to your PATH. On macOS the default shell is zsh; on Linux it is often bash.

```zsh
# zsh (macOS) — use ~/.bashrc for bash
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc
```

### 3. Choose where EVO keeps its data

EVO keeps its config, database and skills in a data folder. Pick it in one of three ways:

| Method | Example | Notes |
| --- | --- | --- |
| `--dir <folder>` | `evo --dir D:\evo-data chat` | Per-invocation override. |
| `EVO_HOME` | `EVO_HOME=~/.evo` | Global data folder; memory and skills carry across projects. |
| Default | `.evo` in the current directory | No configuration needed. |

If you set `EVO_HOME` to a global folder, you can run `evo` from any project and your memory and skills carry over. The tools then work in the current folder, not in the data folder. Set `EVO_WORKSPACE` to use a different work folder.

**Windows (PowerShell)**

```powershell
[Environment]::SetEnvironmentVariable("EVO_HOME", "$env:USERPROFILE\.evo", "User")
```

Open a new PowerShell window after this command.

**macOS and Linux**

```zsh
echo 'export EVO_HOME="$HOME/.evo"' >> ~/.zshrc
```

Open a new terminal, or run `source ~/.zshrc`.

### 4. Initialize and add your API key

```bash
evo init
```

This creates the data folder, `config.toml`, the SQLite database and the `workspace` folder. Then store your API key. The key is saved in `secrets.toml` and is never written to `config.toml`.

```bash
evo config set-key openrouter sk-or-v1-...
```

You can also use an environment variable instead. EVO checks the environment variable first.

```bash
export OPENROUTER_API_KEY="sk-or-v1-..."
```

On Windows PowerShell:

```powershell
$env:OPENROUTER_API_KEY = "sk-or-v1-..."
```

### 5. Pick free or paid models

OpenRouter has two modes:

```bash
evo config set openrouter.mode free      # free models only (default)
evo config set openrouter.mode default   # paid and free models mixed
```

To use another provider:

```bash
evo provider list          # show providers and key status
evo provider use openai    # change the active provider (also groq, gemini, anthropic, ollama)
evo provider test          # check the connection and list models
```

Groq uses the OpenAI-compatible endpoint at `https://api.groq.com/openai/v1`. Get a key at <https://console.groq.com/keys>, then:

```bash
evo config set-key groq gsk_...
evo provider use groq
```

Use `evo models --provider groq` or `/models` in chat to list the models available for your key.

### 6. Check that it works

```bash
evo status
evo chat
```

> [!TIP]
> Switch provider and API key inside the chat with `/change-provider`, and pick another model with `/models`. No restart needed.

---

## Usage

### Core commands

| Command | Description |
| --- | --- |
| `evo chat` | Start an interactive chat in the current folder. |
| `evo chat --resume` | Pick a saved session and continue it. |
| `evo chat --yes` | Auto-approve tools that normally ask first. |
| `evo run "do something"` | Run one task and exit. |
| `evo run "do something" --yes` | Run one task without approval prompts. |
| `evo run "..." --json` | Print events and the final result as JSON. |
| `evo run "..." --provider <p> --model <m>` | Override the provider and model for this run. |
| `evo run "..." --max-steps <n>` | Cap the number of steps for this run. |
| `evo run "..." --no-learn` | Skip the learning loop after the task. |
| `evo serve` | Start the web dashboard at <http://127.0.0.1:8787/>. |
| `evo tool fs_list` | Run one tool by hand, for testing. |
| `evo tools` | List all tools and their permission class. |

> [!TIP]
> - Press `Esc` during a running task (interactive terminal on Windows) to cancel it. EVO interrupts the current model or tool call, saves the partial state, and lets you resume later with `/continue` or `evo tasks resume <id>`.
> - In chat, mention `@path/to/file` to attach that file's contents to your message (up to 4 files).
> - Type `/` in chat to see live command suggestions.

### Chat commands

Type `/` to see live suggestions, or use `/help` inside the chat.

| Command | Description |
| --- | --- |
| `/change-provider` | Switch provider and set its API key. No model change. |
| `/models` | List models for the current provider and switch to another model. |
| `/effort` | Show or set the thinking effort for the current model. Works only on models that support it. |
| `/usage` | Show the current configuration and usage details for the current provider. |
| `/continue` | Resume the latest paused, failed or cancelled task in this session (for example after pressing Esc). |
| `/plan` | Show the latest task's plan and step statuses. |
| `/diff` | Show workspace changes made by the latest task. |
| `/undo` | Restore the workspace to before the latest task's edits. |
| `/cost` | Show token usage per provider for today and all time. |
| `/status` | Show the active session, model, permissions and auto-build setting. |
| `/compact` | Summarize old chat history to free context. |
| `/yes` | Turn auto-approve for tools on or off. |
| `/clear` | Clear the screen and the chat history. |
| `/help` | Show the command list. |
| `/exit`, `/quit` | Leave the chat. The session is saved. |

### Tasks and workspace

| Command | Description |
| --- | --- |
| `evo tasks list` | List recent tasks. |
| `evo tasks show <id>` | Show details for one task. |
| `evo tasks pause <id>` | Pause a running task and keep its state. |
| `evo tasks cancel <id>` | Cancel a task; it can still be resumed later. |
| `evo tasks resume <id>` | Resume a paused, failed or cancelled task. Add `--wait` to sleep until a paused task's recorded quota reset time. |
| `evo tasks diff [id]` | Show workspace changes made by a task (defaults to the latest). |
| `evo tasks undo [id]` | Revert workspace changes made by a task (defaults to the latest). |

### Memory, skills and self-improvement

| Command | Description |
| --- | --- |
| `evo memory search <text>` / `list` / `add` / `reindex` | Manage memory and vectors. |
| `evo skills list` / `show <id>` / `test <id>` | Manage learned skills. |
| `evo evolution list` / `show <id>` / `approve <id>` / `reject <id>` / `rollback` | Review and apply self-improvements. |
| `evo eval run` | Run the benchmark suite. |
| `evo audit` | Show the tool audit log (default: last 20 entries). |

### Integrations and operations

| Command | Description |
| --- | --- |
| `evo mcp add <name> <command> [args...]` / `list` / `call <tool> '{...}'` / `remove <name>` | Connect and use MCP servers. |
| `evo schedule add --every 30m "..."` / `list` / `run <id>` / `start` | Run tasks on a timer or cron rule. |
| `evo sandbox test` | Test the local or Docker sandbox. |
| `evo db sync` | Copy SQLite records into PostgreSQL. |
| `evo config show` / `set <key> <value>` / `set-key <provider> <key>` | View and change configuration. |
| `evo provider list` / `use <provider>` / `test` | Select or test model providers. |
| `evo models [--provider <p>] [--free] [--tools-only]` | List models from a provider catalog. |

---

## Configuration

Edit `config.toml` in your data folder, or use `evo config set <key> <value>`. Run `evo config show` to see the current values with keys masked.

| Key | Default | Meaning |
| --- | --- | --- |
| `provider` | `openrouter` | Active provider. |
| `openrouter.mode` | `free` | `free` = zero-price models only. `default` = paid and free. |
| `openrouter.model` | *(auto)* | Pin one model. Empty lets EVO pick. |
| `max_steps` | `30` | Most steps for one task. |
| `max_context_chars` | `60000` | Context size before auto-compaction starts. |
| `auto_compact` | `true` | Summarize old chat history when the context fills. |
| `require_approval` | `true` | Ask before write, shell, browser and other risky tools. |
| `permission_mode` | `ask` | `ask`, `read-only` (no edits or shell), `workspace-write` (edits free, shell asks), or `full-auto` (no prompts). |
| `allowed_tools` | `[]` | Comma-separated tool names approved with "always" in chat; they skip approval prompts. |
| `auto_build` | `true` | Run detected build/test commands after file edits and feed failures back to the model. |
| `auto_fallback` | `true` | Fall back to other providers that have keys configured when the active one is rate-limited. |
| `restore_on_unverified` | `false` | Restore the pre-task snapshot automatically when verification rejects a completion (otherwise EVO prints an undo hint). |
| `allow_desktop` | `true` | Allow desktop tools (Windows only). |
| `allow_subagents` | `true` | Allow subagents and swarms. |
| `sandbox` | `local` | `local` runs on your machine. `docker` runs in a container. |
| `vector_store` | `local` | `local` (SQLite) or `qdrant`. |
| `postgres_url` | *(empty)* | Set a URL to mirror records to PostgreSQL. |
| `web_token` | *(empty)* | Login token for the dashboard. Keep it empty only on localhost. |

Turn on the Docker sandbox with:

```bash
evo config set sandbox docker
```

Docker is optional. The default `local` sandbox needs no extra setup.

> [!IMPORTANT]
> API keys are stored in `secrets.toml` (or read from environment variables) and are never written to `config.toml`. Never commit `secrets.toml`.

---

## Development

```bash
cargo build            # debug build
cargo test --lib       # run the unit test suite
cargo build --release  # optimized binary for installation
```

### Project layout

| Path | Purpose |
| --- | --- |
| `src/main.rs` | CLI entry point, subcommands and the interactive chat loop. |
| `src/runtime.rs` | Agent loop: planning, tool calls, verification, auto-build and resume. |
| `src/providers/` | Provider clients (OpenRouter, OpenAI-compatible, Anthropic, Gemini). |
| `src/router.rs` | Model routing, retries and provider fallback. |
| `src/tools.rs` | Built-in tools and the permission policy. |
| `src/ui.rs` | Terminal interface: banner animation, spinner, prompt and event rendering. |
| `src/cancel.rs` | Esc cancellation listener and cooperative cancel helpers. |
| `src/checkpoint.rs` | Workspace snapshots, diff and restore. |
| `src/db.rs` | SQLite storage for sessions, tasks, memory and audit records. |
| `src/memory.rs`, `src/vectors.rs` | Memory store and local embeddings. |
| `src/learning.rs` | Skills, learning loop and evolution proposals. |
| `src/eval.rs` | Benchmark suite. |
| `src/mcp.rs` | MCP server integration. |
| `src/sched.rs` | Interval and cron task scheduler. |
| `src/server.rs`, `src/dashboard.html` | Web dashboard, REST API and WebSocket events. |
| `src/browser.rs`, `src/desktop.rs` | Headless browser tools and Windows desktop tools. |
| `src/config.rs`, `src/effort.rs` | Configuration loading and thinking-effort handling. |

---

## Contributing

1. Fork the repository and create a feature branch.
2. Keep changes focused and run `cargo test --lib` before opening a pull request.
3. Describe what changed and how you verified it.

---

## License

Licensed under the **Apache License 2.0**. See [LICENSE](LICENSE) for the full text and [NOTICE](NOTICE) for copyright and attribution requirements.

Copyright 2026 Ayush Singh.
