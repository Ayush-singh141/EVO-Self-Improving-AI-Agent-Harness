# EVO

EVO is an open-source, self-improving AI agent written in Rust. It runs tasks in your terminal, learns from the results, and proposes improvements to its own memory, skills and strategy over time. It works on Windows, macOS and Linux.

EVO gives you:

- A fast CLI with a polished chat screen: a quantum-inspired banner that collapses into view with an interference divider, live slash suggestions, a probability-wave spinner and gradient answer panels.
- `evo chat` with resume (`evo chat --resume`), auto-compaction of long chats, and `/change-provider` to switch provider inside the chat.
- Subagents and parallel worker swarms (up to 10 workers) for big tasks.
- Memory (episodic and semantic), reusable skills, evolution proposals with benchmark gates, and rollback.
- Tools for files, restricted shell, Python, HTTP, a headless browser, MCP servers, scheduled tasks and a web dashboard.
- On Windows, desktop tools that can see and control apps on your screen.
- Five providers: OpenRouter, OpenAI, Anthropic, Gemini and Ollama (local models).

## Requirements

You need these to build and run EVO:

- **Rust (stable)** with Cargo. Install it from <https://rustup.rs>.
- **A C compiler**, because the SQLite library is built from source:
  - Windows: "Build Tools for Visual Studio" with the C++ workload (the Rust MSVC toolchain asks for it).
  - macOS: `xcode-select --install`.
  - Linux: `sudo apt install build-essential` (or `gcc` and `make` on your distro).
- **Git**, to clone the repository.
- **An API key** for one provider. The default is OpenRouter. Ollama runs local models and needs no key.

These are optional:

- **Chrome, Chromium or Edge** for the browser tools. Set `EVO_BROWSER` to the browser path to pick one yourself.
- **Python** if you want the Python tool to run snippets.
- **Docker** for sandboxed shell and Python execution.
- **Qdrant** for a vector memory store. The default is local SQLite.
- **PostgreSQL** to mirror records to a database.

On Windows, the desktop tools work on Windows only. Other tools work on all three systems.

## Setup

Follow these steps on any system.

### 1. Clone and build

```bash
git clone <your-fork-or-repo-url> evo
cd evo
cargo build --release
```

The binary is at `target/release/evo.exe` on Windows, and `target/release/evo` on macOS and Linux.

### 2. Put the binary on your PATH

**Windows (PowerShell)**

```powershell
New-Item -ItemType Directory -Force "$env:USERPROFILE\bin" | Out-Null
Copy-Item target\release\evo.exe "$env:USERPROFILE\bin\evo.exe"
[Environment]::SetEnvironmentVariable("Path", "$env:USERPROFILE\bin;" + [Environment]::GetEnvironmentVariable("Path", "User"), "User")
```

**macOS and Linux (bash or zsh)**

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

EVO keeps its config, database and skills in a data folder. You can pick it in three ways:

1. `--dir <folder>` on the command line.
2. The `EVO_HOME` environment variable.
3. The default: a `.evo` folder in the current directory.

If you set `EVO_HOME` to a global folder, you can run `evo` from any project and your memory and skills carry over. In that case the tools work in the current folder, not in the data folder. Set `EVO_WORKSPACE` to use a different work folder.

**Windows (PowerShell)**

```powershell
[Environment]::SetEnvironmentVariable("EVO_HOME", "$env:USERPROFILE\.evo", "User")
```

Open a new PowerShell window after this command.

**macOS and Linux (bash or zsh)**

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

You can also use an environment variable instead. EVO checks the environment variable first, for example `OPENROUTER_API_KEY`, `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GEMINI_API_KEY`, `GROQ_API_KEY` or `OLLAMA_API_KEY`.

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

The default Groq model is `openai/gpt-oss-120b`. Use `evo models --provider groq` or `/models` in chat to list the models for your key.

### 6. Check that it works

```bash
evo status
evo chat
```

You can switch provider and API key inside the chat with `/change-provider`. Use `/models` to list models for the current provider and pick another one. No need to restart.

## Using EVO

- `evo chat` — start an interactive chat in the current folder.
- `evo chat --resume` — pick a saved session and continue it.
- `evo chat --yes` — auto-approve tools that normally ask first.
- `evo run "do something"` — run one task and exit.
- `evo run "do something" --yes` — run one task without approval prompts.
- `evo serve` — start the web dashboard at <http://127.0.0.1:8787/>.
- `evo tool fs_list` — run one tool by hand, for testing.
- `evo tools` — list all tools and their permission class.
- Press `Esc` during a running task (interactive terminal on Windows) to cancel it. EVO interrupts the current model or tool call, saves the partial state, and lets you resume later with `/continue` or `evo tasks resume <id>`.
- In chat, mention `@path/to/file` to attach that file's contents to your message (up to 4 files).

### Chat commands

Type `/` to see live suggestions, or use `/help` inside the chat.

| Command | What it does |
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

### Other commands

- `evo tasks list`, `show <id>`, `pause <id>`, `cancel <id>`, `resume <id>` — manage long tasks. Paused, failed and cancelled (Esc) tasks keep their saved state and can be resumed. Add `--wait` to `resume` to sleep until a paused task's recorded quota reset time.
- `evo tasks diff [id]`, `evo tasks undo [id]` — show or revert workspace changes made by a task (defaults to the latest task). Snapshots are taken automatically before edits.
- `evo memory search <text>`, `list`, `add`, `reindex` — manage memory and vectors.
- `evo skills list`, `show <id>`, `test <id>` — manage learned skills.
- `evo evolution list`, `show <id>`, `approve <id>`, `reject <id>`, `rollback` — review and apply self-improvements.
- `evo eval run` — run the benchmark suite.
- `evo mcp add <name> <command> [args...]`, `list`, `call <tool> '{...}'`, `remove <name>` — connect MCP servers.
- `evo schedule add --every 30m "..."`, `list`, `run <id>`, `start` — run tasks on a timer or cron rule.
- `evo sandbox test` — test the local or Docker sandbox.
- `evo db sync` — copy SQLite records into PostgreSQL.
- `evo audit` — show the tool audit log.

## Configuration

Edit `config.toml` in your data folder, or use `evo config set <key> <value>`. Run `evo config show` to see the current values, with keys masked.

Useful keys:

| Key | Default | Meaning |
| --- | --- | --- |
| `provider` | `openrouter` | Active provider. |
| `openrouter.mode` | `free` | `free` = zero-price models only. `default` = paid and free. |
| `openrouter.model` | (auto) | Pin one model. Empty lets EVO pick. |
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
| `postgres_url` | (empty) | Set a URL to mirror records to PostgreSQL. |
| `web_token` | (empty) | Login token for the dashboard. Keep it empty only on localhost. |

Turn on the Docker sandbox with:

```bash
evo config set sandbox docker
```

Docker is optional. The default `local` sandbox needs no extra setup.

## License

Apache License 2.0. See the [LICENSE](LICENSE) file for the full text.
