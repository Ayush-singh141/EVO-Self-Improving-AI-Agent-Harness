# EVO

EVO is a self‑improving AI agent runtime written in Rust. It runs tasks, learns from results, and proposes improvements (memory, skills, strategy) over time. It ships with a terminal CLI (`evo chat`, `evo run`) and a web dashboard.

## Prerequisites

- **Rust toolchain** (stable) — install from https://rustup.rs
- **Cargo** (comes with Rust)
- **Docker** (optional) — used for sandboxed shell/python execution
- **Qdrant** (optional) — vector store at `http://localhost:6333`
- **PostgreSQL** (optional) — mirror at `postgres://postgres:admin@localhost:5432/evo`
- An **OpenRouter API key** for the default provider

## Setup

1. Clone the repository.

2. Install build dependencies (Rust, Cargo). Verify with:

   ```bash
   cargo --version
   rustc --version
   ```

3. Create the data directory and config:

   ```bash
   mkdir -p .evo
   ```

   Add `.evo/config.toml` (see the sample in this repo) and `.evo/secrets.toml` with your API key:

   ```toml
   openrouter = "sk-or-v1-..."
   ```

4. Set `EVO_HOME` to point at your global data folder (so you can run `evo` from any project):

   ```powershell
   [Environment]::SetEnvironmentVariable("EVO_HOME", "C:\Users\<you>\.evo", "User")
   ```

   Then open a **new** PowerShell window so the change takes effect.

5. Build the release binary:

   ```bash
   cargo build --release
   ```

6. Install the binary to a folder on your PATH, for example:

   ```bash
   cp target/release/evo.exe C:\Users\<you>\bin\evo.exe
   ```

   Make sure `C:\Users\<you>\bin` is on your user PATH.

## Running

- `evo chat` — interactive chat in the current folder.
- `evo run "do something"` — run a single task.
- `evo serve` — start the web dashboard at `http://127.0.0.1:8787/`.
- `evo tool fs_list` — run a single tool.

By default, EVO uses the `.evo` folder in the current directory. With `EVO_HOME` set, it uses `C:\Users\<you>\.evo` as global data so skills and memory carry across projects.

## Configuration

Edit `.evo/config.toml` to change provider, model mode (`free` or `default`), sandbox, vector store, and other settings. Set `model_mode = "free"` for free OpenRouter models or `"default"` for paid models.

## License

MIT