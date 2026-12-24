use std::io::Write;
use std::process::{Command, Stdio};

#[path = "../src/remote.rs"]
mod remote;

fn run_sh_with_runtime(runtime_dir: &str, script: &str) -> Result<String, String> {
    let mut child = Command::new("sh")
        .arg("-s")
        .env("XDG_RUNTIME_DIR", runtime_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn sh: {e}"))?;

    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();

    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if !out.status.success() {
        return Err(format!("sh failed ({}): stdout={stdout} stderr={stderr}", out.status));
    }
    Ok(stdout)
}

#[test]
fn e2e_headless_session_lifecycle_and_termmouse() {
    let runtime_dir = format!("/tmp/nvssh-e2e-{}", std::process::id());
    let _ = std::fs::remove_dir_all(&runtime_dir);
    std::fs::create_dir_all(&runtime_dir).unwrap();

    // 1. Auto-assign id 0
    let out0 = run_sh_with_runtime(&runtime_dir, &remote::build_ensure_script(None, None))
        .expect("create session 0");
    let res0 = remote::parse_ensure_output(&out0).unwrap();
    assert_eq!(res0.action, remote::SessionAction::Created);
    assert_eq!(res0.id, "0");

    // 2. Verify embedded termmouse.nvim is loaded inside the headless nvim
    let tm_check = Command::new("nvim")
        .args([
            "--server",
            &res0.socket_path,
            "--remote-expr",
            "luaeval('type(package.loaded.termmouse) == \"table\" and type(package.loaded.termmouse.toggle) == \"function\"')",
        ])
        .output()
        .expect("check termmouse");
    assert!(tm_check.status.success());
    assert_eq!(String::from_utf8_lossy(&tm_check.stdout).trim(), "true");

    // 3. Auto-assign next free id -> 1
    let out1 = run_sh_with_runtime(&runtime_dir, &remote::build_ensure_script(None, None))
        .expect("create session 1");
    let res1 = remote::parse_ensure_output(&out1).unwrap();
    assert_eq!(res1.action, remote::SessionAction::Created);
    assert_eq!(res1.id, "1");

    // 4. Requesting existing id 0 -> ATTACH
    let out_attach = run_sh_with_runtime(
        &runtime_dir,
        &remote::build_ensure_script(Some("0"), None),
    )
    .expect("attach session 0");
    let res_attach = remote::parse_ensure_output(&out_attach).unwrap();
    assert_eq!(res_attach.action, remote::SessionAction::Attached);
    assert_eq!(res_attach.id, "0");
    assert_eq!(res_attach.socket_path, res0.socket_path);

    // 5. List returns both 0 and 1
    let list_out =
        run_sh_with_runtime(&runtime_dir, &remote::build_list_script()).expect("list sessions");
    let sessions = remote::parse_list_output(&list_out);
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0].id, "0");
    assert_eq!(sessions[1].id, "1");

    // 6. Simulate :qa! on session 0 -> server exits, auto-id reuses 0
    let _ = Command::new("nvim")
        .args(["--server", &res0.socket_path, "--remote-send", ":qa!<CR>"])
        .status();
    std::thread::sleep(std::time::Duration::from_millis(250));

    let list_after_q =
        run_sh_with_runtime(&runtime_dir, &remote::build_list_script()).expect("list after quit");
    let sessions_after_q = remote::parse_list_output(&list_after_q);
    assert_eq!(sessions_after_q.len(), 1);
    assert_eq!(sessions_after_q[0].id, "1");

    // 7. Kill session 1
    let kill_out = run_sh_with_runtime(&runtime_dir, &remote::build_kill_script("1"))
        .expect("kill session 1");
    assert!(kill_out.contains("KILLED\t1"));

    let list_final =
        run_sh_with_runtime(&runtime_dir, &remote::build_list_script()).expect("list final");
    assert!(remote::parse_list_output(&list_final).is_empty());

    let _ = std::fs::remove_dir_all(&runtime_dir);
}
