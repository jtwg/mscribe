//! A small msgpack-RPC client for `nvim --embed`, over its stdin and stdout.
//!
//! Requests are synchronous (Neovim answers in well under a millisecond);
//! notifications (`redraw` batches and mscribe's own `rpcnotify` calls)
//! arrive on a channel, read by a background thread.

use std::io::{BufReader, BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use rmpv::Value;

/// How long a request may take before Neovim is taken to be stuck (it's
/// waiting for more keys and won't answer until they come).
pub const REQUEST_TIMEOUT: Duration = Duration::from_millis(500);

pub struct Rpc {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    next_id: u32,
    responses: Receiver<(u32, Value, Value)>,
    pub notifications: Receiver<(String, Vec<Value>)>,
}

/// Where Neovim is: inside the app (`Contents/Helpers/nvim`, its runtime in
/// `Contents/Resources/nvim/runtime`), else, when run from source, `nvim`
/// on the PATH or from Homebrew.
pub fn locate() -> Option<(PathBuf, Option<PathBuf>)> {
    let exe = std::env::current_exe().ok()?;
    if let Some(contents) = exe.parent().and_then(Path::parent) {
        let bundled = contents.join("Helpers/nvim");
        if bundled.is_file() {
            return Some((bundled, Some(contents.join("Resources/nvim/runtime"))));
        }
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain([PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")])
        .map(|dir| dir.join("nvim"))
        .find(|p| p.is_file())
        .map(|p| (p, None))
}

impl Rpc {
    /// Start Neovim with no user configuration, swap, shada or plugins.
    pub fn start() -> Result<Self, String> {
        let (nvim, runtime) = locate().ok_or("Neovim wasn't found")?;
        let mut command = Command::new(&nvim);
        command
            .args(["--embed", "--clean", "--noplugin", "-n", "-i", "NONE"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            // Nothing from the user's shell setup changes how it behaves.
            .env_remove("VIMINIT")
            .env_remove("MYVIMRC")
            .env_remove("NVIM_APPNAME");
        if let Some(runtime) = runtime {
            command.env("VIMRUNTIME", runtime);
        }
        let mut child = command.spawn().map_err(|e| format!("Couldn't start Neovim: {e}"))?;
        let stdin = BufWriter::new(child.stdin.take().ok_or("no stdin")?);
        let mut stdout = BufReader::new(child.stdout.take().ok_or("no stdout")?);
        let (rtx, responses) = mpsc::channel();
        let (ntx, notifications) = mpsc::channel();
        std::thread::Builder::new()
            .name("nvim-rpc".into())
            .spawn(move || {
                while let Ok(msg) = rmpv::decode::read_value(&mut stdout) {
                    let Some(a) = msg.as_array() else { continue };
                    match a.first().and_then(Value::as_u64) {
                        Some(1) if a.len() == 4 => {
                            let id = a[1].as_u64().unwrap_or(0) as u32;
                            if rtx.send((id, a[2].clone(), a[3].clone())).is_err() {
                                break;
                            }
                        }
                        Some(2) if a.len() == 3 => {
                            let name = a[1].as_str().unwrap_or("").to_string();
                            let args = a[2].as_array().cloned().unwrap_or_default();
                            if ntx.send((name, args)).is_err() {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { child, stdin, next_id: 0, responses, notifications })
    }

    /// Whether Neovim is still running.
    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Kill Neovim, as a crash would.
    #[cfg(test)]
    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn send(&mut self, msg: &Value) -> Result<(), String> {
        rmpv::encode::write_value(&mut self.stdin, msg).map_err(|e| e.to_string())?;
        self.stdin.flush().map_err(|e| e.to_string())
    }

    /// Call `method` and wait for its answer, at most `REQUEST_TIMEOUT`.
    pub fn call(&mut self, method: &str, args: Vec<Value>) -> Result<Value, String> {
        self.call_within(method, args, REQUEST_TIMEOUT)
    }

    /// As `call`, waiting at most `timeout`.
    pub fn call_within(&mut self, method: &str, args: Vec<Value>, timeout: Duration) -> Result<Value, String> {
        self.next_id = self.next_id.wrapping_add(1);
        let id = self.next_id;
        self.send(&Value::Array(vec![0.into(), id.into(), method.into(), Value::Array(args)]))?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.responses.recv_timeout(left) {
                // An answer to an earlier call that timed out: skip it.
                Ok((got, _, _)) if got != id => continue,
                Ok((_, err, result)) if err.is_nil() => return Ok(result),
                Ok((_, err, _)) => return Err(error_text(&err)),
                Err(RecvTimeoutError::Timeout) => return Err(format!("Neovim didn't answer {method}")),
                Err(RecvTimeoutError::Disconnected) => return Err("Neovim stopped".into()),
            }
        }
    }

    /// Run Lua in Neovim and return its result.
    pub fn lua(&mut self, code: &str, args: Vec<Value>) -> Result<Value, String> {
        self.call("nvim_exec_lua", vec![code.into(), Value::Array(args)])
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// An error from Neovim, `[type, "message"]`, as text.
fn error_text(err: &Value) -> String {
    match err {
        Value::Array(a) => a.get(1).and_then(Value::as_str).unwrap_or("error").to_string(),
        other => other.to_string(),
    }
}
