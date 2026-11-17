//! `bh3 mcp`: a Model Context Protocol server on stdin/stdout, so Claude Code and other MCP
//! clients can use the writer as tools (see `docs/MCP.md`).
//!
//! - Transport: newline-delimited JSON-RPC 2.0, one UTF-8 message per line. A reader thread parses
//!   stdin and passes the messages to the main thread, which handles them one at a time. While a
//!   tool call runs, the reader turns a `notifications/cancelled` for it into the CLI's cancel flag
//!   (a cancel that arrives before its call started is remembered). The end of stdin ends the
//!   server (exit 0) once the running call and the queued messages are done.
//! - Only protocol messages go to stdout. The tools reuse the CLI's functions, which write their
//!   progress and notes to stderr (MCP clients log it).
//! - Tool failures (the model not running, a bad argument value, an unknown history id) are tool
//!   results with `isError: true`; an unknown tool or arguments that are not an object are
//!   JSON-RPC errors (-32602).
//! - No tool stops the model except `stop_bonsai`; a model that a tool started keeps running.

use std::collections::VecDeque;
use std::io::BufRead;
use std::sync::{mpsc, Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Map, Value};

use super::*;
use crate::client::Timings;

/// Protocol versions this server speaks.
const PROTOCOL_VERSIONS: [&str; 3] = ["2024-11-05", "2025-03-26", "2025-06-18"];
/// The answer to a client that asks for a version not in [`PROTOCOL_VERSIONS`].
const LATEST_PROTOCOL: &str = "2025-06-18";

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
const INTERNAL_ERROR: i32 = -32603;

/// Cancellations of calls that have not started yet, remembered at most.
const MAX_EARLY_CANCELS: usize = 32;
/// Most entries `list_history` returns.
const MAX_LIST_LIMIT: u64 = 200;

/// `initialize` instructions for the agent.
const INSTRUCTIONS: &str = "H3 Writer writes MiniMax H3 video prompts with the user's local model (Bonsai or \
Qwen3.8 27B Q4, run by llama-server on this PC; bonsai_status names the one in use). write_prompt starts the model \
when it is needed (loading takes about a minute) and \
returns the prompt plus a check report against the official H3 format. For a picture the user gives, call \
describe_image once (the model looks at it, about 18 s, cached afterwards) and put its text into the request as the \
picture's description instead of sending the picture with every prompt. Fix problems with fix_prompt (from_lint: true, \
or your own words in fix) instead of editing the prompt yourself; a prompt the user pastes, also a cut-off one, goes \
into fix_prompt's prompt. Give the user the final prompt unchanged: it is \
pasted into MiniMax H3 as is. Leave thinking \"off\", the tested default. The model keeps running after a call; \
stop_bonsai frees the 8 GB GPU for ComfyUI, and it also stops a model server the user started.";

/// Run the MCP server until stdin ends; returns the exit code (0, or 1 when stdin cannot be read).
pub(super) fn serve(ctx: &Ctx) -> i32 {
    let interactive = std::io::stdin().is_terminal();
    if !interactive {
        console::keep_alive();
    }
    let server = Server::new(ctx);
    let (tx, rx) = mpsc::channel();
    let calls = Arc::clone(&server.calls);
    let reader = std::thread::Builder::new().name("mcp-stdin".to_string()).spawn(move || read_stdin(&tx, &calls));
    if let Err(e) = reader {
        eprint_line(&format!("error: cannot read stdin: {e}"));
        return EXIT_FAIL;
    }
    ctx.note(format!(
        "bh3 mcp {}: MCP server on stdin/stdout for {} at {} (notes on stderr).",
        crate::VERSION,
        ctx.model_name(None).mid(),
        ctx.url()
    ));
    if interactive {
        ctx.note(
            "stdin is a terminal: MCP clients start `bh3 mcp` themselves (docs/MCP.md). Type one JSON-RPC message \
             per line; Ctrl+Z and Enter end it.",
        );
    }
    for line in rx {
        if let Some(reply) = server.handle(line) {
            send(&reply);
        }
    }
    EXIT_OK
}

/// One message on stdout; a closed pipe is ignored (the client is gone).
fn send(reply: &str) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(reply.as_bytes()).and_then(|()| out.write_all(b"\n")).and_then(|()| out.flush());
}

// ---------------------------------------------------------------------------------------------
// Reading stdin, cancellation
// ---------------------------------------------------------------------------------------------

/// One line of stdin.
enum Line {
    Message(Value),
    /// Not JSON (or not UTF-8).
    Malformed,
}

/// A stdin line as a message; `None` for a blank line.
fn parse_line(bytes: &[u8]) -> Option<Line> {
    let Ok(text) = std::str::from_utf8(bytes) else { return Some(Line::Malformed) };
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return None;
    }
    Some(serde_json::from_str(text).map_or(Line::Malformed, Line::Message))
}

/// The reader thread: stdin lines to `tx`, cancellations to `calls` at once. Ends with stdin.
fn read_stdin(tx: &mpsc::Sender<Line>, calls: &Mutex<Calls>) {
    let mut input = std::io::stdin().lock();
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        match input.read_until(b'\n', &mut bytes) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let Some(line) = parse_line(&bytes) else { continue };
        if let Line::Message(message) = &line {
            for id in cancelled_ids(message) {
                lock(calls).cancel(id);
            }
        }
        if tx.send(line).is_err() {
            return;
        }
    }
}

/// Request ids of the `notifications/cancelled` in a message or batch.
fn cancelled_ids(message: &Value) -> Vec<&Value> {
    let items = match message {
        Value::Array(items) => items.as_slice(),
        one => std::slice::from_ref(one),
    };
    items
        .iter()
        .filter(|m| m.get("method").and_then(Value::as_str) == Some("notifications/cancelled") && m.get("id").is_none())
        .filter_map(|m| m.get("params")?.get("requestId"))
        .collect()
}

/// The running tool call, and cancellations that arrived before their call started.
struct Calls {
    /// Set to cancel the running call (the CLI's Ctrl+C flag).
    flag: &'static AtomicBool,
    running: Option<Value>,
    early: VecDeque<Value>,
}

impl Calls {
    fn new(flag: &'static AtomicBool) -> Self {
        Self { flag, running: None, early: VecDeque::new() }
    }

    /// A `notifications/cancelled` for request `id`: cancel the running call, or remember it.
    fn cancel(&mut self, id: &Value) {
        if self.running.as_ref() == Some(id) {
            self.flag.store(true, Ordering::SeqCst);
        } else if !self.early.contains(id) {
            if self.early.len() == MAX_EARLY_CANCELS {
                self.early.pop_front();
            }
            self.early.push_back(id.clone());
        }
    }

    /// Call `id` starts (the cancel flag is cleared); false when it was cancelled already.
    fn begin(&mut self, id: &Value) -> bool {
        if let Some(i) = self.early.iter().position(|e| e == id) {
            self.early.remove(i);
            return false;
        }
        self.flag.store(false, Ordering::SeqCst);
        self.running = Some(id.clone());
        true
    }

    fn end(&mut self) {
        self.running = None;
    }
}

fn lock(calls: &Mutex<Calls>) -> MutexGuard<'_, Calls> {
    calls.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---------------------------------------------------------------------------------------------
// JSON-RPC
// ---------------------------------------------------------------------------------------------

/// The protocol side: messages in, replies out (no I/O, so it can be tested directly).
struct Server<'a> {
    /// The global options; every tool call runs with a fresh copy ([`Ctx::reloaded`]).
    base: &'a Ctx,
    calls: Arc<Mutex<Calls>>,
    tools: Vec<Tool>,
}

impl<'a> Server<'a> {
    fn new(base: &'a Ctx) -> Self {
        Self { base, calls: Arc::new(Mutex::new(Calls::new(&CANCEL))), tools: tools() }
    }

    /// [`Self::handle`] for a raw line.
    #[cfg(test)]
    fn handle_text(&self, text: &str) -> Option<String> {
        parse_line(text.as_bytes()).and_then(|line| self.handle(line))
    }

    /// The reply to one line (a message or a batch); `None` when nothing is answered.
    fn handle(&self, line: Line) -> Option<String> {
        let message = match line {
            Line::Malformed => {
                return Some(error_reply(&Value::Null, PARSE_ERROR, "Parse error: send one JSON-RPC message per line"))
            }
            Line::Message(message) => message,
        };
        match message {
            Value::Array(items) if items.is_empty() => {
                Some(error_reply(&Value::Null, INVALID_REQUEST, "Invalid request: an empty batch"))
            }
            Value::Array(items) => {
                let replies: Vec<String> = items.into_iter().filter_map(|item| self.handle_one(item)).collect();
                (!replies.is_empty()).then(|| format!("[{}]", replies.join(",")))
            }
            one => self.handle_one(one),
        }
    }

    /// Requests get exactly one reply; notifications and responses get none.
    fn handle_one(&self, message: Value) -> Option<String> {
        let invalid = |id: &Value| {
            error_reply(
                id,
                INVALID_REQUEST,
                "Invalid request: send {\"jsonrpc\": \"2.0\", \"id\": <number or string>, \"method\": ..., \"params\": {...}}",
            )
        };
        let Value::Object(message) = message else { return Some(invalid(&Value::Null)) };
        let method = message.get("method").and_then(Value::as_str);
        if method.is_none() && (message.contains_key("result") || message.contains_key("error")) {
            return None; // a response: this server sends no requests
        }
        let id = message.get("id").filter(|id| !id.is_null());
        let jsonrpc = message.get("jsonrpc").and_then(Value::as_str) == Some("2.0");
        match (method, id) {
            // Notifications are not answered; the reader thread handles cancellations.
            (Some(_), None) => None,
            (Some(method), Some(id)) if is_id(id) && jsonrpc => Some(self.request(method, id, message.get("params"))),
            (_, id) => Some(invalid(id.filter(|id| is_id(id)).unwrap_or(&Value::Null))),
        }
    }

    fn request(&self, method: &str, id: &Value, params: Option<&Value>) -> String {
        let result = match method {
            "initialize" => Ok(initialize_result(params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": self.tools.iter().map(Tool::definition).collect::<Vec<_>>() })),
            "tools/call" => self.call(id, params),
            other => Err((METHOD_NOT_FOUND, format!("Method not found: {other}"))),
        };
        match result {
            Ok(result) => reply_text(&json!({ "jsonrpc": "2.0", "id": id, "result": result })),
            Err((code, message)) => error_reply(id, code, &message),
        }
    }

    /// `tools/call`: the tool's result (failures included), or a JSON-RPC error for an unknown
    /// tool or arguments that are not an object.
    fn call(&self, id: &Value, params: Option<&Value>) -> Result<Value, (i32, String)> {
        let params = params.and_then(Value::as_object);
        let Some(name) = params.and_then(|p| p.get("name")).and_then(Value::as_str) else {
            return Err((
                INVALID_PARAMS,
                "Invalid params: tools/call needs {\"name\": ..., \"arguments\": {...}}".into(),
            ));
        };
        let Some(tool) = self.tools.iter().find(|t| t.name == name) else {
            return Err((INVALID_PARAMS, format!("Invalid params: unknown tool '{name}' (see tools/list)")));
        };
        let none = Map::new();
        let arguments = match params.and_then(|p| p.get("arguments")) {
            None | Some(Value::Null) => &none,
            Some(Value::Object(arguments)) => arguments,
            Some(_) => {
                return Err((INVALID_PARAMS, format!("Invalid params: the arguments of {name} must be an object")))
            }
        };
        if !lock(&self.calls).begin(id) {
            return Ok(ToolOutput::failure("cancelled", "cancelled before it started").result());
        }
        let mut ctx = self.base.reloaded();
        let output = panic::catch_unwind(AssertUnwindSafe(|| {
            ToolArgs::check(tool, arguments).and_then(|args| (tool.run)(&mut ctx, &args))
        }));
        lock(&self.calls).end();
        match output {
            Ok(Ok(output)) => Ok(output.result()),
            Ok(Err(err)) => Ok(ToolOutput::error(&err).result()),
            Err(_) => Err((INTERNAL_ERROR, format!("Internal error: {name} crashed (the message is on stderr)"))),
        }
    }
}

fn is_id(id: &Value) -> bool {
    id.is_string() || id.is_number()
}

/// The client's protocol version when this server speaks it, else the newest one.
fn negotiate(requested: Option<&str>) -> &'static str {
    PROTOCOL_VERSIONS.iter().copied().find(|v| Some(*v) == requested).unwrap_or(LATEST_PROTOCOL)
}

fn initialize_result(params: Option<&Value>) -> Value {
    let requested = params.and_then(|p| p.get("protocolVersion")).and_then(Value::as_str);
    json!({
        "protocolVersion": negotiate(requested),
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "bonsai-h3-writer", "title": crate::APP_NAME, "version": crate::VERSION },
        "instructions": INSTRUCTIONS,
    })
}

fn reply_text(reply: &Value) -> String {
    serde_json::to_string(reply).unwrap_or_default()
}

fn error_reply(id: &Value, code: i32, message: &str) -> String {
    reply_text(&json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }))
}

/// `data` as JSON with `f32` numbers as written (`0.4`, not `0.4000000059604645`): serialised to
/// text first, like [`print_json`] does.
fn value_of<T: Serialize + ?Sized>(data: &T) -> Value {
    serde_json::to_string(data).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// The CLI's hints in a message, said with tool names (`bh3 start --wait` -> start_bonsai).
fn tool_text(message: &str) -> String {
    const WORDS: [(&str, &str); 13] = [
        (
            "`bh3 start --force --wait` and run this command again",
            "the start_bonsai tool (force: true) and call this tool again",
        ),
        ("`bh3 start --wait`", "start_bonsai"),
        ("`bh3 write` starts", "write_prompt starts"),
        ("Check with `bh3 status` (or use --wait)", "Check with bonsai_status (or call start_bonsai with wait: true)"),
        ("`bh3 status`", "bonsai_status"),
        ("(see `bh3 history list`)", "(see list_history)"),
        ("bh3 write saves every prompt it writes", "write_prompt saves every prompt it writes"),
        ("use --thinking off or raise --max-tokens", "use thinking \"off\" or raise max_tokens"),
        ("raise --max-tokens", "raise max_tokens"),
        ("--refs ", "refs "),
        ("name it with --mode", "name it with mode"),
        ("(--no-auto-start)", "(auto_start false)"),
        ("cancelled (Ctrl+C)", "cancelled"),
    ];
    WORDS.iter().fold(message.to_string(), |text, (cli, tool)| text.replace(cli, tool))
}

// ---------------------------------------------------------------------------------------------
// Tools: definitions and arguments
// ---------------------------------------------------------------------------------------------

/// What a tool returns: text for the agent, and the facts as JSON (`structuredContent`).
struct ToolOutput {
    text: String,
    data: Value,
    is_error: bool,
}

impl ToolOutput {
    fn ok(text: impl Into<String>, data: Value) -> Self {
        Self { text: text.into(), data, is_error: false }
    }

    /// A failed call: the message (the CLI's hints said with tool names) and its kind (`unavailable` ...).
    fn error(err: &CliError) -> Self {
        Self::failure(exit_kind(err.code), &tool_text(&err.message))
    }

    fn failure(kind: &str, message: &str) -> Self {
        Self { text: message.to_string(), data: json!({ "error": message, "kind": kind }), is_error: true }
    }

    /// The `tools/call` result.
    fn result(self) -> Value {
        json!({
            "content": [{ "type": "text", "text": self.text }],
            "structuredContent": self.data,
            "isError": self.is_error,
        })
    }
}

/// A tool's function.
type ToolFn = fn(&mut Ctx, &ToolArgs<'_>) -> Result<ToolOutput, CliError>;

/// One tool: what `tools/list` shows, and its function.
struct Tool {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    /// JSON Schema of each argument (also the list of known arguments).
    properties: Value,
    required: &'static [&'static str],
    read_only: bool,
    destructive: bool,
    idempotent: bool,
    run: ToolFn,
}

impl Tool {
    /// The entry in `tools/list`.
    fn definition(&self) -> Value {
        let mut schema = json!({ "type": "object", "properties": self.properties, "additionalProperties": false });
        if !self.required.is_empty() {
            schema["required"] = json!(self.required);
        }
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "inputSchema": schema,
            "annotations": {
                "title": self.title,
                "readOnlyHint": self.read_only,
                "destructiveHint": self.destructive,
                "idempotentHint": self.idempotent,
                "openWorldHint": false,
            },
        })
    }
}

/// The arguments of one call. [`ToolArgs::check`] refuses unknown and missing ones; the getters
/// check the types (`null` counts as not given; numbers and booleans may also come as strings).
struct ToolArgs<'a> {
    tool: &'static str,
    map: &'a Map<String, Value>,
}

impl<'a> ToolArgs<'a> {
    fn check(tool: &Tool, map: &'a Map<String, Value>) -> Result<Self, CliError> {
        let known = tool.properties.as_object();
        if let Some(key) = map.keys().find(|key| !known.is_some_and(|k| k.contains_key(*key))) {
            let names: Vec<&str> = known.map(|k| k.keys().map(String::as_str).collect()).unwrap_or_default();
            let names = if names.is_empty() { "none".to_string() } else { names.join(", ") };
            return Err(CliError::usage(format!("{}: unknown argument '{key}' (arguments: {names})", tool.name)));
        }
        let args = Self { tool: tool.name, map };
        if let Some(key) = tool.required.iter().find(|key| args.get(key).is_none()) {
            return Err(CliError::usage(format!("{}: '{key}' is required", tool.name)));
        }
        Ok(args)
    }

    fn get(&self, key: &str) -> Option<&'a Value> {
        self.map.get(key).filter(|v| !v.is_null())
    }

    fn bad(&self, key: &str, what: &str) -> CliError {
        CliError::usage(format!("{}: '{key}' must be {what}", self.tool))
    }

    fn text(&self, key: &str) -> Result<Option<&'a str>, CliError> {
        match self.get(key) {
            None => Ok(None),
            Some(Value::String(text)) => Ok(Some(text)),
            Some(_) => Err(self.bad(key, "a string")),
        }
    }

    fn flag(&self, key: &str) -> Result<Option<bool>, CliError> {
        match self.get(key) {
            None => Ok(None),
            Some(Value::Bool(value)) => Ok(Some(*value)),
            Some(Value::String(text)) if parse_bool(text).is_some() => Ok(parse_bool(text)),
            Some(_) => Err(self.bad(key, "true or false")),
        }
    }

    fn number(&self, key: &str, min: f64, max: f64) -> Result<Option<f64>, CliError> {
        let value = match self.get(key) {
            None => return Ok(None),
            Some(Value::Number(n)) => n.as_f64(),
            Some(Value::String(text)) => text.trim().parse().ok(),
            Some(_) => None,
        };
        match value {
            Some(x) if (min..=max).contains(&x) => Ok(Some(x)),
            _ => Err(self.bad(key, &format!("a number from {min} to {max}"))),
        }
    }

    fn integer(&self, key: &str, min: u64, max: u64) -> Result<Option<u64>, CliError> {
        match self.number(key, min as f64, max as f64) {
            Ok(None) => Ok(None),
            Ok(Some(x)) if x.fract() == 0.0 => Ok(Some(x as u64)),
            _ => Err(self.bad(key, &format!("a whole number from {min} to {max}"))),
        }
    }

    /// A clip length: more than 0 and at most 120 seconds (like `--duration`).
    fn seconds(&self, key: &str) -> Result<Option<f32>, CliError> {
        match self.number(key, 0.0, 120.0) {
            Ok(None) => Ok(None),
            Ok(Some(x)) if x > 0.0 => Ok(Some(x as f32)),
            _ => Err(self.bad(key, "seconds, more than 0 and at most 120")),
        }
    }

    fn texts(&self, key: &str) -> Result<Vec<&'a str>, CliError> {
        let bad = || self.bad(key, "a list of strings");
        match self.get(key) {
            None => Ok(Vec::new()),
            Some(Value::Array(items)) => items.iter().map(|item| item.as_str().ok_or_else(bad)).collect(),
            Some(_) => Err(bad()),
        }
    }
}

/// `r2v` (the CLI's aliases work too); the removed first-frame mode (`f2v`, `i2va`, `fl2va`) is an
/// error that says so.
fn mode_arg(args: &ToolArgs<'_>, key: &str) -> Result<Option<Mode>, CliError> {
    let Some(text) = args.text(key)? else { return Ok(None) };
    if Mode::is_removed_name(text) {
        return Err(CliError::usage(format!("{}: '{key}': {}", args.tool, crate::gen::F2V_REMOVED)));
    }
    text.trim().parse().map(Some).map_err(|_| args.bad(key, "\"r2v\""))
}

/// `thinking`, `temperature`, `max_tokens` (the rest comes from the config).
fn gen_args(args: &ToolArgs<'_>) -> Result<GenArgs, CliError> {
    let thinking = match args.text("thinking")? {
        None => None,
        Some(text) => Some(
            <ThinkingArg as ValueEnum>::from_str(text.trim(), true)
                .map_err(|_| args.bad("thinking", "\"off\", \"low\", \"medium\" or \"high\""))?,
        ),
    };
    Ok(GenArgs {
        thinking,
        temperature: args.number("temperature", 0.0, 2.0)?.map(|t| t as f32),
        max_tokens: args.integer("max_tokens", 256, 16_384)?.map(|n| n as u32),
        ..GenArgs::default()
    })
}

/// The check facts `duration_s`, `refs`, `first_frame_pinned`, `video_role`, `video_cuts`.
fn context_args(args: &ToolArgs<'_>) -> Result<ContextArgs, CliError> {
    Ok(ContextArgs {
        duration: args.seconds("duration_s")?,
        refs: args.integer("refs", 1, request::MAX_R2V_REFS as u64)?.map(|n| n as usize),
        pinned: args.flag("first_frame_pinned")?,
        loras: owned(args.texts("loras")?),
        triggers: owned(args.texts("triggers")?),
        video_role: video_role_arg(args, "video_role")?,
        video_cuts: cuts_arg(args, "video_cuts")?,
    })
}

/// `motion`, `recreate` or `camera`.
fn video_role_arg(args: &ToolArgs<'_>, key: &str) -> Result<Option<VideoRole>, CliError> {
    match args.text(key)? {
        None => Ok(None),
        Some(text) => text.parse().map(Some).map_err(|_| args.bad(key, "\"motion\", \"recreate\" or \"camera\"")),
    }
}

/// Cut times as an array of seconds (`[3.04, 4.61]`) or a string (`"3.04, 00:04.610"`), checked.
fn cuts_arg(args: &ToolArgs<'_>, key: &str) -> Result<Option<String>, CliError> {
    let text = match args.get(key) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => {
            let times: Option<Vec<String>> = items.iter().map(|i| i.as_f64().map(|t| t.to_string())).collect();
            times.ok_or_else(|| args.bad(key, "an array of seconds such as [3.04, 4.61]"))?.join(",")
        }
        Some(_) => return Err(args.bad(key, "an array of seconds such as [3.04, 4.61]")),
    };
    video::parse_starts(&text).map_err(|e| args.bad(key, &format!("cut times ({e:#})")))?;
    Ok(Some(text))
}

fn owned(texts: Vec<&str>) -> Vec<String> {
    texts.into_iter().map(str::to_string).collect()
}

/// History ids are file names such as `20261028-121637-817`, or `last`: only letters, digits, `-`
/// and `_`, so no id reaches outside the history folder.
fn check_history_id(id: &str) -> Result<(), CliError> {
    let ok = !id.is_empty() && id.len() <= 100 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok {
        Ok(())
    } else {
        Err(CliError::usage(format!("invalid history id '{id}': use an id from list_history, or \"last\"")))
    }
}

fn string(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

fn choice(values: &[&str], description: &str) -> Value {
    json!({ "type": "string", "enum": values, "description": description })
}

fn boolean(description: &str) -> Value {
    json!({ "type": "boolean", "description": description })
}

fn number(min: f64, max: f64, description: &str) -> Value {
    json!({ "type": "number", "minimum": min, "maximum": max, "description": description })
}

fn integer(min: u64, max: u64, description: &str) -> Value {
    json!({ "type": "integer", "minimum": min, "maximum": max, "description": description })
}

/// All tools, in the order `tools/list` shows them.
fn tools() -> Vec<Tool> {
    let mode = |what: &str| choice(&["r2v"], what);
    let thinking = || {
        choice(
            &["off", "low", "medium", "high"],
            "The model's reasoning [default: the app's setting, off]. Off is tested best (valid prompts in 10-25 s); \
             thinking used thousands of tokens without answering on the 8 GB GPU",
        )
    };
    let temperature =
        |default: &str| number(0.0, 2.0, &format!("Sampling temperature [default: the app's setting, {default}]"));
    let max_tokens = |default: &str| {
        integer(256, 16_384, &format!("Most new tokens, reasoning included [default: the app's setting, {default}]"))
    };
    let auto_start = || {
        boolean(
            "Start the model when it is not running (loading takes about a minute) [default: the app's \
             auto_start setting]",
        )
    };
    let save_history =
        || boolean("Save the prompt to the history, so fix_prompt can fix it [default: the app's setting, true]");
    let duration = |default: &str| {
        number(
            0.0,
            120.0,
            &format!(
                "Requested clip length in seconds; shot times are checked against its real length (6 s renders \
                 6.58 s) [default: {default}]"
            ),
        )
    };
    let refs = |default: &str| {
        integer(1, request::MAX_R2V_REFS as u64, &format!("Number of pictures: 1-9 (Ref 1..9) [default: {default}]"))
    };
    let pinned = |default: &str| boolean(&format!("Ref 1 is the exact first frame [default: {default}]"));
    let unknown = "unknown, its checks are skipped";
    let video_role = |what: &str| {
        choice(
            &["motion", "recreate", "camera"],
            &format!(
                "Reference video <Video 1>: motion (the person comes from the pictures, the video gives shots, \
                 camera, movement and body physics), recreate (the person in the video is the subject) or camera \
                 (only cut times and camera moves) [default: {what}]"
            ),
        )
    };
    let video_cuts = |what: &str| {
        json!({
            "type": "array",
            "items": { "type": "number" },
            "description": format!(
                "r2v: the reference video's cut times in seconds (scan_video finds them): one [Shot N] per shot of \
                 the video at its cut time is checked [default: {what}]"
            )
        })
    };
    let loras = |what: &str| {
        json!({
            "type": "array",
            "items": { "type": "string" },
            "description": format!(
                "Names of saved LoRAs (list_loras): their trigger words must be in the prompt word for word{what}"
            )
        })
    };
    let triggers = |what: &str| {
        json!({
            "type": "array",
            "items": { "type": "string" },
            "description": format!("LoRA trigger phrases the prompt must hold word for word{what}")
        })
    };
    let asked = " (they are also asked for in the request)";
    vec![
        Tool {
            name: "bonsai_status",
            title: "Model status",
            description:
                "Is the user's local model (Bonsai or Qwen3.8 27B Q4, run by llama-server) ready? State (ready, \
                          loading, starting, stopped, failed), URL, model, context size, vision, the model files or \
                          Bonsai-demo folder, auto-start and the GPU \
                          (memory, temperature, other programs such as ComfyUI). Changes nothing.",
            properties: json!({}),
            required: &[],
            read_only: true,
            destructive: false,
            idempotent: true,
            run: tool_status,
        },
        Tool {
            name: "write_prompt",
            title: "Write an H3 prompt",
            description:
                "Write a MiniMax H3 video prompt with the local model from a request in plain words, clean it, \
                          check it against the official H3 format and save it to the history. Starts the model when it is not \
                          running (loading takes about a minute) and leaves it running. Describe the pictures in \
                          words (\"Ref 1: ...\"), the length (\"6 s\"), the cuts, the action, camera, style and \
                          dialogue in quotes. The check reads the length and picture facts from the request; pass \
                          duration_s / refs / first_frame_pinned when \
                          the text is ambiguous (e.g. ages such as \"in her 20s\"). LoRAs: pass the names of saved \
                          ones in loras (list_loras) or their trigger phrases in triggers; the prompt must hold them \
                          word for word. A reference video (<Video 1>): pass its file in video and its role in \
                          video_role; ffmpeg finds its shots and the model describes them (describe_video), and they go \
                          into the request with their cut times. Returns the prompt (give it to the user unchanged) \
                          and the check report; fix problems with fix_prompt.",
            properties: json!({
                "mode": mode("Prompt kind: r2v (reference pictures Ref 1..9), the only one [default: r2v]; the f2v first-frame mode was removed"),
                "request": string(
                    "The request in plain words, like the templates (list_templates): one line per picture, the \
                     length and cuts (\"6 s, one take: ...\"), the action, camera, style, dialogue in quotes"
                ),
                "duration_s": duration("read from the request"),
                "refs": refs("read from the request"),
                "first_frame_pinned": pinned("read from the request (\"Ref 1 is the first frame\"), else false"),
                "loras": loras(asked),
                "triggers": triggers(asked),
                "images": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Picture files (absolute paths) for the model's vision input, in Ref order; about \
                                    1,100 tokens and 18 s each with every prompt - describe_image once and the \
                                    description in the request is usually enough"
                },
                "video": string("A reference video file (absolute path) for <Video 1>; its shots are added to \
                                 the request (see scan_video)"),
                "video_role": video_role("motion"),
                "describe_video": boolean("With video: the model describes each shot (its framing and movement, \
                                           about 35 s each, cached) [default: true]"),
                "one_call": boolean("A motion request with a video is written section by section (the subjects, \
                                     then each shot alone; setting video_sections); true writes it in one request \
                                     [default: false]"),
                "thinking": thinking(),
                "temperature": temperature("0.4"),
                "max_tokens": max_tokens("1500"),
                "auto_start": auto_start(),
                "save_history": save_history(),
            }),
            required: &["request"],
            read_only: false,
            destructive: false,
            idempotent: false,
            run: tool_write,
        },
        Tool {
            name: "describe_image",
            title: "Describe a picture",
            description: "The model looks at one picture with its vision input and writes one compact paragraph of \
                          what it shows for the picture's role (a person: age range, hair, clothing...; a place: \
                          setting, light, objects; style: grade, light, lens; first-frame: framing, pose, camera \
                          angle). Use the text as the picture's description in write_prompt's request (\"Ref 1: \
                          <description>\"), so prompts are written from text: faster and cheaper than sending the \
                          picture each time. The same picture and role comes from the cache (no model needed). \
                          Takes about 18 s; starts the model when needed. Fails when the model has no vision projector.",
            properties: json!({
                "path": string("The picture file (absolute path; png, jpg, webp, gif or bmp)"),
                "role": choice(
                    &[
                        "person", "same-person", "face", "hair", "body", "pose", "place", "person-and-place", "outfit",
                        "prop", "style",
                        "first-frame", "keyframe", "storyboard",
                    ],
                    "What the picture gives the video; decides what is described [default: person]"
                ),
                "no_cache": boolean("Ask the model again even when this picture and role were described before [default: false]"),
                "auto_start": auto_start(),
            }),
            required: &["path"],
            read_only: false,
            destructive: false,
            idempotent: true,
            run: tool_describe,
        },
        Tool {
            name: "scan_video",
            title: "Find a video's shots",
            description: "For an r2v reference video (<Video 1>): ffmpeg finds its cuts and length, each shot \
                          becomes one still of three frames, and the model describes each still for the role (motion: \
                          framing, camera and movement, not the person's looks; recreate: also the place and, once, \
                          the person; camera: the camera only). Returns the shots with their start times and texts, \
                          the suggested clip length (the longest whose real H3 length fits the video), and the \
                          'video' object for a request form. write_prompt's video does the same itself. Needs ffmpeg \
                          (the ffmpeg_path setting, BH3_FFMPEG or the PATH); describing starts the model when needed.",
            properties: json!({
                "path": string("The video file (absolute path; anything ffmpeg reads)"),
                "role": video_role("motion"),
                "cuts": video_cuts("found by ffmpeg"),
                "threshold": number(0.05, 0.95, "How different two frames must be to count as a cut (lower finds \
                                                   more) [default: 0.3]"),
                "describe": boolean("The model describes each shot [default: true]"),
                "no_cache": boolean("Ask the model again even for stills described before [default: false]"),
                "auto_start": auto_start(),
            }),
            required: &["path"],
            read_only: false,
            destructive: false,
            idempotent: true,
            run: tool_scan_video,
        },
        Tool {
            name: "fix_prompt",
            title: "Fix an H3 prompt",
            description: "Send a follow-up fix for a saved prompt (default: the newest) and get the new prompt with \
                          its check report; it is saved as a new history entry whose parent_id is the fixed one. Pass \
                          fix (what to change, e.g. \"Make the detailed_description longer (about 350 words).\") or \
                          from_lint: true (the model fixes the errors and warnings the check finds). A prompt that is \
                          not saved (the user pasted it, maybe cut off mid-sentence) goes in prompt instead of \
                          history_id, with the facts you know (duration_s, refs, ...); from_lint then also asks for \
                          the missing end and sections. One round is usually enough; write a badly wrong prompt \
                          again instead. Starts the model when needed.",
            properties: json!({
                "fix": string("What to change, in plain words (tested texts: see the CLI's `bh3 fixes`)"),
                "history_id": string("The entry to fix, from list_history or write_prompt's history_id [default: last]"),
                "prompt": string("A prompt to fix instead of a saved entry (pasted, maybe incomplete)"),
                "mode": mode("Kind of prompt: r2v, the only one [default: r2v]"),
                "from_lint": boolean("Send the check's errors and warnings as the fix (instead of fix)"),
                "two_steps": boolean(
                    "true: two requests in fresh contexts - the model first lists every place the fix touches, then \
                     writes the prompt with that list; false: one request after the conversation the prompt came \
                     from [default: the user's fix_method setting, two steps]"
                ),
                "duration_s": duration("the entry's; with prompt: unknown, its checks are skipped"),
                "refs": refs("the entry's; with prompt: unknown"),
                "first_frame_pinned": pinned("the entry's; with prompt: unknown"),
                "video_role": video_role("the entry's; with prompt: no video checks"),
                "video_cuts": video_cuts("the entry's"),
                "loras": loras(" (added: asked for in the fix, alone or with fix; the prompt's own LoRAs stay checked)"),
                "remove_loras": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "LoRAs to take out of the prompt: saved names (list_loras) or trigger phrases; the model rewrites their sentences without the trigger words and the check no longer asks for them (alone or with fix)"
                },
                "triggers": triggers(" (with fix: also asked for in it)"),
                "thinking": thinking(),
                "temperature": temperature("0.4"),
                "max_tokens": max_tokens("1500"),
                "auto_start": auto_start(),
                "save_history": save_history(),
            }),
            required: &[],
            read_only: false,
            destructive: false,
            idempotent: false,
            run: tool_fix,
        },
        Tool {
            name: "lint_prompt",
            title: "Check an H3 prompt",
            description: "Check an H3 prompt against the official format without the model: errors break the format, \
                          warnings hurt the video, info are hints (stable codes). Give the facts you know \
                          (duration_s, refs, first_frame_pinned, and for a reference video video_role and \
                          video_cuts); unknown facts skip their checks. Prompts are r2v (the f2v first-frame mode \
                          was removed).",
            properties: json!({
                "prompt": string("The H3 prompt text"),
                "mode": mode("Prompt kind: r2v, the only one [default: r2v]"),
                "duration_s": duration(unknown),
                "refs": refs(unknown),
                "first_frame_pinned": pinned(unknown),
                "video_role": video_role("no reference video checks"),
                "video_cuts": video_cuts(unknown),
                "loras": loras(""),
                "triggers": triggers(""),
            }),
            required: &["prompt"],
            read_only: true,
            destructive: false,
            idempotent: true,
            run: tool_lint,
        },
        Tool {
            name: "clip_length",
            title: "H3 clip length",
            description: "What H3 renders for a requested length: frames and the real length (6 s renders 6.58 s; \
                          shot times use it), the suggested most cuts and the largest output size \
                          that rendered on the 8 GB laptop.",
            properties: json!({ "seconds": number(0.0, 120.0, "Requested length in seconds (more than 0)") }),
            required: &["seconds"],
            read_only: true,
            destructive: false,
            idempotent: true,
            run: tool_length,
        },
        Tool {
            name: "get_guide",
            title: "H3 prompt guide",
            description: "The short H3 prompt guide of a mode as the writer uses it, with the link to the official \
                          MiniMax guide; mode video gives the guide to motion prompts from a reference video (roles, \
                          what to check in the shot texts, LoRAs, the checks, ComfyUI).",
            properties: json!({ "mode": choice(
                &["r2v", "video"],
                "r2v (reference pictures) or video (motion prompts from a reference video) [default: r2v]"
            ) }),
            required: &[],
            read_only: true,
            destructive: false,
            idempotent: true,
            run: tool_guide,
        },
        Tool {
            name: "list_templates",
            title: "Request templates",
            description: "Request templates for write_prompt: plain-words requests with <...> parts to fill.",
            properties: json!({ "mode": mode("Only the templates of this mode (r2v, the only one) [default: all]") }),
            required: &[],
            read_only: true,
            destructive: false,
            idempotent: true,
            run: tool_templates,
        },
        Tool {
            name: "list_loras",
            title: "Saved LoRAs",
            description: "The user's saved LoRAs: name, trigger words and a hint on how to use them. Pass names in \
                          write_prompt's loras so the prompt holds their trigger words word for word (the user \
                          saves them in the app or with `bh3 loras add`).",
            properties: json!({}),
            required: &[],
            read_only: true,
            destructive: false,
            idempotent: true,
            run: tool_loras,
        },
        Tool {
            name: "list_history",
            title: "Saved prompts",
            description: "Saved prompts, newest first: id, date, mode, title, check score and errors, parent_id (the \
                          entry a fix was made of) and starred.",
            properties: json!({
                "limit": integer(1, MAX_LIST_LIMIT, "Most entries to return [default: 20]"),
                "search": string("Only entries containing all these words (title, request, prompt, id)"),
                "starred": boolean("Only starred entries"),
            }),
            required: &[],
            read_only: true,
            destructive: false,
            idempotent: true,
            run: tool_history,
        },
        Tool {
            name: "get_history_entry",
            title: "Saved prompt",
            description: "One saved prompt by id, or \"last\" for the newest: request, prompt, reasoning, settings, \
                          timings, its check report, parent_id and the request form.",
            properties: json!({ "id": string("History id from list_history, or \"last\"") }),
            required: &["id"],
            read_only: true,
            destructive: false,
            idempotent: true,
            run: tool_entry,
        },
        Tool {
            name: "start_bonsai",
            title: "Start the model",
            description: "Start the chosen model (Bonsai from the Bonsai-demo folder, or the app's own model such as \
                          Qwen3.8 27B Q4; llama-server) hidden in the background; it keeps \
                          running. write_prompt, fix_prompt and chat start it by themselves, so this only loads it \
                          ahead. A start is refused while other programs (ComfyUI?) hold the GPU memory; force: true \
                          starts anyway - only when the user agrees, the model needs most of the 8 GB GPU (Bonsai \
                          about 7.7 GB).",
            properties: json!({
                "wait": boolean("Return when the model is loaded, about a minute [default: true]"),
                "force": boolean("Start even while other programs hold the GPU memory [default: false]"),
                "timeout_s": integer(1, 86_400, "Seconds to wait with wait [default: the app's setting, 300]"),
            }),
            required: &[],
            read_only: false,
            destructive: false,
            idempotent: true,
            run: tool_start,
        },
        Tool {
            name: "stop_bonsai",
            title: "Stop the model",
            description: "Stop the model to free the GPU (Bonsai: about 7.7 GB), e.g. before the user renders in \
                          ComfyUI. It ends the llama-server on the model server's port, also one the user started: \
                          only call it when the \
                          user wants the GPU back.",
            properties: json!({}),
            required: &[],
            read_only: false,
            destructive: true,
            idempotent: true,
            run: tool_stop,
        },
        Tool {
            name: "chat",
            title: "Ask the model",
            description: "Send one message to the local model and get its answer (nothing is saved). Starts the model \
                          when needed.",
            properties: json!({
                "message": string("The message"),
                "system": string(
                    "System prompt: none (default), r2v (the H3 prompt writer's system prompt), or your own system \
                     prompt text (the f2v first-frame mode was removed: \"f2v\" is an error)"
                ),
                "thinking": thinking(),
                "temperature": temperature("0.7"),
                "max_tokens": max_tokens("2048"),
                "auto_start": auto_start(),
            }),
            required: &["message"],
            read_only: false,
            destructive: false,
            idempotent: false,
            run: tool_chat,
        },
    ]
}

// ---------------------------------------------------------------------------------------------
// Tools: functions
// ---------------------------------------------------------------------------------------------

fn tool_status(ctx: &mut Ctx, _args: &ToolArgs<'_>) -> Result<ToolOutput, CliError> {
    let status = status_report(ctx);
    let auto_start = ctx.config().auto_start;
    let props = status.props.as_ref();
    let model = ctx.model_name(props);
    let no_server = status.llama_server_pids.is_empty();
    let message = match status.state {
        "stopped" if no_server && auto_start => {
            Some(format!("Nothing answers there; write_prompt, fix_prompt and chat start {} when needed.", model.mid()))
        }
        "stopped" if no_server => Some(
            "Nothing answers there, and auto-start is off: call start_bonsai first (or pass auto_start: true)."
                .to_string(),
        ),
        _ => status.message.as_deref().map(tool_text),
    };
    let data = json!({
        "state": status.state,
        "state_label": status.state_label,
        "ready": status.ready,
        "url": status.url,
        "message": message,
        "model": props.map(|p| if p.model_name.is_empty() { &p.model_path } else { &p.model_name }),
        "n_ctx": props.map(|p| p.n_ctx),
        "slots": props.map(|p| p.total_slots),
        "vision": props.map(|p| p.vision),
        "llama_server_pids": status.llama_server_pids,
        "install": status.install.as_ref().map(|i| json!({
            "dir": i.root,
            "usable": i.usable,
            "problems": i.problems,
            "backend": i.backend,
            "model": i.model,
        })),
        "auto_start": auto_start,
        "gpu": status.gpu.as_ref().map(|g| json!({
            "name": g.info.name,
            "used_mb": g.info.mem_used_mb,
            "total_mb": g.info.mem_total_mb,
            "temperature_c": g.info.temp_c,
            "load_pct": g.info.util_pct,
            "other_processes": g.other_processes,
            // Why a start would be refused; only while no llama-server holds the memory itself.
            "busy": g.busy.as_ref().filter(|_| no_server),
        })),
    });

    let mut parts = vec![format!("{model}: {} at {}.", status.state_label, status.url)];
    if let Some(p) = props {
        let name = if p.model_name.is_empty() { &p.model_path } else { &p.model_name };
        parts.push(format!(
            "Model {name}, context {}, {}, vision {}.",
            p.n_ctx,
            plural(p.total_slots as usize, "slot"),
            if p.vision { "on" } else { "off" }
        ));
    }
    parts.extend(message);
    parts.push(match &status.install {
        Some(i) if i.usable => format!("Install: {} (usable).", i.root.display()),
        Some(i) => format!("Install: {} (not usable: {}).", i.root.display(), i.problems.join("; ")),
        None => "No model and no Bonsai-demo folder is set or found (the user chooses one with `bh3 models use \
                 <file.gguf>` or `bh3 install set <DIR>`)."
            .to_string(),
    });
    match &status.gpu {
        Some(g) => {
            let mut line = format!(
                "GPU: {}, {} of {} used, {} °C",
                g.info.name,
                gpu::fmt_mb(g.info.mem_used_mb),
                gpu::fmt_mb(g.info.mem_total_mb),
                g.info.temp_c
            );
            if !g.other_processes.is_empty() {
                let names: Vec<String> = g.other_processes.iter().map(gpu::describe_process).collect();
                line.push_str(&format!("; other programs on it: {}", names.join(", ")));
            }
            line.push('.');
            parts.push(line);
            if let Some(busy) = g.busy.as_ref().filter(|_| no_server) {
                parts.push(format!("A start would be refused now: {busy}"));
            }
        }
        None => parts.push("No NVIDIA GPU status (nvidia-smi is missing?).".to_string()),
    }
    Ok(ToolOutput::ok(parts.join(" "), data))
}

fn tool_write(ctx: &mut Ctx, args: &ToolArgs<'_>) -> Result<ToolOutput, CliError> {
    let mode = mode_arg(args, "mode")?.unwrap_or_default();
    let request = normalize_text(args.text("request")?.unwrap_or_default());
    let context = context_args(args)?;
    let gen = gen_args(args)?;
    let images = args.texts("images")?;
    if images.len() > request::max_refs(mode) {
        return Err(CliError::usage(format!(
            "write_prompt: {mode} prompts use at most {} pictures",
            request::max_refs(mode)
        )));
    }
    let save_history = args.flag("save_history")?;
    ctx.auto_start = args.flag("auto_start")?;
    let cfg = ctx.config();
    let mut session = None;
    let mut request = request;
    let video = args.text("video")?.map(str::trim).filter(|p| !p.is_empty());
    if let Some(path) = video {
        let role = video_role_arg(args, "video_role")?.unwrap_or_default();
        let describe = args.flag("describe_video")?.unwrap_or(true);
        let fill = VideoFill { describe, use_cache: true, dry_run: false };
        let found = (Path::new(path), role, context.duration);
        request = with_video_lines(ctx, mode, &request, found, fill, &RunArgs::default(), &mut session)?;
    }
    let request = with_lora_lines(&request, &context.loras()?);
    let mut job = text_job(mode, &request, gen.apply(cfg.writer_params.clone()))?;
    job.lint_ctx = context.apply(job.lint_ctx.clone())?;
    job.save_history = save_history.unwrap_or(cfg.save_history);
    job.sections = cfg.video_sections && !args.flag("one_call")?.unwrap_or(false);
    for path in images {
        job.images.push(ImageAttachment::from_file(Path::new(path)).map_err(CliError::from)?);
    }
    let done = run_job(ctx, &job, &RunArgs::default(), Vec::new(), session)?;
    Ok(prompt_output(&job, &done))
}

fn tool_scan_video(ctx: &mut Ctx, args: &ToolArgs<'_>) -> Result<ToolOutput, CliError> {
    let path = PathBuf::from(args.text("path")?.unwrap_or_default().trim());
    if path.as_os_str().is_empty() {
        return Err(CliError::usage("scan_video: 'path' is empty"));
    }
    let video_args = VideoArgs {
        video: path,
        role: video_role_arg(args, "role")?.unwrap_or_default(),
        cuts: cuts_arg(args, "cuts")?,
        threshold: args.number("threshold", 0.05, 0.95)?.map_or(video::DEFAULT_THRESHOLD, |t| t as f32),
        describe: args.flag("describe")?.unwrap_or(true),
        no_cache: args.flag("no_cache")?.unwrap_or(false),
        ffmpeg: None,
        run: RunArgs::default(),
    };
    ctx.auto_start = args.flag("auto_start")?;
    let done = run_video(ctx, &video_args)?;
    let warnings: Vec<String> = done.warnings.iter().map(|w| tool_text(w)).collect();
    let mut text = done.text();
    for warning in &warnings {
        text.push_str(&format!("\n\nWarning: {warning}"));
    }
    let mut data = value_of(&done.json());
    data["warnings"] = json!(warnings);
    Ok(ToolOutput::ok(text, data))
}

fn tool_describe(ctx: &mut Ctx, args: &ToolArgs<'_>) -> Result<ToolOutput, CliError> {
    let path = PathBuf::from(args.text("path")?.unwrap_or_default().trim());
    let role = match args.text("role")? {
        None => RefRole::Person,
        Some(text) => {
            text.parse().map_err(|_| args.bad("role", "a role such as \"person\", \"place\" or \"first-frame\""))?
        }
    };
    let use_cache = !args.flag("no_cache")?.unwrap_or(false);
    ctx.auto_start = args.flag("auto_start")?;
    let done = run_describe(ctx, &path, role, crate::describe::Look::default(), use_cache, &RunArgs::default())?;
    let warnings: Vec<String> = done.warnings.iter().map(|w| tool_text(w)).collect();
    let mut text = done.described.description.clone();
    for warning in &warnings {
        text.push_str(&format!("\n\nWarning: {warning}"));
    }
    let mut data = value_of(&done.json());
    data["warnings"] = json!(warnings);
    Ok(ToolOutput::ok(text, data))
}

fn tool_fix(ctx: &mut Ctx, args: &ToolArgs<'_>) -> Result<ToolOutput, CliError> {
    let fix = args.text("fix")?.map(normalize_text);
    let from_lint = args.flag("from_lint")?.unwrap_or(false);
    let remove_loras = owned(args.texts("remove_loras")?);
    let lora_change = !remove_loras.is_empty() || !args.texts("loras")?.is_empty();
    if fix.is_some() && from_lint || (fix.is_none() && !from_lint && !lora_change) {
        return Err(CliError::usage(
            "fix_prompt: pass either fix (what to change) or from_lint: true (or only loras / remove_loras)",
        ));
    }
    if fix.as_deref().is_some_and(|f| f.trim().is_empty()) {
        return Err(CliError::usage("fix_prompt: 'fix' is empty: say what to change"));
    }
    let text = args.text("prompt")?.map(str::to_string);
    let history_id = args.text("history_id")?;
    if text.is_some() && history_id.is_some() {
        return Err(CliError::usage("fix_prompt: pass either history_id (a saved prompt) or prompt, not both"));
    }
    if text.as_deref().is_some_and(|t| t.trim().is_empty()) {
        return Err(CliError::usage("fix_prompt: 'prompt' is empty"));
    }
    let mode = mode_arg(args, "mode")?;
    if mode.is_some() && text.is_none() {
        return Err(CliError::usage("fix_prompt: mode is for a prompt given in prompt (a saved one keeps its kind)"));
    }
    let id = history_id.map_or("last", str::trim);
    check_history_id(id)?;
    let two_steps = args.flag("two_steps")?;
    let fix_args = FixArgs {
        id: Some(id.to_string()),
        last: false,
        file: None,
        stdin: false,
        mode,
        text,
        fix,
        from_lint,
        remove_loras,
        one_step: two_steps == Some(false),
        two_steps: two_steps == Some(true),
        context: context_args(args)?,
        gen: gen_args(args)?,
        prompt: PromptArgs::default(),
        run: RunArgs::default(),
    };
    let save_history = args.flag("save_history")?;
    ctx.auto_start = args.flag("auto_start")?;
    let (mut job, warnings) = fix_job(ctx, &fix_args)?;
    if let Some(save) = save_history {
        job.save_history = save;
    }
    let done = run_job(ctx, &job, &fix_args.run, warnings, None)?;
    Ok(prompt_output(&job, &done))
}

/// structuredContent of `write_prompt` / `fix_prompt`.
#[derive(Debug, Serialize)]
struct PromptJson<'a> {
    prompt: &'a str,
    mode: Mode,
    lint: LintJson<'a>,
    lint_context: &'a LintContext,
    history_id: Option<&'a str>,
    parent_id: Option<&'a str>,
    started_server: bool,
    finish_reason: &'a str,
    timings: Option<&'a Timings>,
    warnings: Vec<String>,
}

/// The prompt first, then a blank line and the check summary, the history id and the warnings.
fn prompt_output(job: &WriteJob, done: &JobRun) -> ToolOutput {
    let outcome = &done.outcome;
    let warnings: Vec<String> = done.warnings.iter().map(|w| tool_text(w)).collect();
    let mut lines = vec![
        outcome.prompt.clone(),
        String::new(),
        format!("Check: {} ({})", score_words(&outcome.lint), context_words(&done.lint_context)),
    ];
    lines.extend(
        outcome.lint.issues.iter().filter(|i| i.severity != Severity::Info).map(|i| format!("  {}", issue_line(i))),
    );
    if let Some(id) = &outcome.history_id {
        lines.push(format!("History id: {id}"));
    }
    lines.extend(warnings.iter().map(|w| format!("Warning: {w}")));
    let data = value_of(&PromptJson {
        prompt: &outcome.prompt,
        mode: outcome.lint.mode,
        lint: LintJson::new(&outcome.lint),
        lint_context: &done.lint_context,
        history_id: outcome.history_id.as_deref(),
        parent_id: job.followup.as_ref().and_then(|f| f.parent_id.as_deref()),
        started_server: done.session.started,
        finish_reason: &outcome.result.finish_reason,
        timings: outcome.result.timings.as_ref(),
        warnings,
    });
    ToolOutput::ok(lines.join("\n"), data)
}

fn tool_lint(_ctx: &mut Ctx, args: &ToolArgs<'_>) -> Result<ToolOutput, CliError> {
    let prompt = normalize_text(args.text("prompt")?.unwrap_or_default());
    if prompt.trim().is_empty() {
        return Err(CliError::usage("lint_prompt: 'prompt' is empty"));
    }
    let mode = mode_arg(args, "mode")?.unwrap_or_default();
    let lint_ctx = context_args(args)?.apply(LintContext { mode, ..LintContext::default() })?;
    let report = lint::lint(&prompt, &lint_ctx);
    let data = value_of(&LintCmdJson { lint: LintJson::new(&report), context: &lint_ctx });
    Ok(ToolOutput::ok(lint_text(&report, &lint_ctx), data))
}

fn tool_length(_ctx: &mut Ctx, args: &ToolArgs<'_>) -> Result<ToolOutput, CliError> {
    let seconds = args.seconds("seconds")?.unwrap_or_default();
    let row = LengthRow::of(seconds);
    let text = format!(
        "{} s: H3 renders {} frames = {} s real (shot times use {}). At most {} suggested; the \
         largest size that rendered on the 8 GB laptop is {} MP.",
        fmt_num(seconds),
        row.frames,
        row.real,
        row.real,
        plural(row.max_cuts as usize, "cut"),
        row.max_megapixels
    );
    let data = json!({
        "seconds": row.seconds,
        "frames": row.frames,
        "real_seconds": row.real_s,
        "real_text": row.real,
        "suggested_max_cuts": row.max_cuts,
        "laptop_max_megapixels": row.max_megapixels,
    });
    Ok(ToolOutput::ok(text, data))
}

fn tool_guide(_ctx: &mut Ctx, args: &ToolArgs<'_>) -> Result<ToolOutput, CliError> {
    let topic = match args.text("mode")? {
        None => GuideTopic::Mode(Mode::R2v),
        Some(text) if Mode::is_removed_name(text) => {
            return Err(CliError::usage(format!("get_guide: 'mode': {}", crate::gen::F2V_REMOVED)));
        }
        Some(text) => parse_guide(text).map_err(|_| args.bad("mode", "\"r2v\" or \"video\""))?,
    };
    let (item, mode) = match topic {
        GuideTopic::Mode(mode) => (topic.item(), mode),
        GuideTopic::Video => (LibraryItem::GuideVideo, Mode::R2v),
    };
    let url = crate::GUIDE_REF_URL;
    let library = Library::load();
    let guide = library.text(item);
    let data = json!({ "mode": mode, "text": guide, "official_guide": url, "overridden": library.is_overridden(item) });
    Ok(ToolOutput::ok(format!("{}\n\nOfficial MiniMax guide: {url}", guide.trim_end()), data))
}

fn tool_templates(_ctx: &mut Ctx, args: &ToolArgs<'_>) -> Result<ToolOutput, CliError> {
    let wanted = mode_arg(args, "mode")?;
    let templates = Library::load().templates();
    let shown: Vec<TemplateJson<'_>> = templates
        .iter()
        .enumerate()
        .filter(|(_, t)| wanted.is_none_or(|mode| t.mode == mode))
        .map(|(i, template)| TemplateJson { number: i + 1, template })
        .collect();
    let blocks: Vec<String> = shown
        .iter()
        .map(|t| {
            let template = t.template;
            format!(
                "{}. {} ({}, id {})\n{}",
                t.number,
                template.title,
                template.mode,
                template.id,
                template.text.trim_end()
            )
        })
        .collect();
    let text = if blocks.is_empty() { "No templates.".to_string() } else { blocks.join("\n\n") };
    Ok(ToolOutput::ok(text, json!({ "templates": value_of(&shown) })))
}

fn tool_loras(_ctx: &mut Ctx, _args: &ToolArgs<'_>) -> Result<ToolOutput, CliError> {
    let list = loras::load_saved()?;
    let lines: Vec<String> = list
        .loras
        .iter()
        .map(|l| {
            let triggers: Vec<String> = l.clean_triggers().iter().map(|t| format!("\"{t}\"")).collect();
            let hint = if l.hint.trim().is_empty() { String::new() } else { format!(" - {}", l.hint.trim()) };
            format!("{}: {}{hint}", l.label(), triggers.join("; "))
        })
        .collect();
    let text = if lines.is_empty() {
        "No saved LoRAs (the user saves them in the app's Write form or with `bh3 loras add`).".to_string()
    } else {
        lines.join(
            "
",
        )
    };
    Ok(ToolOutput::ok(text, json!({ "loras": value_of(&list.loras) })))
}

fn tool_history(_ctx: &mut Ctx, args: &ToolArgs<'_>) -> Result<ToolOutput, CliError> {
    let limit = args.integer("limit", 1, MAX_LIST_LIMIT)?.map_or(DEFAULT_HISTORY_LIMIT, |n| n as usize);
    let query = args.text("search")?.unwrap_or_default();
    let starred = args.flag("starred")?.unwrap_or(false);
    let entries: Vec<HistoryEntry> =
        history::list().into_iter().filter(|e| !starred || e.starred).filter(|e| e.matches(query)).collect();
    let shown = &entries[..entries.len().min(limit)];
    let mut lines: Vec<String> = shown
        .iter()
        .map(|e| {
            let score = e.lint_score.map_or_else(|| "-".to_string(), |s| s.to_string());
            let star = if e.starred { "* " } else { "" };
            let fix = e.parent_id.as_ref().map(|p| format!(" (fix of {p})")).unwrap_or_default();
            format!(
                "{}  {}  {}  score {score}, {}  {star}{}{fix}",
                e.id,
                e.short_date(),
                e.mode,
                plural(e.lint_errors, "error"),
                e.title
            )
        })
        .collect();
    if lines.is_empty() {
        lines.push("No saved prompts.".to_string());
    } else if shown.len() < entries.len() {
        lines.push(format!("({} of {} shown)", shown.len(), entries.len()));
    }
    let data = json!({ "entries": value_of(&shown.iter().map(HistorySummary::of).collect::<Vec<_>>()), "total": entries.len() });
    Ok(ToolOutput::ok(lines.join("\n"), data))
}

fn tool_entry(_ctx: &mut Ctx, args: &ToolArgs<'_>) -> Result<ToolOutput, CliError> {
    let id = args.text("id")?.unwrap_or_default().trim();
    check_history_id(id)?;
    let entry = find_entry(id)?;
    let lint_ctx = writer::entry_lint_context(&entry);
    let report = lint::lint(&entry.output, &lint_ctx);
    let mut data = value_of(&entry);
    data["lint"] = value_of(&LintJson::new(&report));
    let mut lines = vec![
        entry_text(&entry),
        String::new(),
        format!("Check: {} ({})", score_words(&report), context_words(&lint_ctx)),
    ];
    lines.extend(report.issues.iter().filter(|i| i.severity != Severity::Info).map(|i| format!("  {}", issue_line(i))));
    Ok(ToolOutput::ok(lines.join("\n"), data))
}

fn tool_start(ctx: &mut Ctx, args: &ToolArgs<'_>) -> Result<ToolOutput, CliError> {
    let start = StartArgs {
        wait: args.flag("wait")?.unwrap_or(true),
        timeout: args.integer("timeout_s", 1, 86_400)?,
        force: args.flag("force")?.unwrap_or(false),
    };
    let action = start_server(ctx, &start, false)?;
    Ok(ToolOutput::ok(tool_text(&action.message), value_of(&action)))
}

fn tool_stop(ctx: &mut Ctx, _args: &ToolArgs<'_>) -> Result<ToolOutput, CliError> {
    let action = stop_server(ctx)?;
    // The messages name the model ("Qwen3.8 27B Q4 stopped: ...").
    let text = if action.stopped {
        format!("{} write_prompt starts it again when it is needed.", action.message)
    } else {
        format!("{} Nothing was stopped.", action.message)
    };
    Ok(ToolOutput::ok(text, value_of(&action)))
}

/// structuredContent of `chat`.
#[derive(Debug, Serialize)]
struct ChatToolJson<'a> {
    content: &'a str,
    reasoning: &'a str,
    finish_reason: &'a str,
    timings: Option<&'a Timings>,
    started_server: bool,
    warnings: Vec<String>,
}

fn tool_chat(ctx: &mut Ctx, args: &ToolArgs<'_>) -> Result<ToolOutput, CliError> {
    let message = normalize_text(args.text("message")?.unwrap_or_default());
    if message.trim().is_empty() {
        return Err(CliError::usage("chat: 'message' is empty"));
    }
    let system = args.text("system")?.unwrap_or_default().trim();
    let gen = gen_args(args)?;
    ctx.auto_start = args.flag("auto_start")?;
    let mut messages = Vec::new();
    match system.to_ascii_lowercase().as_str() {
        "" | "none" | "off" | "no" => {}
        "r2v" => messages.push(ChatMessage::system(Library::load().system_prompt(Mode::R2v))),
        removed if Mode::is_removed_name(removed) => {
            return Err(CliError::usage(format!("chat: 'system': {}", crate::gen::F2V_REMOVED)));
        }
        _ => messages.push(ChatMessage::system(normalize_text(system))),
    }
    messages.push(ChatMessage::user(message.trim()));
    let params = gen.apply(ctx.config().chat_params.clone());
    let done = run_chat(ctx, &messages, &params, &RunArgs::default())?;
    let result = &done.result;
    let warnings: Vec<String> = done.warnings.iter().map(|w| tool_text(w)).collect();
    let mut text = result.content.trim().to_string();
    for warning in &warnings {
        text.push_str(&format!("\n\nWarning: {warning}"));
    }
    let data = value_of(&ChatToolJson {
        content: result.content.trim(),
        reasoning: result.reasoning.trim(),
        finish_reason: &result.finish_reason,
        timings: result.timings.as_ref(),
        started_server: done.session.started,
        warnings,
    });
    Ok(ToolOutput::ok(text, data))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;

    fn offline_ctx() -> Ctx {
        Ctx::new(&GlobalArgs { url: Some("http://127.0.0.1:9".to_string()), ..GlobalArgs::default() })
    }

    fn reply(server: &Server<'_>, text: &str) -> Option<Value> {
        server.handle_text(text).map(|reply| {
            assert!(!reply.contains('\n'), "one line per message: {reply}");
            serde_json::from_str(&reply).unwrap()
        })
    }

    #[test]
    fn protocol_versions_are_negotiated() {
        assert_eq!(negotiate(Some("2025-03-26")), "2025-03-26");
        assert_eq!(negotiate(Some("2024-11-05")), "2024-11-05");
        assert_eq!(negotiate(Some("2099-01-01")), LATEST_PROTOCOL);
        assert_eq!(negotiate(None), LATEST_PROTOCOL);
        let init = initialize_result(Some(&json!({ "protocolVersion": "2025-03-26" })));
        assert_eq!(init["protocolVersion"], "2025-03-26");
        assert_eq!(init["serverInfo"]["name"], "bonsai-h3-writer");
        assert_eq!(init["capabilities"]["tools"]["listChanged"], false);
    }

    #[test]
    fn requests_notifications_and_bad_messages() {
        let ctx = offline_ctx();
        let server = Server::new(&ctx);
        let ping = reply(&server, r#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#);
        assert_eq!(ping, Some(json!({ "jsonrpc": "2.0", "id": 7, "result": {} })));
        assert_eq!(reply(&server, r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#), None);
        assert_eq!(reply(&server, r#"{"jsonrpc":"2.0","method":"ping"}"#), None, "no id: a notification");
        assert_eq!(reply(&server, r#"{"jsonrpc":"2.0","id":"a","result":{}}"#), None, "a response");
        assert_eq!(reply(&server, " \r"), None, "a blank line");
        let parse = reply(&server, "{not json").unwrap();
        assert_eq!((&parse["id"], &parse["error"]["code"]), (&Value::Null, &json!(PARSE_ERROR)));
        for bad in [
            r#"{"jsonrpc":"2.0","id":{"x":1},"method":"ping"}"#,
            r#"{"id":1,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":1}"#,
            "42",
            "[]",
        ] {
            assert_eq!(reply(&server, bad).unwrap()["error"]["code"], INVALID_REQUEST, "{bad}");
        }
        let unknown = reply(&server, r#"{"jsonrpc":"2.0","id":1,"method":"resources/list"}"#).unwrap();
        assert_eq!(unknown["error"]["code"], METHOD_NOT_FOUND);
        let batch = reply(
            &server,
            r#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/initialized"},
                {"jsonrpc":"2.0","id":"b","method":"ping"}]"#
                .replace('\n', " ")
                .as_str(),
        )
        .unwrap();
        let ids: Vec<&Value> = batch.as_array().unwrap().iter().map(|r| &r["id"]).collect();
        assert_eq!(ids, [&json!(1), &json!("b")]);
        assert_eq!(reply(&server, r#"[{"jsonrpc":"2.0","method":"notifications/initialized"}]"#), None);
        let list = reply(&server, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"cursor":"x"}}"#);
        assert_eq!(list.unwrap()["result"]["tools"].as_array().map(Vec::len), Some(15));
    }

    #[test]
    fn tools_are_listed_with_their_schemas() {
        let tools = tools();
        let mut names: Vec<&str> = tools.iter().map(|t| t.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 15, "{names:?}");
        assert!(names.contains(&"list_loras"), "{names:?}");
        assert!(names.contains(&"scan_video"), "{names:?}");
        assert!(names.contains(&"describe_image"), "{names:?}");
        for tool in &tools {
            let definition = tool.definition();
            let schema = &definition["inputSchema"];
            assert_eq!(schema["type"], "object", "{}", tool.name);
            assert_eq!(schema["additionalProperties"], false);
            let properties = schema["properties"].as_object().unwrap();
            for key in tool.required {
                assert!(properties.contains_key(*key), "{}: {key}", tool.name);
            }
            for (key, property) in properties {
                assert!(property["description"].as_str().is_some_and(|d| !d.is_empty()), "{}: {key}", tool.name);
            }
            assert_eq!(definition["annotations"]["openWorldHint"], false);
            assert_eq!(definition["annotations"]["destructiveHint"], tool.name == "stop_bonsai");
        }
    }

    #[test]
    fn tool_arguments_are_checked() {
        let tools = tools();
        let lint = tools.iter().find(|t| t.name == "lint_prompt").unwrap();
        let map = |value: Value| value.as_object().unwrap().clone();
        let unknown = map(json!({ "prompt": "x", "bogus": 1 }));
        assert!(ToolArgs::check(lint, &unknown).err().unwrap().message.contains("unknown argument 'bogus'"));
        let missing = map(json!({ "mode": "r2v", "prompt": null }));
        assert!(ToolArgs::check(lint, &missing).err().unwrap().message.contains("'prompt' is required"));

        let lenient = map(json!({
            "prompt": "x", "duration_s": "6.5", "refs": 2.0, "first_frame_pinned": "yes", "triggers": null,
            "mode": "REF"
        }));
        let args = ToolArgs::check(lint, &lenient).unwrap();
        assert_eq!(args.seconds("duration_s").unwrap(), Some(6.5));
        assert_eq!(args.integer("refs", 1, 9).unwrap(), Some(2));
        assert_eq!(args.flag("first_frame_pinned").unwrap(), Some(true));
        assert!(args.texts("triggers").unwrap().is_empty());
        assert_eq!(mode_arg(&args, "mode").unwrap(), Some(Mode::R2v));
        // The removed first-frame mode is an error that says so, and has_last_frame is no argument.
        let removed = map(json!({ "prompt": "x", "mode": "f2v" }));
        let removed = ToolArgs::check(lint, &removed).unwrap();
        let err = mode_arg(&removed, "mode").unwrap_err();
        assert_eq!(err.code, EXIT_USAGE);
        assert!(err.message.contains("f2v (first-frame) mode was removed"), "{}", err.message);
        let old = map(json!({ "prompt": "x", "has_last_frame": true }));
        assert!(ToolArgs::check(lint, &old).err().unwrap().message.contains("unknown argument 'has_last_frame'"));

        let wrong =
            map(json!({ "prompt": 5, "duration_s": 0, "refs": 2.5, "first_frame_pinned": "maybe", "mode": "t2v" }));
        let args = ToolArgs::check(lint, &wrong).unwrap();
        assert!(args.text("prompt").is_err());
        assert!(args.seconds("duration_s").is_err());
        assert!(args.integer("refs", 1, 9).is_err());
        assert!(args.flag("first_frame_pinned").is_err());
        let err = mode_arg(&args, "mode").unwrap_err();
        assert_eq!((err.code, err.message.as_str()), (EXIT_USAGE, "lint_prompt: 'mode' must be \"r2v\""));
    }

    #[test]
    fn cancellations_before_and_during_a_call() {
        static FLAG: AtomicBool = AtomicBool::new(false);
        let mut calls = Calls::new(&FLAG);
        calls.cancel(&json!(1));
        assert!(!calls.begin(&json!(1)), "cancelled before it started");
        assert!(calls.begin(&json!(2)));
        calls.cancel(&json!("other"));
        assert!(!FLAG.load(Ordering::SeqCst), "another request");
        calls.cancel(&json!(2));
        assert!(FLAG.load(Ordering::SeqCst), "the running call");
        calls.end();
        assert!(calls.begin(&json!(3)));
        assert!(!FLAG.load(Ordering::SeqCst), "a new call clears the flag");
        for i in 0..100 {
            calls.cancel(&json!(format!("x{i}")));
        }
        assert_eq!(calls.early.len(), MAX_EARLY_CANCELS);

        let batch = json!([
            { "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 4, "reason": "x" } },
            { "jsonrpc": "2.0", "id": 5, "method": "ping" }
        ]);
        assert_eq!(cancelled_ids(&batch), [&json!(4)]);
    }

    #[test]
    fn offline_tools_answer_through_the_protocol() {
        let ctx = offline_ctx();
        let server = Server::new(&ctx);
        let call = |name: &str, arguments: Value| {
            let request = json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": arguments }
            });
            reply(&server, &request.to_string()).unwrap()
        };
        let good = include_str!("../../tests/fixtures/good_r2v_e1.txt");
        let lint =
            call("lint_prompt", json!({ "prompt": good, "duration_s": 3, "refs": 1, "first_frame_pinned": false }));
        let result = &lint["result"];
        assert_eq!((&result["isError"], &result["structuredContent"]["ok"]), (&json!(false), &json!(true)), "{lint}");
        assert_eq!(result["structuredContent"]["context"]["duration_s"], 3.0);
        assert!(result["content"][0]["text"].as_str().unwrap().contains("OK: no errors."));

        let guide = call("get_guide", json!({ "mode": "video" }));
        let text = guide["result"]["content"][0]["text"].as_str().unwrap_or_default();
        assert!(text.starts_with("# Motion prompts from a reference video"), "{guide}");
        assert!(text.contains("VIDEO_PROMPT_WRITING_GUIDE_ref_en.md"));
        let bad = call("get_guide", json!({ "mode": "dance" }));
        assert_eq!(bad["result"]["isError"], true);

        let length = call("clip_length", json!({ "seconds": 6 }));
        assert_eq!(length["result"]["structuredContent"]["real_text"], "6.58");
        assert_eq!(length["result"]["structuredContent"]["frames"], 158);

        // A bad value is a failed tool call; an unknown tool or arguments that are no object are
        // protocol errors.
        let negative = call("clip_length", json!({ "seconds": -1 }));
        assert_eq!(negative["result"]["isError"], true);
        assert_eq!(negative["result"]["structuredContent"]["kind"], "usage");
        assert_eq!(call("no_such_tool", json!({}))["error"]["code"], INVALID_PARAMS);
        assert_eq!(call("clip_length", json!([6]))["error"]["code"], INVALID_PARAMS);
        // Refused before any file is read.
        let outside = call("get_history_entry", json!({ "id": "../x" }));
        assert_eq!(outside["result"]["isError"], true);
        let both = call("fix_prompt", json!({ "fix": "Make it longer.", "from_lint": true }));
        assert_eq!(both["result"]["isError"], true);
        // A pasted prompt instead of a saved one: not both, and mode only with it.
        for (args, says) in [
            (json!({ "prompt": "x", "history_id": "last", "from_lint": true }), "not both"),
            (json!({ "prompt": " ", "from_lint": true }), "'prompt' is empty"),
            (json!({ "mode": "r2v", "from_lint": true }), "mode is for a prompt"),
            (json!({ "prompt": "x", "mode": "f2v", "from_lint": true }), "f2v (first-frame) mode was removed"),
        ] {
            let result = &call("fix_prompt", args)["result"];
            assert_eq!(result["isError"], true, "{says}");
            assert_eq!(result["structuredContent"]["kind"], "usage", "{says}");
            let text = result["content"][0]["text"].as_str().unwrap();
            assert!(text.contains(says), "{says}: {text}");
        }
    }

    #[test]
    fn cli_hints_become_tool_names() {
        assert_eq!(
            tool_text("Qwen3.8 27B Q4 is not running at http://x (auto_start is off in the settings). Start it with `bh3 start --wait`."),
            "Qwen3.8 27B Q4 is not running at http://x (auto_start is off in the settings). Start it with start_bonsai."
        );
        assert!(tool_text("thinking used all 1500 tokens: use --thinking off or raise --max-tokens")
            .ends_with("use thinking \"off\" or raise max_tokens"));
        assert_eq!(
            tool_text("cancelled (Ctrl+C): the request to Bonsai was aborted"),
            "cancelled: the request to Bonsai was aborted"
        );
        assert_eq!(
            tool_text("--refs 10: r2v prompts use at most 9 pictures"),
            "refs 10: r2v prompts use at most 9 pictures"
        );
        assert!(tool_text("Not starting Bonsai: x.\nClose the other program, or start the model anyway with `bh3 start --force --wait` and run this command again.")
            .ends_with("with the start_bonsai tool (force: true) and call this tool again."));
    }

    #[test]
    fn history_ids_stay_inside_the_history_folder() {
        for ok in ["last", "20261028-121637-817", "20261028-121637-817-2"] {
            assert!(check_history_id(ok).is_ok(), "{ok}");
        }
        for bad in ["", "../x", "..\\x", "a/b", "C:x", ".hidden", "a b"] {
            assert!(check_history_id(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn values_keep_f32_numbers_short() {
        let ctx = LintContext { mode: Mode::R2v, duration_s: Some(6.58), ..LintContext::default() };
        assert_eq!(value_of(&ctx)["duration_s"].to_string(), "6.58");
        assert_eq!(value_of(&GenParams::prompt_writer())["temperature"].to_string(), "0.4");
    }
}
