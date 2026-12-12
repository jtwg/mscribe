//! A small msgpack-RPC client for `nvim --embed`, over its stdin and stdout.
//!
//! Requests are synchronous (Neovim answers in well under a millisecond);
//! notifications (`redraw` batches and mscribe's own `rpcnotify` calls)
//! arrive on a channel, read by a background thread. Neovim's requests of
//! mscribe (`rpcrequest`) are answered on that thread, by a `Handler`, as
//! mscribe's main thread may be waiting on Neovim when they come.

use std::io::{BufReader, BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rmpv::Value;

/// How long a request may take before Neovim is taken to be stuck (it's
/// waiting for more keys and won't answer until they come).
pub const REQUEST_TIMEOUT: Duration = Duration::from_millis(500);

/// A call's error while Neovim waits for mscribe (`Rpc::waiting_on_us`).
pub const WAITING: &str = "Neovim is waiting for mscribe";

/// How long Neovim waits for mscribe before a call gives up on it for now
/// (an answer usually takes microseconds), and how often that's checked.
const WAITING_CHECK: Duration = Duration::from_millis(30);

/// Answers a request from Neovim: its method and arguments.
pub type Handler = Box<dyn FnMut(&str, &[Value]) -> Result<Value, String> + Send>;

pub struct Rpc {
    child: Child,
    stdin: Arc<Mutex<BufWriter<ChildStdin>>>,
    next_id: u32,
    responses: Receiver<(u32, Value, Value)>,
    /// Since when Neovim has been waiting for mscribe to answer one of its
    /// requests, which may take a while (macOS asking the user whether
    /// mscribe may read the clipboard); Neovim answers nothing until then.
    answering: Arc<Mutex<Option<Instant>>>,
    pub notifications: Receiver<(String, Vec<Value>)>,
}

/// Where Neovim is: inside the app (`Contents/Helpers/nvim`, its runtime in
/// `Contents/Resources/nvim/runtime`). Otherwise, run from source (`cargo
/// run`, the tests), the one `scripts/build-neovim.sh` built, as the app
/// has; failing that, or in an app built without it, an `nvim` on the PATH
/// or from Homebrew. The App Store build always has its own
/// (`scripts/app-store.sh` checks).
pub fn locate() -> Option<(PathBuf, Option<PathBuf>)> {
    let exe = std::env::current_exe().ok()?;
    if let Some(contents) = exe.parent().and_then(Path::parent) {
        let bundled = contents.join("Helpers/nvim");
        if bundled.is_file() {
            return Some((bundled, Some(contents.join("Resources/nvim/runtime"))));
        }
    }
    if cfg!(debug_assertions) {
        let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/neovim/nvim/bin/nvim");
        if built.is_file() {
            return Some((built, None));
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
    pub fn start(mut handler: Handler) -> Result<Self, String> {
        let (nvim, runtime) = locate().ok_or("Neovim wasn't found")?;
        let mut command = Command::new(&nvim);
        command
            .args(["--embed", "--clean", "--noplugin", "-n", "-i", "NONE"])
            // Its own runtime files only, from the start: nothing from
            // /etc/xdg/nvim, /usr/local/share/nvim and the like.
            .args(["--cmd", "lua vim.o.runtimepath = vim.env.VIMRUNTIME; vim.o.packpath = vim.env.VIMRUNTIME"])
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
        let stdin = Arc::new(Mutex::new(BufWriter::new(child.stdin.take().ok_or("no stdin")?)));
        let answers = stdin.clone();
        let answering: Arc<Mutex<Option<Instant>>> = Default::default();
        let busy = answering.clone();
        let mut stdout = BufReader::new(child.stdout.take().ok_or("no stdout")?);
        let (rtx, responses) = mpsc::channel();
        let (ntx, notifications) = mpsc::channel();
        std::thread::Builder::new()
            .name("nvim-rpc".into())
            .spawn(move || {
                while let Ok(msg) = rmpv::decode::read_value(&mut stdout) {
                    let Some(a) = msg.as_array() else { continue };
                    match a.first().and_then(Value::as_u64) {
                        Some(0) if a.len() == 4 => {
                            let method = a[2].as_str().unwrap_or("");
                            let args = a[3].as_array().map(Vec::as_slice).unwrap_or_default();
                            *busy.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
                            let (err, result) = match handler(method, args) {
                                Ok(result) => (Value::Nil, result),
                                Err(e) => (Value::from(e), Value::Nil),
                            };
                            let answer = Value::Array(vec![1.into(), a[1].clone(), err, result]);
                            let written = write(&answers, &answer);
                            *busy.lock().unwrap_or_else(|e| e.into_inner()) = None;
                            if written.is_err() {
                                break;
                            }
                        }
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
        Ok(Self { child, stdin, next_id: 0, responses, answering, notifications })
    }

    /// Whether Neovim has been waiting a while for mscribe to answer it
    /// (macOS asking about the clipboard).
    pub fn waiting_on_us(&self) -> bool {
        self.answering
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|since| since.elapsed() >= WAITING_CHECK)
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
        write(&self.stdin, msg)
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
            match self.responses.recv_timeout(left.min(WAITING_CHECK)) {
                // Neovim is waiting on mscribe, which may take a while: it
                // answers once that's done, in its own time.
                Err(RecvTimeoutError::Timeout) if self.waiting_on_us() => return Err(WAITING.into()),
                Err(RecvTimeoutError::Timeout) if !left.is_zero() => continue,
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

fn write(stdin: &Mutex<BufWriter<ChildStdin>>, msg: &Value) -> Result<(), String> {
    let mut stdin = stdin.lock().map_err(|_| "Neovim's input is unusable".to_string())?;
    rmpv::encode::write_value(&mut *stdin, msg).map_err(|e| e.to_string())?;
    stdin.flush().map_err(|e| e.to_string())
}

/// An error from Neovim, `[type, "message"]`, as text.
fn error_text(err: &Value) -> String {
    match err {
        Value::Array(a) => a.get(1).and_then(Value::as_str).unwrap_or("error").to_string(),
        other => other.to_string(),
    }
}
