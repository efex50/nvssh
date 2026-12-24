use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::path::PathBuf;
#[cfg(windows)]
use std::process::Child;

pub const DEFAULT_STATIC_PORT: u16 = 6666;

pub fn is_local_port_free(port: u16) -> bool {
    if TcpListener::bind(("127.0.0.1", port)).is_err() {
        return false;
    }
    if TcpListener::bind(("::1", port)).is_err() {
        return false;
    }
    true
}

/// Picks the static port if available. If `explicit` is true, fails when busy.
/// Otherwise falls back to the next available port so multiple concurrent `nvssh`
/// windows don't collide.
pub fn pick_local_port(preferred: u16, explicit: bool) -> Result<(u16, bool), String> {
    if is_local_port_free(preferred) {
        return Ok((preferred, false));
    }
    if explicit {
        return Err(format!(
            "Local port {preferred} is already in use (free it or pass another --port)"
        ));
    }
    let mut p = preferred;
    while p < u16::MAX {
        p += 1;
        if is_local_port_free(p) {
            return Ok((p, true));
        }
    }
    Err("No free local TCP port found".to_string())
}

pub fn run_remote_oneshot(host: &str, compress: bool, script: &str) -> Result<String, String> {
    let mut cmd = Command::new("ssh");
    cmd.args([
        "-T",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=3",
    ]);
    if compress {
        cmd.arg("-C");
    }
    cmd.arg(host)
        .args(["sh", "-s"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn ssh: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(script.as_bytes())
            .map_err(|e| format!("Failed to send remote script over ssh: {e}"))?;
    }

    let output = child
        .wait_with_output()
        .map_err(|e| format!("Failed to wait for ssh: {e}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.status.success() {
        return Err(if stdout.trim().is_empty() {
            format!("ssh exited with status {}", output.status)
        } else {
            stdout.trim().to_string()
        });
    }
    Ok(stdout)
}

/// Manages an SSH session and port forward to the remote headless Neovim socket.
///
/// - On Unix: uses an isolated `ControlMaster` connection so only a single SSH
///   handshake happens and the tunnel stays alive across `Ctrl-z` (`SIGTSTP`)
///   suspend/`fg` cycles.
/// - On Windows: OpenSSH does not support `ControlMaster`, so it runs the remote
///   setup over `ssh -T` and spawns a dedicated `ssh -N -L` child tunnel process.
#[cfg(unix)]
pub struct SshMaster {
    host: String,
    ctl_path: PathBuf,
    active: bool,
}

#[cfg(unix)]
impl SshMaster {
    pub fn connect_and_run(
        host: &str,
        compress: bool,
        script: &str,
    ) -> Result<(Self, String), String> {
        let ctl_path = PathBuf::from(format!("/tmp/nvssh-ctl-{}", std::process::id()));
        let _ = std::fs::remove_file(&ctl_path);
        let ctl_opt = format!("ControlPath={}", ctl_path.display());

        let mut cmd = Command::new("ssh");
        cmd.args([
            "-T",
            "-o",
            "ControlMaster=yes",
            "-o",
            &ctl_opt,
            "-o",
            "ControlPersist=yes",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
        ]);
        if compress {
            cmd.arg("-C");
        }
        cmd.arg(host)
            .args(["sh", "-s"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to spawn ssh: {e}"))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(script.as_bytes())
                .map_err(|e| format!("Failed to send remote script over ssh: {e}"))?;
        }

        let output = child
            .wait_with_output()
            .map_err(|e| format!("Failed to wait for ssh: {e}"))?;

        let master = Self {
            host: host.to_string(),
            ctl_path,
            active: true,
        };

        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        if !output.status.success() {
            return Err(if stdout.trim().is_empty() {
                format!("ssh exited with status {}", output.status)
            } else {
                stdout.trim().to_string()
            });
        }

        Ok((master, stdout))
    }

    pub fn forward_unix_socket(&mut self, local_port: u16, remote_sock: &str) -> Result<(), String> {
        let ctl_opt = format!("ControlPath={}", self.ctl_path.display());
        let forward_spec = format!("127.0.0.1:{local_port}:{remote_sock}");

        let status = Command::new("ssh")
            .args([
                "-o",
                &ctl_opt,
                "-o",
                "ExitOnForwardFailure=yes",
                "-O",
                "forward",
                "-L",
                &forward_spec,
                &self.host,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .status()
            .map_err(|e| format!("Failed to request SSH port forward: {e}"))?;

        if !status.success() {
            return Err(format!(
                "SSH port forward failed for {forward_spec} (exit {status})"
            ));
        }

        wait_for_local_tcp(local_port, Duration::from_secs(5), None)
    }

    pub fn close(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let ctl_opt = format!("ControlPath={}", self.ctl_path.display());
        let _ = Command::new("ssh")
            .args(["-o", &ctl_opt, "-O", "exit", &self.host])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = std::fs::remove_file(&self.ctl_path);
    }
}

#[cfg(windows)]
pub struct SshMaster {
    host: String,
    compress: bool,
    tunnel: Option<Child>,
}

#[cfg(windows)]
impl SshMaster {
    pub fn connect_and_run(
        host: &str,
        compress: bool,
        script: &str,
    ) -> Result<(Self, String), String> {
        let stdout = run_remote_oneshot(host, compress, script)?;
        Ok((
            Self {
                host: host.to_string(),
                compress,
                tunnel: None,
            },
            stdout,
        ))
    }

    pub fn forward_unix_socket(&mut self, local_port: u16, remote_sock: &str) -> Result<(), String> {
        let forward_spec = format!("127.0.0.1:{local_port}:{remote_sock}");
        let mut cmd = Command::new("ssh");
        cmd.args([
            "-N",
            "-T",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
        ]);
        if self.compress {
            cmd.arg("-C");
        }
        cmd.args(["-L", &forward_spec, &self.host])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit());

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to spawn SSH tunnel: {e}"))?;

        if let Err(e) = wait_for_local_tcp(local_port, Duration::from_secs(10), Some(&mut child)) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }

        self.tunnel = Some(child);
        Ok(())
    }

    pub fn close(&mut self) {
        if let Some(mut child) = self.tunnel.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for SshMaster {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(unix)]
type TunnelChild = std::process::Child;
#[cfg(windows)]
type TunnelChild = Child;

fn wait_for_local_tcp(
    port: u16,
    timeout: Duration,
    mut child: Option<&mut TunnelChild>,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let addr: std::net::SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    while Instant::now() < deadline {
        if let Some(c) = child.as_deref_mut() {
            if let Ok(Some(status)) = c.try_wait() {
                return Err(format!(
                    "SSH tunnel exited early ({status}) before port 127.0.0.1:{port} became ready"
                ));
            }
        }
        if TcpStream::connect_timeout(&addr, Duration::from_millis(100)).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(25));
    }
    Err(format!(
        "Timed out waiting for forwarded port 127.0.0.1:{port} to become ready"
    ))
}
