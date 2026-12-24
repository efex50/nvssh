# nvssh

Single-binary, zero-dependency SSH headless Neovim session manager (`tmux`/`shpool`-style) with embedded [termmouse.nvim](https://github.com/efex50/termmouse.nvim).

## Build & Install

```sh
cargo build --release
cp target/release/nvssh ~/.local/bin/nvssh
```

Nothing needs to be installed on the remote server beyond `nvim` and POSIX `sh`.

## Usage

```sh
# Create a new headless session with the lowest free numeric id (0, 1, 2, ...)
nvssh efeserver

# Attach to session 0 (or create it if it doesn't exist)
nvssh efeserver 0

# Named session (attach or create)
nvssh efeserver api -d ~/projeler/api

# List active sessions on the server
nvssh efeserver --list
# or: nvssh ls efeserver

# Kill a session on the server
nvssh efeserver --kill 0
# or: nvssh kill efeserver 0
```

## Inside Neovim

- `:q` / `:qa` — closes the headless Neovim session on the server and disconnects.
- `:detach` — disconnects the local UI while keeping the headless Neovim session alive on the server.
- `Ctrl-z` — suspends the local client and returns to your local shell while keeping the SSH tunnel alive (`fg` resumes seamlessly).
- `<M-m>` (Alt+m) — toggles embedded `termmouse.nvim` inside `:terminal` buffers (`<C-Up>`/`<C-Down>` scrolls Claude Code / Codex / htop TUIs with the keyboard, arrows move cursor, `<CR>` clicks/drags, `<Esc>` exits mouse mode).

## Port & Options

- Default static local TCP port is `6666` (override with `-p <PORT>` or `NVSSH_PORT`).
- If `6666` is already occupied by another `nvssh` window and `--port` was not explicitly passed, `nvssh` automatically falls back to the next free port (`6667`, `6668`, ...).
- `-C` / `--compress`: enables SSH compression.
- `--gui`: connects using `neovide --server` instead of `nvim --remote-ui`.
