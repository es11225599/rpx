//! Spawning the cached artifact with inherited stdio (stdout = server only).

use std::path::Path;
use std::process::{Command, Stdio};

pub fn exec_artifact(artifact: &Path, args: &[String]) -> Result<i32, String> {
    let mut cmd = Command::new(artifact);
    cmd.args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let mut child = cmd.spawn().map_err(|e| {
        format!(
            "failed to spawn server artifact {}: {e}",
            artifact.display()
        )
    })?;
    let status = child
        .wait()
        .map_err(|e| format!("waiting for server {} failed: {e}", artifact.display()))?;
    if let Some(code) = status.code() {
        return Ok(code);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return Ok(128 + sig);
        }
    }
    Ok(1)
}
