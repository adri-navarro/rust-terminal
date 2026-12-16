//! Non-interactive SSH remote operations for inspecting VPS Docker Compose stacks
//! and reading / writing remote `.env` files safely.

use crate::servers::domain::{
    Server, ServerInspection, parse_inspection_output, shell_single_quote, ssh_exec_argv,
};
use std::io::Write;
use std::process::{Command, Stdio};

/// Single-connection POSIX shell script that lists all Docker Compose containers (with
/// their project, working_dir, and config_files labels) plus `.env*` files in those directories.
const INSPECT_SCRIPT: &str = r#"printf '===PS===\n'
docker ps -a --format '{{.Names}}	{{.Status}}	{{.Label "com.docker.compose.project"}}	{{.Label "com.docker.compose.project.working_dir"}}	{{.Label "com.docker.compose.project.config_files"}}' 2>/dev/null
ps_rc=$?
if [ $ps_rc -ne 0 ]; then
  echo "docker ps failed (exit $ps_rc)" >&2
  exit $ps_rc
fi
printf '===ENVS===\n'
docker ps -a --format '{{.Label "com.docker.compose.project.working_dir"}}' 2>/dev/null | sort -u | while IFS= read -r d; do
  [ -n "$d" ] && [ -d "$d" ] && find "$d" -maxdepth 1 -type f -name '.env*' 2>/dev/null
done | sort -u
"#;

fn run_ssh(server: &Server, script: &str, stdin_bytes: Option<&[u8]>) -> Result<String, String> {
    let home = dirs::home_dir();
    let argv = ssh_exec_argv(server, script, home.as_deref());
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| "Empty ssh command".to_string())?;

    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin_bytes.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start ssh: {e}"))?;

    if let Some(bytes) = stdin_bytes {
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(bytes)
                .map_err(|e| format!("Failed to send data over ssh: {e}"))?;
        }
    }

    let output = child
        .wait_with_output()
        .map_err(|e| format!("SSH process error: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let msg = if stderr.is_empty() {
            format!("ssh exited with status {}", output.status)
        } else {
            stderr
        };
        return Err(msg);
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Inspects Docker Compose stacks and `.env*` files on `server` in a single SSH call.
pub fn inspect_server(server: &Server) -> Result<ServerInspection, String> {
    let stdout = run_ssh(server, INSPECT_SCRIPT, None)?;
    Ok(parse_inspection_output(&stdout))
}

/// Reads a remote `.env` file over SSH.
pub fn read_remote_env(server: &Server, remote_path: &str) -> Result<String, String> {
    let quoted = shell_single_quote(remote_path);
    let script = format!("cat -- {quoted}");
    run_ssh(server, &script, None)
}

/// Writes `content` to `remote_path` over SSH stdin (never via argv), backing up any
/// existing file to `<path>.bak`, preserving its mode (or `600`), and replacing atomically.
pub fn write_remote_env(server: &Server, remote_path: &str, content: &str) -> Result<(), String> {
    let quoted = shell_single_quote(remote_path);
    let script = format!(
        "p={quoted}\n\
         d=$(dirname -- \"$p\")\n\
         [ -d \"$d\" ] || {{ echo \"Directory not found: $d\" >&2; exit 1; }}\n\
         if [ -f \"$p\" ]; then\n\
           cp -p -- \"$p\" \"${{p}}.bak\" 2>/dev/null || true\n\
           mode=$(stat -c '%a' -- \"$p\" 2>/dev/null || stat -f '%Lp' -- \"$p\" 2>/dev/null || echo 600)\n\
         else\n\
           mode=600\n\
         fi\n\
         tmp=$(mktemp \"${{p}}.tmp.XXXXXX\") || exit 1\n\
         cat > \"$tmp\" || {{ rm -f -- \"$tmp\"; exit 1; }}\n\
         chmod \"$mode\" -- \"$tmp\" 2>/dev/null || chmod 600 -- \"$tmp\"\n\
         mv -f -- \"$tmp\" \"$p\"\n"
    );
    run_ssh(server, &script, Some(content.as_bytes()))?;
    Ok(())
}
