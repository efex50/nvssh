const TERMMOUSE_LUA: &str = include_str!("assets/termmouse.lua");

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionAction {
    Attached,
    Created,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnsureResult {
    pub action: SessionAction,
    pub id: String,
    pub socket_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: String,
    pub pid: String,
    pub cwd: String,
    pub socket_path: String,
}

pub fn validate_session_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 64 {
        return Err("Session id must be 1..64 characters".to_string());
    }
    if id == "." || id == ".." {
        return Err("Invalid session id".to_string());
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err(format!(
            "Invalid session id '{id}': only ASCII letters, digits, '_', '-', '.' are allowed"
        ));
    }
    Ok(())
}

fn sh_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn common_helpers() -> &'static str {
    r#"set -eu
DIR="${XDG_RUNTIME_DIR:-/tmp}/nvssh-$(id -u)"
mkdir -p "$DIR"
chmod 700 "$DIR"

is_alive() {
  _id="$1"
  _sock="$DIR/$_id.sock"
  _pidf="$DIR/$_id.pid"
  if [ -f "$_pidf" ]; then
    _pid=$(cat "$_pidf" 2>/dev/null || true)
    if [ -n "$_pid" ] && kill -0 "$_pid" 2>/dev/null && [ -S "$_sock" ]; then
      return 0
    fi
  elif [ -S "$_sock" ]; then
    if command -v nvim >/dev/null 2>&1 && nvim --server "$_sock" --remote-expr 1 >/dev/null 2>&1; then
      return 0
    fi
  fi
  rm -f "$_sock" "$_pidf" "$DIR/$_id.cwd" 2>/dev/null || true
  return 1
}
"#
}

pub fn build_ensure_script(requested_id: Option<&str>, remote_dir: Option<&str>) -> String {
    let mut script = String::new();
    script.push_str(common_helpers());

    script.push_str(
        r#"if ! command -v nvim >/dev/null 2>&1; then
  printf 'ERR nvim not found in PATH on remote host\n'
  exit 1
fi
"#,
    );

    match requested_id {
        Some(id) => {
            script.push_str(&format!("SESSION_ID={}\n", sh_quote(id)));
            script.push_str(
                r#"if is_alive "$SESSION_ID"; then
  printf 'ATTACH\t%s\t%s\n' "$SESSION_ID" "$DIR/$SESSION_ID.sock"
  exit 0
fi
"#,
            );
        }
        None => {
            script.push_str(
                r#"i=0
while is_alive "$i"; do
  i=$((i + 1))
done
SESSION_ID="$i"
"#,
            );
        }
    }

    // Write embedded termmouse.nvim bootstrap script on the server
    script.push_str("cat <<'NVSSH_TERMMOUSE_EOF' > \"$DIR/termmouse.lua\"\n");
    script.push_str(TERMMOUSE_LUA);
    if !TERMMOUSE_LUA.ends_with('\n') {
        script.push('\n');
    }
    script.push_str("NVSSH_TERMMOUSE_EOF\n");

    if let Some(dir) = remote_dir {
        script.push_str(&format!(
            "cd {} || {{ printf 'ERR cannot cd to %s\\n' {}; exit 1; }}\n",
            sh_quote(dir),
            sh_quote(dir)
        ));
    }

    script.push_str(
        r#"SOCK="$DIR/$SESSION_ID.sock"
PIDF="$DIR/$SESSION_ID.pid"
CWDF="$DIR/$SESSION_ID.cwd"
rm -f "$SOCK" "$PIDF" "$CWDF"

if command -v setsid >/dev/null 2>&1; then
  setsid nvim --headless --listen "$SOCK" -c "luafile $DIR/termmouse.lua" </dev/null >/dev/null 2>&1 &
else
  nohup nvim --headless --listen "$SOCK" -c "luafile $DIR/termmouse.lua" </dev/null >/dev/null 2>&1 &
fi
NVIM_PID=$!
printf '%s\n' "$NVIM_PID" > "$PIDF"
pwd > "$CWDF"

_tries=0
while [ ! -S "$SOCK" ]; do
  if ! kill -0 "$NVIM_PID" 2>/dev/null; then
    rm -f "$PIDF" "$CWDF"
    printf 'ERR headless nvim exited before opening socket\n'
    exit 1
  fi
  _tries=$((_tries + 1))
  if [ "$_tries" -ge 100 ]; then
    kill "$NVIM_PID" 2>/dev/null || true
    rm -f "$SOCK" "$PIDF" "$CWDF"
    printf 'ERR timed out waiting for headless nvim socket\n'
    exit 1
  fi
  sleep 0.05
done

printf 'CREATE\t%s\t%s\n' "$SESSION_ID" "$SOCK"
"#,
    );

    script
}

pub fn build_list_script() -> String {
    let mut script = String::new();
    script.push_str(common_helpers());
    script.push_str(
        r#"for _sock in "$DIR"/*.sock; do
  [ -e "$_sock" ] || continue
  _base=$(basename "$_sock")
  _id="${_base%.sock}"
  if is_alive "$_id"; then
    _pid=$(cat "$DIR/$_id.pid" 2>/dev/null || printf '?')
    _cwd=$(cat "$DIR/$_id.cwd" 2>/dev/null || printf '?')
    printf 'SESSION\t%s\t%s\t%s\t%s\n' "$_id" "$_pid" "$_cwd" "$_sock"
  fi
done
"#,
    );
    script
}

pub fn build_kill_script(id: &str) -> String {
    let mut script = String::new();
    script.push_str(common_helpers());
    script.push_str(&format!("SESSION_ID={}\n", sh_quote(id)));
    script.push_str(
        r#"if ! is_alive "$SESSION_ID"; then
  printf 'NOT_FOUND\t%s\n' "$SESSION_ID"
  exit 1
fi
SOCK="$DIR/$SESSION_ID.sock"
PIDF="$DIR/$SESSION_ID.pid"
CWDF="$DIR/$SESSION_ID.cwd"
PID=$(cat "$PIDF" 2>/dev/null || true)

if command -v nvim >/dev/null 2>&1; then
  nvim --server "$SOCK" --remote-send '<C-\><C-n>:qa!<CR>' >/dev/null 2>&1 || true
fi

_tries=0
while [ -n "$PID" ] && kill -0 "$PID" 2>/dev/null && [ "$_tries" -lt 20 ]; do
  _tries=$((_tries + 1))
  sleep 0.05
done

if [ -n "$PID" ] && kill -0 "$PID" 2>/dev/null; then
  kill "$PID" 2>/dev/null || true
  sleep 0.1
  kill -9 "$PID" 2>/dev/null || true
fi

rm -f "$SOCK" "$PIDF" "$CWDF"
printf 'KILLED\t%s\n' "$SESSION_ID"
"#,
    );
    script
}

pub fn parse_ensure_output(stdout: &str) -> Result<EnsureResult, String> {
    for line in stdout.lines().rev() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("ERR ") {
            return Err(rest.to_string());
        }
        let mut parts = line.split('\t');
        match (parts.next(), parts.next(), parts.next()) {
            (Some("ATTACH"), Some(id), Some(sock)) => {
                return Ok(EnsureResult {
                    action: SessionAction::Attached,
                    id: id.to_string(),
                    socket_path: sock.to_string(),
                });
            }
            (Some("CREATE"), Some(id), Some(sock)) => {
                return Ok(EnsureResult {
                    action: SessionAction::Created,
                    id: id.to_string(),
                    socket_path: sock.to_string(),
                });
            }
            _ => {}
        }
    }
    Err(format!(
        "Unexpected response from remote host:\n{}",
        stdout.trim()
    ))
}

pub fn parse_list_output(stdout: &str) -> Vec<SessionInfo> {
    let mut sessions = Vec::new();
    for line in stdout.lines() {
        let mut parts = line.split('\t');
        if let (Some("SESSION"), Some(id), Some(pid), Some(cwd), Some(sock)) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) {
            sessions.push(SessionInfo {
                id: id.to_string(),
                pid: pid.to_string(),
                cwd: cwd.to_string(),
                socket_path: sock.to_string(),
            });
        }
    }
    sessions.sort_by(|a, b| match (a.id.parse::<u64>(), b.id.parse::<u64>()) {
        (Ok(na), Ok(nb)) => na.cmp(&nb),
        (Ok(_), Err(_)) => std::cmp::Ordering::Less,
        (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
        (Err(_), Err(_)) => a.id.cmp(&b.id),
    });
    sessions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ids() {
        assert!(validate_session_id("0").is_ok());
        assert!(validate_session_id("my-proj_1.dev").is_ok());
        assert!(validate_session_id("").is_err());
        assert!(validate_session_id("..").is_err());
        assert!(validate_session_id("a/b").is_err());
        assert!(validate_session_id("a;rm").is_err());
    }

    #[test]
    fn parses_ensure_and_list() {
        let res = parse_ensure_output("noise\nCREATE\t0\t/tmp/nvssh-1000/0.sock\n").unwrap();
        assert_eq!(res.action, SessionAction::Created);
        assert_eq!(res.id, "0");
        assert_eq!(res.socket_path, "/tmp/nvssh-1000/0.sock");

        let list = parse_list_output(
            "SESSION\t10\t123\t/home/a\t/tmp/10.sock\nSESSION\t2\t122\t/home/b\t/tmp/2.sock\nSESSION\tapi\t124\t/srv\t/tmp/api.sock\n",
        );
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].id, "2");
        assert_eq!(list[1].id, "10");
        assert_eq!(list[2].id, "api");
    }
}
