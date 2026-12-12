//! Vim, by way of a real Neovim (`nvim --embed`), one for the whole app.
//!
//! Each document has its own Neovim buffer. While Vim is on, every key goes
//! to Neovim, Insert mode included (so `.` and macros repeat typing too),
//! and what Neovim makes of it comes back: the buffer's text, the cursor,
//! the mode, the Visual selection, the command line and messages. The
//! editor shows that; it stays read-only, so the two never disagree.
//!
//! Writing, quitting, splitting, Ctrl-W and opening links are passed to
//! mscribe (`:w` is mscribe's save, and `:w` to any other file is refused;
//! `:q` closes the tab, as ⌘W; `gx` follows a link by mscribe's rules), and
//! its window can't show another buffer (`gf`, `:e`, `:bn`). It has no user
//! configuration, runtime files but its own, swap file, history file,
//! modelines or server socket, so neither a document nor another program
//! can make it do anything. It's otherwise a whole Neovim: what the user
//! types can run shell commands (`:!`) or read files (`:r`), with mscribe's
//! own access (inside its sandbox, in the App Store build).
//!
//! The clipboard is read only when Neovim pastes from it, and not when what's
//! on it is marked concealed or transient (a password manager's).

pub mod rpc;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rmpv::Value;

use rpc::Rpc;

/// Lines `first..last` (from 0, `last` exclusive) of a buffer became
/// `lines`, as Neovim reports a change.
#[derive(Clone, Debug, PartialEq)]
pub struct LineEdit {
    pub first: usize,
    pub last: usize,
    pub lines: Vec<String>,
}

/// How a buffer's text changed after a key.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// The lines that changed, in order (most keys). `eol`: whether the
    /// text ends with a line break, which they don't change.
    Lines { edits: Vec<LineEdit>, eol: bool },
    /// The whole text, when going by lines would be slower or unsure.
    Text(String),
}

/// More line changes than this from one key, and the whole text comes
/// instead (`:g/…/d` on a long document, say).
const MAX_LINE_EDITS: usize = 100;

/// Where `edit` lands in a text with `lines` lines (as Neovim counts them)
/// and `len` bytes, ending in a line break if `eol`; `line_start(k)` is
/// where line `k` starts, for `k < lines`. The byte range to replace, and
/// with what.
pub fn edit_range(
    edit: &LineEdit,
    len: usize,
    lines: usize,
    eol: bool,
    line_start: impl Fn(usize) -> usize,
) -> (std::ops::Range<usize>, String) {
    // Think of the text as if it always ended in a line break, so every
    // line, the last too, is its text and a line break.
    let virtual_len = if eol { len } else { len + 1 };
    let start = |k: usize| if k >= lines { virtual_len } else { line_start(k) };
    let (a, b) = (start(edit.first), start(edit.last.max(edit.first)));
    // Every line deleted leaves one, empty (Neovim reports no lines).
    let empty = [String::new()];
    let new_lines = if edit.lines.is_empty() && edit.first == 0 && edit.last >= lines { &empty[..] } else { &edit.lines[..] };
    let mut with = String::new();
    for line in new_lines {
        with.push_str(line);
        with.push('\n');
    }
    if eol || b < virtual_len {
        return (a..b, with);
    }
    // Up to the end of a text with no final line break: that line break
    // isn't there to replace, so leave it off the new text too.
    if !with.is_empty() {
        with.pop();
        if a > len {
            // Lines added after the last.
            return (len..len, format!("\n{with}"));
        }
        (a..len, with)
    } else {
        // Lines deleted to the end: the line break before them goes too.
        (a.saturating_sub(1)..len, with)
    }
}

/// Neovim's state after a key, as the editor needs it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub mode: Mode,
    /// Waiting for more keys before it can answer (an operator, `"`, `f`…):
    /// the rest of the state is from before.
    pub blocking: bool,
    /// The cursor, as a line (from 0) and a byte column.
    pub cursor: (usize, usize),
    /// Visual mode's selection: per line, (line, start byte, end byte
    /// exclusive); `None` for the end means to the end of the line.
    pub visual: Vec<(usize, usize, Option<usize>)>,
    /// How the buffer's text changed, if it did.
    pub change: Option<Change>,
    /// The line (from 0) at the top of Neovim's window.
    pub top: usize,
    /// The buffer became a terminal (`jobstart(…, {term = true})`) and is no
    /// use: mscribe ignores what happened to it and makes another.
    pub lost: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
    Replace,
    Visual,
    VisualLine,
    VisualBlock,
    /// Typing a `:` command or a `/` search.
    CommandLine,
}

impl Mode {
    pub fn from_nvim(m: &str) -> Self {
        match m.as_bytes().first() {
            Some(b'i') => Mode::Insert,
            Some(b'R') => Mode::Replace,
            Some(b'v') => Mode::Visual,
            Some(b'V') => Mode::VisualLine,
            Some(0x16) => Mode::VisualBlock,
            Some(b'c') => Mode::CommandLine,
            _ => Mode::Normal,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::Normal | Mode::CommandLine => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Replace => "REPLACE",
            Mode::Visual => "VISUAL",
            Mode::VisualLine => "V-LINE",
            Mode::VisualBlock => "V-BLOCK",
        }
    }

    pub fn is_visual(self) -> bool {
        matches!(self, Mode::Visual | Mode::VisualLine | Mode::VisualBlock)
    }

    /// Typing goes in at the cursor (a bar, not a block).
    /// Whether keys type text: Insert, Replace, the command line.
    pub fn takes_text(self) -> bool {
        self.is_typing() || self == Mode::CommandLine
    }

    pub fn is_typing(self) -> bool {
        matches!(self, Mode::Insert | Mode::Replace)
    }
}

/// What Neovim asked mscribe to do (see `SETUP`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Save,
    Quit,
    ForceQuit,
    SaveQuit,
    FocusLeft,
    FocusRight,
    FocusOther,
    SplitRight,
    /// A split above and below, which mscribe doesn't do.
    SplitBelow,
    /// A write somewhere other than the document's own file.
    RefusedWrite,
    /// `:terminal`, or a terminal opened some other way and stopped.
    NoTerminal,
    /// `gx` (or `:Open`, `vim.ui.open`): open this link as a click in the
    /// preview does, by mscribe's rules for links.
    OpenLink(String),
}

/// The command line, messages and pending keys, as Neovim last drew them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Screen {
    /// The `:` or `/` line: its first character, its text, and the cursor
    /// (a byte offset in the text).
    pub cmdline: Option<(String, String, usize)>,
    pub message: Option<String>,
    /// Keys typed so far for an unfinished command (`2d`, `"a`).
    pub showcmd: String,
    /// "recording @a" while a macro is recorded.
    pub recording: Option<String>,
}

/// One Neovim for the app.
pub struct Session {
    rpc: Rpc,
    /// Bumped when Neovim is restarted: buffers from before are gone.
    pub generation: u64,
    pub screen: Screen,
    requests: Vec<(i64, Request)>,
    mode: Mode,
    /// Whether Neovim was last left waiting for more keys.
    blocking: bool,
    /// The buffer keys last went to.
    current: Option<i64>,
    /// The screen's size, in columns and lines.
    width: u64,
    rows: u64,
    /// What Neovim copied to the clipboard (`"+y`), for mscribe to put
    /// there; until then, what Neovim pastes from it.
    copied: Arc<Mutex<Option<String>>>,
    /// Whether plain yanks, deletes and puts use the clipboard.
    unnamed: bool,
    /// Each buffer's line changes not yet read, and whether its text ends
    /// with a line break, as last read.
    edits: std::collections::HashMap<i64, Vec<LineEdit>>,
    eol: std::collections::HashMap<i64, bool>,
    /// Buffers whose changes went unreported: their whole text comes next.
    stale: std::collections::HashSet<i64>,
}

/// How long to wait for Neovim to finish with keys before taking it that
/// it wants more (it answers in well under a millisecond otherwise).
const SETTLE_WAIT: Duration = Duration::from_millis(15);

/// Each start of Neovim gets a new generation, across restarts.
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Reads the clipboard's text, for Neovim to paste; `None` if there's none
/// or it isn't to be read. Called on the RPC thread.
pub type ReadClipboard = Arc<dyn Fn() -> Option<String> + Send + Sync>;

/// Lua run once at start: options, and the hooks that pass writes, quits,
/// splits and Ctrl-W to mscribe (as `rpcnotify(chan, "mscribe", action)`).
const SETUP: &str = r#"
local chan = ...
-- No server socket (Neovim opens one even when embedded): only mscribe,
-- over stdin and stdout, can talk to it.
for _, address in ipairs(vim.fn.serverlist()) do vim.fn.serverstop(address) end
local o = vim.o
o.swapfile = false; o.backup = false; o.writebackup = false; o.undofile = false
o.modeline = false; o.exrc = false; o.secure = true
o.wrap = false; o.showcmd = true; o.ruler = false; o.more = false
o.belloff = 'all'; o.shortmess = o.shortmess .. 'IcFsW'
o.mouse = ''; o.autoread = false
-- Tabs as the editor has them: stops 2 columns apart, and the Tab key
-- types spaces (Ctrl-V Tab, a tab).
o.shiftwidth = 2; o.tabstop = 2; o.softtabstop = 0; o.expandtab = true; o.fixendofline = false
o.undolevels = 1000; o.hlsearch = false; o.incsearch = true
-- The window is the whole screen, sized to the lines the editor shows (no
-- status line or command line rows), and scrolls only when it must, as
-- the editor does.
o.laststatus = 0; o.cmdheight = 0; o.scrolloff = 0; o.sidescrolloff = 0

local function tell(action) vim.rpcnotify(chan, 'mscribe', action, vim.api.nvim_get_current_buf()) end

-- The + and * registers are the macOS clipboard, and with 'unnamedplus'
-- (a setting, Session::use_clipboard) so are plain yanks, deletes and
-- puts: mscribe gives Neovim the clipboard's text when it pastes, and puts
-- what's copied on it.
local function copy(lines, regtype) vim.rpcrequest(chan, 'copy', lines, regtype) end
local function paste() return vim.rpcrequest(chan, 'paste') end
vim.g.clipboard = {
  name = 'mscribe',
  copy = { ['+'] = copy, ['*'] = copy },
  paste = { ['+'] = paste, ['*'] = paste },
  cache_enabled = 0,
}

-- Writing the document is mscribe's save; any other write is refused.
vim.api.nvim_create_autocmd({ 'BufWriteCmd', 'FileWriteCmd', 'FileAppendCmd' }, {
  callback = function(a)
    local whole = a.event == 'BufWriteCmd'
    local own = vim.api.nvim_buf_get_name(a.buf)
    if whole and (a.match == own or a.match == '') then tell('save') else tell('refused_write') end
  end,
})

-- Commands that would quit Neovim, write, or split go to mscribe instead.
local actions = {
  w = 'save', write = 'save', up = 'save', update = 'save',
  q = 'quit', quit = 'quit', clo = 'quit', close = 'quit',
  ['q!'] = 'force_quit', ['quit!'] = 'force_quit', ['clo!'] = 'force_quit', ['close!'] = 'force_quit',
  wq = 'save_quit', x = 'save_quit', xi = 'save_quit', xit = 'save_quit', exi = 'save_quit', exit = 'save_quit',
  qa = 'quit', qall = 'quit', quita = 'quit', quitall = 'quit', cq = 'quit',
  ['qa!'] = 'force_quit', ['qall!'] = 'force_quit', ['quitall!'] = 'force_quit',
  wqa = 'save_quit', wqall = 'save_quit', xa = 'save_quit', xall = 'save_quit',
  vs = 'split', vsplit = 'split', vne = 'split', vnew = 'split',
  sp = 'split_below', split = 'split_below', new = 'split_below',
  on = 'none', only = 'none',
}
-- No terminal: mscribe has nowhere to show one. :terminal (after any
-- modifiers, as :vert ter) says so, and a terminal opened some other way
-- (jobstart with term) has its program stopped at once.
local modifiers = {}
for _, m in ipairs({ 'vert', 'vertical', 'hor', 'horizontal', 'tab', 'bo', 'botright', 'to', 'topleft',
  'abo', 'aboveleft', 'bel', 'belowright', 'lefta', 'leftabove', 'rightb', 'rightbelow', 'sil', 'silent',
  'sil!', 'silent!', 'uns', 'unsilent', 'keepa', 'keepalt', 'noa', 'noautocmd', 'conf', 'confirm' }) do
  modifiers[m] = true
end
local function is_terminal(line)
  for word in line:gmatch('[^%s:]+') do
    if not modifiers[word] then
      local cmd = word:match('^(%a+)!?$')
      return cmd ~= nil and #cmd >= 3 and ('terminal'):sub(1, #cmd) == cmd
    end
  end
  return false
end
_G.mscribe_doc = 0
vim.api.nvim_create_autocmd('TermOpen', {
  callback = function(a)
    -- Killed outright by its process ID (known from the start), and its
    -- process group: jobstop alone can miss a program still starting up.
    local job = vim.bo[a.buf].channel
    local ok, pid = pcall(vim.fn.jobpid, job)
    if ok and type(pid) == 'number' and pid > 0 then
      pcall(vim.uv.kill, pid, 'sigkill')
      pcall(vim.uv.kill, -pid, 'sigkill')
    end
    pcall(vim.fn.jobstop, job)
    local doc = _G.mscribe_doc
    vim.schedule(function() vim.rpcnotify(chan, 'mscribe', 'no_terminal', doc) end)
  end,
})
-- Opening what's under the cursor (gx, :Open, anything calling
-- vim.ui.open) is mscribe's link handling, as a click in the preview: apps
-- and scripts only shown in Finder, other kinds of link asked about first.
-- Neovim opens nothing itself.
vim.ui.open = function(target)
  vim.rpcnotify(chan, 'mscribe', 'open_link', _G.mscribe_doc, tostring(target or ''))
  return nil, nil
end

vim.keymap.set('c', '<CR>', function()
  if vim.fn.getcmdtype() ~= ':' then return '<CR>' end
  local line = vim.trim(vim.fn.getcmdline())
  local key = line:gsub('^(%a+!?)%s*$', '%1')
  local bang_save = line:match('^(%a+)!$')
  local action = actions[key] or (bang_save and actions[bang_save] == 'save' and 'save') or nil
  if is_terminal(line) then action = 'no_terminal' end
  if not action then return '<CR>' end
  vim.fn.histadd(':', line)
  if action ~= 'none' then vim.schedule(function() tell(action) end) end
  return '<C-u><C-c>'
end, { expr = true })

for lhs, action in pairs({ ZZ = 'save_quit', ZQ = 'force_quit' }) do
  vim.keymap.set('n', lhs, function() tell(action) end)
end
for _, k in ipairs({ 'h', '<C-h>', '<Left>' }) do vim.keymap.set('n', '<C-w>' .. k, function() tell('focus_left') end) end
for _, k in ipairs({ 'l', '<C-l>', '<Right>' }) do vim.keymap.set('n', '<C-w>' .. k, function() tell('focus_right') end) end
for _, k in ipairs({ 'w', 'W', 'p', '<C-w>', '<C-p>' }) do vim.keymap.set('n', '<C-w>' .. k, function() tell('focus_other') end) end
for _, k in ipairs({ 'v', '<C-v>' }) do vim.keymap.set('n', '<C-w>' .. k, function() tell('split') end) end
-- mscribe splits side by side only.
for _, k in ipairs({ 's', 'S', '<C-s>', 'n', '<C-n>' }) do vim.keymap.set('n', '<C-w>' .. k, function() tell('split_below') end) end

-- Show buffer `buf` in the one window, which can't then switch to another.
function _G.mscribe_show(buf)
  _G.mscribe_doc = buf
  if #vim.api.nvim_list_tabpages() > 1 then vim.cmd('silent! tabonly!') end
  if #vim.api.nvim_list_wins() > 1 then vim.cmd('silent! only!') end
  local win = vim.api.nvim_get_current_win()
  if vim.api.nvim_win_get_buf(win) ~= buf then
    vim.wo[win].winfixbuf = false
    vim.api.nvim_win_set_buf(win, buf)
  end
  vim.wo[win].winfixbuf = true
  vim.wo[win].wrap = false
end

-- The state after a key: changedtick, cursor, mode and Visual regions.
function _G.mscribe_state(buf)
  if vim.bo[buf].buftype == 'terminal' then return false end
  mscribe_show(buf)
  local cur = vim.api.nvim_win_get_cursor(0)
  local mode = vim.api.nvim_get_mode().mode
  local regions = {}
  local m = mode:sub(1, 1)
  if m == 'v' or m == 'V' or m == '\22' then
    local ok, list = pcall(vim.fn.getregionpos, vim.fn.getpos('v'), vim.fn.getpos('.'), { type = m, eol = true })
    if ok then
      for _, r in ipairs(list) do
        -- [line, start col, end col] from 1; end col 0 or past the end = to the line's end.
        table.insert(regions, { r[1][2], r[1][3], r[2][3] })
      end
    end
  end
  return { vim.api.nvim_buf_get_changedtick(buf), cur[1], cur[2], mode, regions, vim.fn.line('w0'), vim.bo[buf].endofline }
end
"#;

/// Neovim's clipboard requests: `copy` (what's copied, kept for mscribe to
/// put on the clipboard) and `paste` (what's copied and not yet on the
/// clipboard, else the clipboard's text).
fn clipboard_handler(copied: Arc<Mutex<Option<String>>>, read: ReadClipboard) -> rpc::Handler {
    Box::new(move |method, args| match method {
        "copy" => {
            let lines: Vec<&str> = args
                .first()
                .and_then(Value::as_array)
                .map(|l| l.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let linewise = args.get(1).and_then(Value::as_str).is_some_and(|t| t.starts_with('V'));
            // Lines come with an empty one at the end (the last line
            // break), or not, depending on how they were copied.
            let mut text = lines.join("\n");
            if linewise && !text.ends_with('\n') {
                text.push('\n');
            }
            *copied.lock().map_err(|_| "unusable")? = Some(text);
            Ok(Value::Nil)
        }
        "paste" => {
            let pending = copied.lock().map_err(|_| "unusable")?.clone();
            Ok(clipboard_lines(&pending.or_else(|| read()).unwrap_or_default()))
        }
        _ => Err(format!("mscribe has no {method}")),
    })
}

/// Text as a clipboard provider gives it: `[lines, regtype]`. Text ending
/// in a line break pastes as lines.
fn clipboard_lines(text: &str) -> Value {
    let unix = text.replace("\r\n", "\n");
    let (body, regtype) = match unix.strip_suffix('\n') {
        Some(body) => (body, "V"),
        None => (unix.as_str(), "v"),
    };
    let lines: Vec<Value> = body.split('\n').map(Value::from).collect();
    Value::Array(vec![Value::Array(lines), regtype.into()])
}

impl Session {
    pub fn start(width: u64, height: u64, read_clipboard: ReadClipboard) -> Result<Self, String> {
        let copied: Arc<Mutex<Option<String>>> = Default::default();
        let mut rpc = Rpc::start(clipboard_handler(copied.clone(), read_clipboard))?;
        // Its first answer can be slow: a cold start, on a slow Mac.
        let info = rpc.call_within("nvim_get_api_info", vec![], Duration::from_secs(10))?;
        let chan = info.as_array().and_then(|a| a.first()).cloned().unwrap_or(Value::from(0));
        // Attach as a UI that draws its own command line and messages, so
        // Neovim sends them as events instead of drawing them on a screen.
        let opts = Value::Map(vec![
            ("ext_linegrid".into(), true.into()),
            ("ext_cmdline".into(), true.into()),
            ("ext_messages".into(), true.into()),
            ("ext_popupmenu".into(), true.into()),
            ("ext_tabline".into(), true.into()),
        ]);
        rpc.call("nvim_ui_attach", vec![width.max(20).into(), height.max(5).into(), opts])?;
        rpc.lua(SETUP, vec![chan])?;
        let generation = GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let mut session = Self {
            rpc,
            generation,
            screen: Screen::default(),
            requests: Vec::new(),
            mode: Mode::Normal,
            blocking: false,
            current: None,
            width: width.max(20),
            rows: height.max(5),
            copied,
            unnamed: false,
            edits: Default::default(),
            eol: Default::default(),
            stale: Default::default(),
        };
        session.drain(Duration::ZERO);
        Ok(session)
    }

    pub fn alive(&mut self) -> bool {
        self.rpc.alive()
    }

    /// Whether Neovim is waiting for mscribe (macOS asking whether mscribe
    /// may read the clipboard): calls fail with `rpc::WAITING` until then.
    pub fn waiting_on_us(&self) -> bool {
        self.rpc.waiting_on_us()
    }

    #[cfg(test)]
    pub fn kill(&mut self) {
        self.rpc.kill();
    }

    /// A new buffer holding `text`, for a document at `file` (named so
    /// Ctrl-G shows it; writes go to mscribe all the same).
    pub fn create_buffer(&mut self, text: &str, file: Option<&std::path::Path>) -> Result<i64, String> {
        let buf = self.rpc.call("nvim_create_buf", vec![true.into(), false.into()])?;
        let id = buf.as_i64().or_else(|| ext_handle(&buf)).ok_or("no buffer")?;
        let name = file.map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        self.rpc.lua(
            "local b, name = ...
             vim.bo[b].buftype = 'acwrite'; vim.bo[b].swapfile = false; vim.bo[b].undolevels = 1000
             if name ~= '' then pcall(vim.api.nvim_buf_set_name, b, name) end",
            vec![buffer(id), name.into()],
        )?;
        self.set_text(id, text)?;
        // Report its changes, line by line.
        self.rpc.call("nvim_buf_attach", vec![buffer(id), false.into(), Value::Map(vec![])])?;
        Ok(id)
    }

    pub fn delete_buffer(&mut self, buf: i64) {
        self.edits.remove(&buf);
        self.eol.remove(&buf);
        self.stale.remove(&buf);
        let _ = self.rpc.call("nvim_buf_delete", vec![buffer(buf), Value::Map(vec![("force".into(), true.into())])]);
    }

    pub fn rename_buffer(&mut self, buf: i64, file: Option<&std::path::Path>) {
        let name = file.map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let _ = self.rpc.lua("pcall(vim.api.nvim_buf_set_name, ...)", vec![buffer(buf), name.into()]);
    }

    /// Replace the buffer's text (changed outside Vim: loaded, reloaded
    /// from disk, Find and Replace). Undoable in Neovim, as one change.
    pub fn set_text(&mut self, buf: i64, text: &str) -> Result<(), String> {
        let (lines, eol) = to_lines(text);
        self.rpc.lua(
            "local b, lines, eol = ...
             vim.api.nvim_buf_set_lines(b, 0, -1, false, lines)
             vim.bo[b].endofline = eol",
            vec![buffer(buf), Value::Array(lines.into_iter().map(Value::from).collect()), eol.into()],
        )?;
        // Its line changes are mscribe's own: forget them.
        self.drain(Duration::ZERO);
        self.edits.remove(&buf);
        self.stale.remove(&buf);
        self.eol.insert(buf, eol);
        Ok(())
    }

    /// Whether keys last went to buffer `buf`.
    pub fn is_current(&self, buf: i64) -> bool {
        self.current == Some(buf)
    }

    /// The `:` and `/` history together.
    #[cfg(test)]
    pub fn history(&mut self) -> Vec<String> {
        let v = self.rpc.lua(
            "local all = {}
             for _, kind in ipairs({ ':', '/' }) do
               for i = 1, vim.fn.histnr(kind) do
                 local e = vim.fn.histget(kind, i)
                 if e ~= '' then table.insert(all, e) end
               end
             end
             return all",
            vec![],
        );
        v.ok().and_then(|v| v.as_array().map(|a| a.iter().filter_map(|e| e.as_str().map(String::from)).collect())).unwrap_or_default()
    }

    /// Clear the `:` and `/` history.
    /// The `:` and `/` history, oldest first: the newest `keep` of each.
    pub fn history_lists(&mut self, keep: usize) -> Result<(Vec<String>, Vec<String>), String> {
        let v = self.rpc.lua(
            "local keep = ...
             local function list(kind)
               local all, n = {}, vim.fn.histnr(kind)
               for i = math.max(1, n - keep * 4), n do
                 local e = vim.fn.histget(kind, i)
                 if e ~= '' then table.insert(all, e) end
               end
               return { unpack(all, math.max(1, #all - keep + 1)) }
             end
             return { list(':'), list('/') }",
            vec![(keep as u64).into()],
        )?;
        let list = |i: usize| -> Vec<String> {
            v.as_array()
                .and_then(|a| a.get(i))
                .and_then(Value::as_array)
                .map(|l| l.iter().filter_map(|e| e.as_str().map(String::from)).collect())
                .unwrap_or_default()
        };
        Ok((list(0), list(1)))
    }

    /// Add to the `:` and `/` history, oldest first (from an earlier launch).
    pub fn add_history(&mut self, ex: &[String], search: &[String]) -> Result<(), String> {
        let list = |l: &[String]| Value::Array(l.iter().map(|e| Value::from(e.as_str())).collect());
        self.rpc.lua(
            "local ex, search = ...
             for _, e in ipairs(ex) do vim.fn.histadd(':', e) end
             for _, e in ipairs(search) do vim.fn.histadd('/', e) end",
            vec![list(ex), list(search)],
        )?;
        Ok(())
    }

    pub fn forget_history(&mut self) {
        let _ = self.rpc.lua("vim.fn.histdel(':'); vim.fn.histdel('/')", vec![]);
    }

    /// Ready buffer `buf` for keys. Neovim has one mode for all buffers, so
    /// moving to another document first ends whatever the last one was in
    /// the middle of (Insert mode, a half-typed command), as leaving a
    /// window in Vim would. Then put the cursor at `line` (from 0), byte
    /// `col`, and mark the buffer saved or not.
    /// `view` is the editor's: the line at its top (from 0) and how many
    /// lines it shows. Neovim's window takes the same, so `H`, `L`, Ctrl-D,
    /// `zz` and the rest work on what's on screen. As when Vim scrolls, a
    /// cursor out of view moves into it.
    pub fn prepare(
        &mut self,
        buf: i64,
        cursor: Option<(usize, usize)>,
        modified: Option<bool>,
        view: Option<(usize, usize)>,
    ) -> Result<(), String> {
        if self.current != Some(buf) && (self.blocking || self.mode != Mode::Normal) {
            self.rpc.call("nvim_input", vec!["<C-\\><C-n>".into()])?;
            self.settle();
            self.screen = Screen::default();
            self.mode = Mode::Normal;
            self.blocking = false;
        }
        self.current = Some(buf);
        // Not in the middle of a command.
        let view = view.filter(|_| !self.blocking);
        if let Some((_, rows)) = view {
            let rows = (rows as u64).clamp(2, 1000);
            if rows != self.rows {
                self.rpc.call("nvim_ui_try_resize", vec![self.width.into(), rows.into()])?;
                self.rows = rows;
            }
        }
        let (line, col) = cursor.map_or((0, 0), |(l, c)| (l + 1, c));
        let top = view.map_or(0, |(top, _)| top + 1);
        self.rpc.lua(
            "local b, line, col, modified, top = ...
             mscribe_show(b)
             if line > 0 then pcall(vim.api.nvim_win_set_cursor, 0, { line, col }) end
             if modified ~= nil then vim.bo[b].modified = modified end
             if top > 0 then
               local last = vim.api.nvim_buf_line_count(b)
               top = math.min(top, last)
               vim.fn.winrestview({ topline = top })
               local bottom = math.min(top + vim.api.nvim_win_get_height(0) - 1, last)
               local now = vim.fn.line('.')
               if now < top then vim.fn.cursor(top, 0) elseif now > bottom then vim.fn.cursor(bottom, 0) end
             end",
            vec![buffer(buf), line.into(), col.into(), modified.map_or(Value::Nil, Value::from), top.into()],
        )?;
        Ok(())
    }

    /// Start Visual mode in buffer `buf` from `anchor` to `head` (line from
    /// 0, byte column; both selected): a selection made with the mouse.
    /// Whatever Neovim was in the middle of ends first.
    pub fn select(&mut self, buf: i64, anchor: (usize, usize), head: (usize, usize)) -> Result<(), String> {
        if self.blocking || self.mode != Mode::Normal {
            self.rpc.call("nvim_input", vec!["<C-\\><C-n>".into()])?;
            self.settle();
            self.screen = Screen::default();
            self.mode = Mode::Normal;
            self.blocking = false;
        }
        self.current = Some(buf);
        let put = "local b, line, col = ...
                   mscribe_show(b)
                   pcall(vim.api.nvim_win_set_cursor, 0, { line, col })";
        self.rpc.lua(put, vec![buffer(buf), (anchor.0 as u64 + 1).into(), (anchor.1 as u64).into()])?;
        self.rpc.call("nvim_input", vec!["v".into()])?;
        self.settle();
        self.rpc.lua(put, vec![buffer(buf), (head.0 as u64 + 1).into(), (head.1 as u64).into()])?;
        self.mode = Mode::Visual;
        Ok(())
    }

    /// Type `keys` (Neovim's notation: `<Esc>`, `<C-v>`, `<lt>`) into
    /// buffer `buf`, then read back what changed. `tick` is the changedtick
    /// last seen; the text comes back only if it moved on.
    pub fn input(&mut self, buf: i64, keys: &str, tick: &mut u64) -> Result<State, String> {
        self.screen.message = None;
        self.rpc.call("nvim_input", vec![keys.into()])?;
        self.settle();
        self.read_state(buf, tick)
    }

    /// Wait until Neovim has dealt with the keys just sent. `nvim_input`
    /// doesn't wait, and the fast `nvim_get_mode` can answer before the
    /// keys are handled; an ordinary request is queued behind them. If it
    /// isn't answered soon, Neovim is waiting for more keys (after `d`,
    /// say), which `nvim_get_mode` then reports.
    fn settle(&mut self) {
        let done = self.rpc.call_within("nvim_eval", vec!["0".into()], SETTLE_WAIT).is_ok();
        // Its drawing (the command line, messages) comes just before.
        self.drain(if done { Duration::ZERO } else { Duration::from_millis(5) });
    }

    /// Paste `text` as if typed, in any mode (⌘V).
    pub fn paste(&mut self, buf: i64, text: &str, tick: &mut u64) -> Result<State, String> {
        self.screen.message = None;
        self.rpc.call("nvim_paste", vec![text.into(), true.into(), (-1).into()])?;
        self.settle();
        self.read_state(buf, tick)
    }

    fn read_state(&mut self, buf: i64, tick: &mut u64) -> Result<State, String> {
        let mode = self.rpc.call("nvim_get_mode", vec![])?;
        let get = |k: &str| mode.as_map().and_then(|m| m.iter().find(|(key, _)| key.as_str() == Some(k)).map(|e| e.1.clone()));
        let name = get("mode").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
        let blocking = get("blocking").and_then(|v| v.as_bool()).unwrap_or(false);
        self.mode = Mode::from_nvim(&name);
        // "no…": an operator waiting for its motion (Neovim still answers
        // requests then, so it isn't "blocking").
        self.blocking = blocking || self.mode == Mode::CommandLine || name.starts_with("no");
        if self.blocking {
            return Ok(State { mode: self.mode, blocking: true, ..State::default() });
        }
        let s = self.rpc.lua("return mscribe_state(...)", vec![buffer(buf)])?;
        if s == Value::Boolean(false) {
            self.drain(Duration::ZERO);
            self.edits.remove(&buf);
            return Ok(State { mode: self.mode, lost: true, ..State::default() });
        }
        let a = s.as_array().ok_or("bad state")?;
        let new_tick = a.first().and_then(Value::as_u64).unwrap_or(0);
        let line = a.get(1).and_then(Value::as_u64).unwrap_or(1).saturating_sub(1) as usize;
        let col = a.get(2).and_then(Value::as_u64).unwrap_or(0) as usize;
        let mode = Mode::from_nvim(a.get(3).and_then(Value::as_str).unwrap_or("n"));
        let visual = a
            .get(4)
            .and_then(Value::as_array)
            .map(|rs| {
                rs.iter()
                    .filter_map(|r| {
                        let r = r.as_array()?;
                        let l = r.first()?.as_u64()?.saturating_sub(1) as usize;
                        let c1 = r.get(1)?.as_u64()?.saturating_sub(1) as usize;
                        let c2 = r.get(2)?.as_u64()?;
                        Some((l, c1, (c2 > 0 && c2 < i32::MAX as u64).then_some(c2 as usize)))
                    })
                    .collect()
            })
            .unwrap_or_default();
        // The line changes are in by now: Neovim sends them as it makes
        // them, before answering.
        self.drain(Duration::ZERO);
        let eol = a.get(6).and_then(Value::as_bool).unwrap_or(false);
        let edits = self.edits.remove(&buf).unwrap_or_default();
        let change = if new_tick != *tick {
            *tick = new_tick;
            let was_eol = self.eol.insert(buf, eol);
            if self.stale.remove(&buf) || was_eol != Some(eol) || edits.len() > MAX_LINE_EDITS {
                Some(Change::Text(self.text(buf)?))
            } else if edits.is_empty() {
                None
            } else {
                Some(Change::Lines { edits, eol })
            }
        } else {
            None
        };
        self.mode = mode;
        let top = a.get(5).and_then(Value::as_u64).unwrap_or(1).saturating_sub(1) as usize;
        Ok(State { mode, blocking: false, cursor: (line, col), visual, change, top, lost: false })
    }

    /// The buffer's whole text.
    pub fn text(&mut self, buf: i64) -> Result<String, String> {
        let v = self.rpc.lua(
            "local b = ...
             return { vim.api.nvim_buf_get_lines(b, 0, -1, false), vim.bo[b].endofline }",
            vec![buffer(buf)],
        )?;
        let a = v.as_array().ok_or("bad lines")?;
        let lines: Vec<&str> =
            a.first().and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        let eol = a.get(1).and_then(Value::as_bool).unwrap_or(false);
        Ok(from_lines(&lines, eol))
    }

    /// The changedtick of `buf`, to compare with later.
    pub fn tick(&mut self, buf: i64) -> u64 {
        self.rpc.call("nvim_buf_get_changedtick", vec![buffer(buf)]).ok().and_then(|v| v.as_u64()).unwrap_or(0)
    }

    /// What Neovim asked of mscribe since last time, with the buffer it
    /// was in.
    pub fn take_requests(&mut self) -> Vec<(i64, Request)> {
        std::mem::take(&mut self.requests)
    }

    /// Whether plain yanks, deletes and puts use the clipboard, as well as
    /// `"+` and `"*`. Not changed in the middle of a command.
    pub fn use_clipboard(&mut self, on: bool) -> Result<(), String> {
        if self.blocking || self.unnamed == on {
            return Ok(());
        }
        self.rpc.lua("vim.o.clipboard = ... and 'unnamedplus' or ''", vec![on.into()])?;
        self.unnamed = on;
        Ok(())
    }

    /// What Neovim copied to the clipboard since last asked.
    pub fn take_copied(&mut self) -> Option<String> {
        self.copied.lock().ok()?.take()
    }

    /// Handle notifications: wait up to `wait` for a `flush` (Neovim done
    /// drawing), then take whatever else has arrived.
    fn drain(&mut self, wait: Duration) {
        let deadline = Instant::now() + wait;
        let mut flushed = wait.is_zero();
        loop {
            let next = if flushed {
                self.rpc.notifications.try_recv().ok()
            } else {
                self.rpc.notifications.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok()
            };
            let Some((name, args)) = next else { break };
            match name.as_str() {
                "redraw" => {
                    for batch in &args {
                        let Some(b) = batch.as_array() else { continue };
                        let Some(event) = b.first().and_then(Value::as_str) else { continue };
                        if event == "flush" {
                            flushed = true;
                        }
                        for call in &b[1..] {
                            self.redraw(event, call.as_array().map(Vec::as_slice).unwrap_or(&[]));
                        }
                    }
                }
                "mscribe" => {
                    let action = args.first().and_then(Value::as_str).unwrap_or("");
                    let buf = args.get(1).and_then(|v| v.as_i64().or_else(|| ext_handle(v))).unwrap_or(0);
                    let request = match action {
                        "save" => Request::Save,
                        "quit" => Request::Quit,
                        "force_quit" => Request::ForceQuit,
                        "save_quit" => Request::SaveQuit,
                        "focus_left" => Request::FocusLeft,
                        "focus_right" => Request::FocusRight,
                        "focus_other" => Request::FocusOther,
                        "split" => Request::SplitRight,
                        "split_below" => Request::SplitBelow,
                        "refused_write" => Request::RefusedWrite,
                        "no_terminal" => Request::NoTerminal,
                        "open_link" => Request::OpenLink(args.get(2).and_then(Value::as_str).unwrap_or("").to_string()),
                        _ => continue,
                    };
                    self.requests.push((buf, request));
                }
                "nvim_buf_lines_event" => {
                    // [buffer, changedtick, first, last, lines, more]
                    let buf = args.first().and_then(|v| v.as_i64().or_else(|| ext_handle(v))).unwrap_or(0);
                    let first = args.get(2).and_then(Value::as_i64).unwrap_or(-1);
                    let last = args.get(3).and_then(Value::as_i64).unwrap_or(-1);
                    let lines: Option<Vec<String>> = args
                        .get(4)
                        .and_then(Value::as_array)
                        .map(|l| l.iter().map(|v| v.as_str().map(String::from)).collect::<Option<_>>())
                        .unwrap_or(None);
                    match lines {
                        Some(lines) if first >= 0 && last >= first => {
                            let edit = LineEdit { first: first as usize, last: last as usize, lines };
                            self.edits.entry(buf).or_default().push(edit);
                        }
                        _ => {
                            self.stale.insert(buf);
                        }
                    }
                }
                "nvim_buf_detach_event" => {
                    let buf = args.first().and_then(|v| v.as_i64().or_else(|| ext_handle(v))).unwrap_or(0);
                    self.stale.insert(buf);
                }
                _ => {}
            }
            if Instant::now() >= deadline && !flushed {
                break;
            }
        }
    }

    /// One `redraw` event: only the command line, messages and showcmd
    /// matter (the text and cursor are read from the buffer).
    fn redraw(&mut self, event: &str, args: &[Value]) {
        match event {
            "cmdline_show" => {
                let text = chunks_text(args.first());
                let pos = args.get(1).and_then(Value::as_u64).unwrap_or(0) as usize;
                let first = args.get(2).and_then(Value::as_str).unwrap_or("").to_string();
                let prompt = args.get(3).and_then(Value::as_str).unwrap_or("").to_string();
                self.screen.cmdline = Some((format!("{first}{prompt}"), text, pos));
            }
            "cmdline_pos" => {
                if let Some((_, _, pos)) = self.screen.cmdline.as_mut() {
                    *pos = args.first().and_then(Value::as_u64).unwrap_or(0) as usize;
                }
            }
            "cmdline_hide" => self.screen.cmdline = None,
            "msg_show" => {
                let kind = args.first().and_then(Value::as_str).unwrap_or("");
                let text = chunks_text(args.get(1));
                if kind != "return_prompt" && !text.trim().is_empty() {
                    self.screen.message = Some(text.trim().to_string());
                }
            }
            "msg_clear" => self.screen.message = None,
            "msg_showcmd" => self.screen.showcmd = chunks_text(args.first()),
            "msg_showmode" => {
                let text = chunks_text(args.first());
                self.screen.recording = text.find("recording").map(|i| text[i..].trim().to_string());
            }
            _ => {}
        }
    }
}

/// A buffer handle, as the API takes it.
fn buffer(id: i64) -> Value {
    Value::from(id)
}

/// A handle sent as msgpack EXT (Buffer, Window): its number.
fn ext_handle(v: &Value) -> Option<i64> {
    let Value::Ext(_, bytes) = v else { return None };
    rmpv::decode::read_value(&mut &bytes[..]).ok()?.as_i64()
}

/// Text chunks `[[attr, "text"], …]` joined.
fn chunks_text(v: Option<&Value>) -> String {
    v.and_then(Value::as_array)
        .map(|chunks| {
            chunks
                .iter()
                .filter_map(|c| c.as_array().and_then(|c| c.get(1)).and_then(Value::as_str))
                .collect::<String>()
        })
        .unwrap_or_default()
}

/// Text as Neovim's lines, and whether it ends with a newline.
pub fn to_lines(text: &str) -> (Vec<String>, bool) {
    let eol = text.ends_with('\n');
    let body = if eol { &text[..text.len() - 1] } else { text };
    (body.split('\n').map(str::to_string).collect(), eol)
}

pub fn from_lines(lines: &[&str], eol: bool) -> String {
    let mut text = lines.join("\n");
    if eol {
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests;
