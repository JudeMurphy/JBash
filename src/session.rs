//! Private JSONL transport for a trusted runner. A session is a full shell,
//! never a permission boundary or an MCP server.
use crate::core::Core;
use base64::{Engine, engine::general_purpose::STANDARD};
use brush_core::{
    Shell, SourceInfo,
    openfiles::{OpenFile, Stream},
};
use futures::{StreamExt, stream::FuturesUnordered};
use serde::{
    Deserialize,
    de::{MapAccess, Visitor, value::MapAccessDeserializer},
};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
        unix::process::ExitStatusExt,
    },
    path::Path,
    process::Stdio,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::{process::Command, task::JoinHandle};

const FRAME: usize = 64 << 10;
const CAP: usize = 128 << 10;

// Serde also accepts positional arrays for named structs. Require JSON objects
// on the wire without converting to Value (which would lose duplicate keys).
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Fields<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Fields<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }
        d.deserialize_map(Fields(std::marker::PhantomData))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: Value,
    #[serde(default, deserialize_with = "nonnull")]
    script: Option<String>,
    #[serde(default, deserialize_with = "nonnull")]
    plan: Option<Vec<Object<Step>>>,
    #[serde(default, deserialize_with = "nonnull")]
    reads: Option<Vec<Vec<String>>>,
}

// Reject ambiguous operations, including explicit nulls and duplicate fields.
fn nonnull<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    argv: Vec<String>,
    #[serde(default)]
    after: Vec<usize>,
}

// Most scripts use only shell builtins. Keep their output directly in memory.
// On the first external command a real pipe takes over. Its drain inherits
// the prefix and byte count so mixed builtin and child writes stay ordered.
#[derive(Default, Clone)]
struct Capture(Arc<Inner>);

#[derive(Default)]
struct Inner {
    writer: OnceLock<io::PipeWriter>,
    state: Mutex<Buffer>,
    done: Arc<AtomicBool>,
}

type Drain = JoinHandle<io::Result<(Vec<u8>, u64)>>;

#[derive(Default)]
struct Buffer {
    data: Vec<u8>,
    total: u64,
    reader: Option<Drain>,
}

impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut state = self.0.state.lock().unwrap();
        if let Some(writer) = self.0.writer.get() {
            drop(state);
            return (&*writer).write(buf);
        }
        let count = buf.len().min(CAP - state.data.len());
        state.data.extend_from_slice(&buf[..count]);
        state.total += buf.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for Capture {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::from_raw_os_error(nix::libc::EBADF))
    }
}

impl Stream for Capture {
    fn clone_box(&self) -> Box<dyn Stream> {
        Box::new(self.clone())
    }
    fn can_batch_output(&self) -> bool {
        // The foreground request owns the capture, the shell descriptor and the
        // copy under inspection. Another handle or an external pipe can interleave.
        Arc::strong_count(&self.0) == 3
            && self.is_memory_capture()
            && !self.0.done.load(Ordering::Acquire)
    }
    fn is_memory_capture(&self) -> bool {
        self.0.writer.get().is_none()
    }
    fn try_clone_to_owned(&self) -> Result<OwnedFd, brush_core::Error> {
        Ok(self.pipe()?.as_fd().try_clone_to_owned()?)
    }
    fn try_borrow_as_fd(&self) -> Result<BorrowedFd<'_>, brush_core::Error> {
        Ok(self.pipe()?.as_fd())
    }
}

impl Capture {
    fn open_file(&self) -> OpenFile {
        OpenFile::Stream(Box::new(self.clone()))
    }

    fn pipe(&self) -> io::Result<&io::PipeWriter> {
        let mut state = self.0.state.lock().unwrap();
        if self.0.writer.get().is_none() {
            let (mut input, writer) = brush_core::sys::pipes::pipe()?;
            let mut data = std::mem::take(&mut state.data);
            let mut total = state.total;
            let done = self.0.done.clone();
            state.reader = Some(tokio::task::spawn_blocking(move || {
                use nix::poll::{PollFd, PollFlags, poll};
                let mut buf = [0; 8192];
                loop {
                    // A background descendant may retain a writer. Once the
                    // foreground is done, drain what is ready and stop waiting.
                    if done.load(Ordering::Acquire) {
                        // Snapshot queued bytes once. A continuously writing descendant
                        // must not keep this request open or write into another frame.
                        let mut queued: std::ffi::c_int = 0;
                        // SAFETY: input owns this live pipe and queued is writable.
                        if unsafe {
                            nix::libc::ioctl(input.as_raw_fd(), nix::libc::FIONREAD, &mut queued)
                        } < 0
                        {
                            return Err(io::Error::last_os_error());
                        }
                        let mut tail = input.take(queued as u64);
                        let mut prefix = Read::by_ref(&mut tail).take((CAP - data.len()) as u64);
                        total += prefix.read_to_end(&mut data)? as u64;
                        total += io::copy(&mut tail, &mut io::sink())?;
                        break;
                    }
                    let mut fds = [PollFd::new(input.as_fd(), PollFlags::POLLIN)];
                    match poll(&mut fds, 100u16) {
                        Ok(0) | Err(nix::errno::Errno::EINTR) => continue,
                        Err(e) => return Err(e.into()),
                        Ok(_) => (),
                    }
                    let n = input.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    data.extend_from_slice(&buf[..n.min(CAP - data.len())]);
                    total += n as u64;
                }
                Ok((data, total))
            }));
            self.0.writer.set(writer).unwrap();
        }
        Ok(self.0.writer.get().unwrap())
    }

    async fn finish(self, row: &mut Value, key: &str) -> io::Result<()> {
        let state = std::mem::take(&mut *self.0.state.lock().unwrap());
        self.0.done.store(true, Ordering::Release);
        drop(self);
        let (data, total) = match state.reader {
            Some(reader) => reader.await??,
            None => (state.data, state.total),
        };
        if total > CAP as u64 {
            row[format!("{key}_truncated")] = json!(true);
            row[format!("{key}_bytes")] = total.into();
        }
        // Every supported location contains a colon. Most progress logs
        // need neither a lossy UTF-8 conversion nor a per-line scan.
        if key == "stderr" && data.contains(&b':') {
            let hints = diagnostics(&String::from_utf8_lossy(&data));
            if !hints.is_empty() {
                row["diagnostics"] = hints.into();
            }
        }
        match String::from_utf8(data) {
            Ok(s) => row[key] = s.into(),
            Err(e) => row[format!("{key}_base64")] = STANDARD.encode(e.as_bytes()).into(),
        }
        Ok(())
    }
}

// Compiler-style file:line:column locations are hints. Keep the raw stderr too.
fn diagnostics(input: &str) -> Vec<Value> {
    input
        .lines()
        .filter_map(|s| {
            if let Some(location) = s.strip_prefix("error: session: syntax error at line ") {
                let (line, column) = location.split_once(" col ")?;
                return Some(json!({"file":"session","line":line.parse::<u32>().ok()?,
                "column":column.parse::<u32>().ok()?,"message":"syntax error"}));
            }
            let (file, loc) = s.split_once(':')?;
            let (line, loc) = loc.split_once(':')?;
            let line = line.parse::<u32>().ok()?;
            let (column, message) = loc.split_once(':').unwrap_or_else(|| (loc.trim_end(), ""));
            let column = column.parse::<u32>().ok()?;
            let file = file.trim_start();
            let file = file.strip_prefix("--> ").unwrap_or(file);
            if file.is_empty() || line == 0 || column == 0 {
                return None;
            }
            Some(json!({"file":file,"line":line,"column":column,"message":message.trim()}))
        })
        .take(16)
        .collect()
}

#[test]
fn location_hints_preserve_whitespace_and_limit() {
    let log = "noise\nfile:0:1\nx:2:3 :invalid\n  --> lib.rs:2:3   \r\n\t東京 :+4:5: msg: more \n";
    assert_eq!(
        diagnostics(log),
        vec![
            json!({"file":"lib.rs","line":2,"column":3,"message":""}),
            json!({"file":"東京 ","line":4,"column":5,"message":"msg: more"}),
        ]
    );
    assert_eq!(diagnostics(&log.repeat(32)).len(), 16);
}

async fn script(shell: &mut Shell, code: Option<String>) -> crate::Result<(Value, bool)> {
    let stdout = Capture::default();
    let stderr = Capture::default();
    shell.open_files_mut().set_fd(1, stdout.open_file());
    shell.open_files_mut().set_fd(2, stderr.open_file());
    let exiting = if let Some(code) = code {
        let params = shell.default_exec_params();
        let parsed = shell.parse_shared_string(&code);
        let result = shell
            .run_parsed_result(parsed, &SourceInfo::from("session"), &params)
            .await?;
        // Brush updates $? per executed command and parse failure. Its default
        // success result for an empty program must leave that status alone.
        result.is_exit()
    } else {
        true
    };
    if exiting {
        shell.on_exit().await?;
    }
    let mut row = json!({
        "status": shell.last_exit_status(), "pipeline": shell.last_pipeline_statuses(),
        "cwd": shell.working_dir(), "exit": exiting,
    });
    if shell.jobs().current_job().is_some() {
        row["warning"] =
            "background job output may be incomplete, use foreground commands only".into();
    }
    shell.open_files_mut().remove_fd(1);
    shell.open_files_mut().remove_fd(2);
    stdout.finish(&mut row, "stdout").await?;
    stderr.finish(&mut row, "stderr").await?;
    Ok((row, exiting))
}

fn failed(error: impl ToString) -> Value {
    json!({"status":2,"error":error.to_string()})
}

async fn child(shell: &Shell, step: &Step) -> io::Result<Value> {
    let stdout = Capture::default();
    let stderr = Capture::default();
    let program = &step.argv[0];
    let status = Command::new(program)
        .args(&step.argv[1..])
        .current_dir(shell.working_dir())
        .env_clear()
        .envs(brush_core::commands::compose_env(shell, Some(program)))
        .stdin(Stdio::null())
        .stdout(stdout.pipe()?.try_clone()?)
        .stderr(stderr.pipe()?.try_clone()?)
        .kill_on_drop(true)
        .status()
        .await;
    let mut result = match status {
        Ok(status) => {
            let mut row = json!({"status":status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0))});
            if let Some(signal) = status.signal() {
                row["signal"] = signal.into();
            }
            row
        }
        Err(e) => {
            json!({"status":if e.kind()==io::ErrorKind::NotFound {127} else {126}, "error":e.to_string()})
        }
    };
    stdout.finish(&mut result, "stdout").await?;
    stderr.finish(&mut result, "stderr").await?;
    Ok(result)
}

// Explicit edges only. Validate the entire plan before the first possible effect.
async fn plan(shell: &Shell, steps: &[Object<Step>], width: usize) -> Value {
    if !(1..=32).contains(&steps.len())
        || steps.iter().enumerate().any(|(i, Object(step))| {
            !step
                .argv
                .first()
                .is_some_and(|s| Path::new(s).is_absolute())
                || step.argv.iter().any(|s| s.contains('\0'))
                || step.after.iter().any(|&dep| dep >= i)
        })
    {
        return failed(
            "expected 1..32 absolute argv jobs with only earlier zero-based dependencies",
        );
    }
    let mut rows = vec![Value::Null; steps.len()];
    let mut started = vec![false; steps.len()];
    let mut running = FuturesUnordered::new();
    loop {
        for (i, Object(step)) in steps.iter().enumerate() {
            if running.len() >= width {
                break;
            }
            if started[i] || step.after.iter().any(|&dep| rows[dep].is_null()) {
                continue;
            }
            started[i] = true;
            if let Some(&dep) = step.after.iter().find(|&&dep| rows[dep]["status"] != 0) {
                rows[i] = json!({"status":null,"blocked_by":dep});
            } else {
                running.push(async move { (i, child(shell, step).await.unwrap_or_else(failed)) });
            }
        }
        let Some((i, result)) = running.next().await else {
            break;
        };
        rows[i] = result;
    }
    let status = rows
        .iter()
        .filter_map(|r| r["status"].as_i64())
        .find(|&s| s != 0)
        .unwrap_or(0);
    json!({"status":status,"results":rows})
}

// Only split the exact success shape emitted by JCore. Check the entire
// batch before writing anything. Extensions and diagnostics go through serde.
fn split_success<'a>(
    mut bytes: &'a [u8],
    count: usize,
    encoded_id: &[u8],
) -> Option<Vec<&'a [u8]>> {
    if bytes.len() < 1024 {
        return None;
    }
    std::str::from_utf8(bytes).ok()?;
    bytes = bytes
        .strip_prefix(br#"{"id":"#)?
        .strip_prefix(encoded_id)?
        .strip_prefix(br#","results":["#)?;
    let mut rows = Vec::with_capacity(count);
    for i in 0..count {
        if i != 0 {
            bytes = bytes.strip_prefix(b",")?;
        }
        let start = bytes;
        bytes = bytes.strip_prefix(br#"{"out":""#)?;
        loop {
            match bytes {
                [b'"', ..] => break,
                [
                    b'\\',
                    b'"' | b'\\' | b'n' | b't' | b'r' | b'b' | b'f',
                    rest @ ..,
                ] => bytes = rest,
                [b'\\', b'u', b'0', b'0', hi @ b'0'..=b'1', lo, rest @ ..]
                    if (lo.is_ascii_digit() || matches!(lo, b'a'..=b'f'))
                        && (*hi != b'0' || !matches!(lo, b'8' | b'9' | b'a' | b'c' | b'd')) =>
                {
                    bytes = rest;
                }
                [0..=31 | b'\\', ..] | [] => return None,
                _ => {
                    while bytes.len() >= 16 {
                        let mut special = 0u8;
                        for &c in &bytes[..16] {
                            special |= u8::from((c < 32) | (c == b'"') | (c == b'\\'));
                        }
                        if special != 0 {
                            break;
                        }
                        bytes = &bytes[16..];
                    }
                    let skip = bytes
                        .iter()
                        .position(|&c| c < 32 || c == b'"' || c == b'\\')?;
                    bytes = &bytes[skip..];
                }
            }
        }
        bytes = bytes.strip_prefix(br#"","status":0}"#)?;
        rows.push(&start[..start.len() - bytes.len()]);
    }
    (bytes == b"]}").then_some(rows)
}

fn queued_output(bytes: &[u8], ids: &[Value], mut out: impl Write) -> io::Result<bool> {
    if let Some(rows) = split_success(bytes, ids.len(), b"0") {
        for (id, row) in ids.iter().zip(rows) {
            out.write_all(br#"{"id":"#)?;
            serde_json::to_writer(&mut out, id)?;
            out.write_all(br#","results":["#)?;
            out.write_all(row)?;
            out.write_all(b"]}\n")?;
        }
    } else {
        let Ok(reply) = serde_json::from_slice::<Value>(bytes) else {
            return Ok(false);
        };
        let Some(rows) = reply["results"].as_array().filter(|r| r.len() == ids.len()) else {
            return Ok(false);
        };
        for (id, row) in ids.iter().zip(rows) {
            #[derive(serde::Serialize)]
            struct Reply<'a> {
                id: &'a Value,
                results: [&'a Value; 1],
            }
            serde_json::to_writer(&mut out, &Reply { id, results: [row] })?;
            out.write_all(b"\n")?;
        }
    }
    Ok(true)
}

#[test]
fn queued_write_errors_never_request_a_retry() {
    let mut buf = [0; 8];
    for size in [8, 4096] {
        let reply =
            serde_json::to_vec(&json!({"id":0,"results":[{"out":"x".repeat(size),"status":0}]}))
                .unwrap();
        assert!(queued_output(&reply, &[json!(1)], &mut buf[..]).is_err());
    }
    assert!(!queued_output(b"null", &[json!(1)], &mut buf[..]).unwrap());
}

#[test]
fn forwarded_batches_require_an_exact_serialized_id() {
    let id = json!("東京\n\"\\");
    let row = json!({"out":"a".repeat(2048),"status":0});
    let bytes = serde_json::to_vec(&json!({"id":id,"results":[row,row]})).unwrap();
    let encoded = serde_json::to_vec(&id).unwrap();
    assert!(split_success(&bytes, 2, &encoded).is_some());
    assert!(split_success(&bytes, 2, b"0").is_none());
    assert!(split_success(&bytes, 2, &encoded[..encoded.len() - 1]).is_none());
    assert!(split_success(&bytes, 1, &encoded).is_none());
}

#[test]
fn split_only_complete_canonical_successes() {
    let text = (0u8..=127).map(char::from).collect::<String>().repeat(16) + "東京";
    let row = json!({"out":text,"status":0});
    let reply = serde_json::to_vec(&json!({"id":0,"results":[row,row]})).unwrap();
    let rows = split_success(&reply, 2, b"0").unwrap();
    assert_eq!(rows, [serde_json::to_vec(&row).unwrap().as_slice(); 2]);
    assert!(split_success(&reply, 1, b"0").is_none());
    for n in reply.len() - 32..reply.len() {
        assert!(split_success(&reply[..n], 2, b"0").is_none());
    }
    for bad in [
        b"\n".as_slice(),
        b"\"",
        b"\\x",
        b"\\u000a",
        b"\\uD800",
        b"\xff",
    ] {
        let mut invalid = reply.clone();
        let i = invalid.len() - 24;
        invalid.splice(i..i, bad.iter().copied());
        assert!(split_success(&invalid, 2, b"0").is_none());
    }
}

// Look only at complete reads already waiting on this private pipe. A script,
// plan, malformed frame or explicit read set ends the batch.
fn queued_reads(
    id: &Value,
    reads: &[Vec<String>],
    pending: &[u8],
) -> Option<(Vec<Value>, Value, usize)> {
    let compatible = |rows: &[Vec<String>]| {
        matches!(rows, [cmd] if (2..=5).contains(&cmd.len())
        && matches!(cmd[0].as_str(), "cat"|"head"|"tail"|"sed"|"wc"|"grep")
        && cmd.iter().all(|s| !s.contains('\0')))
    };
    if !pending.contains(&b'\n') || !compatible(reads) {
        return None;
    }
    let mut ids = vec![id.clone()];
    let mut batch = reads.to_vec();
    let mut consumed = 0;
    for line in pending.split_inclusive(|b| *b == b'\n').take(3) {
        if !line.ends_with(b"\n") {
            break;
        }
        let Ok(Object(Request {
            id,
            reads: Some(mut rows),
            script: None,
            plan: None,
        })) = serde_json::from_slice(line)
        else {
            break;
        };
        if !(id.is_string() || id.is_i64() || id.is_u64()) || !compatible(&rows) {
            break;
        }
        ids.push(id);
        batch.push(rows.remove(0));
        consumed += line.len();
    }
    if consumed == 0 {
        return None;
    }
    let request = json!({"id":0,"reads":batch});
    (serde_json::to_vec(&request).ok()?.len() <= FRAME).then_some((ids, request, consumed))
}

pub async fn serve(mut shell: Shell, args: crate::cli::Args) -> crate::Result<u8> {
    let mut core = Core::discover(args.jcore.as_deref())?;
    let root = shell.working_dir().to_owned();
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let width = args.jobs.unwrap_or(4).min(cores);

    // Reserve the host pipes with CLOEXEC. Commands and direct /dev/stdin
    // opens must not consume another frame, or print onto the wire.
    let mut input = BufReader::new(File::from(io::stdin().as_fd().try_clone_to_owned()?));
    // A large plan with control bytes can expand sixfold during JSON escaping.
    // Buffer small responses in one write and stream large ones in bounded chunks.
    let mut output = BufWriter::with_capacity(
        FRAME,
        File::from(io::stdout().as_fd().try_clone_to_owned()?),
    );
    nix::unistd::dup2_stdin(File::open("/dev/null")?)?;
    nix::unistd::dup2_stdout(io::stderr())?;
    if let Some(exec) = shell.builtins_mut().get_mut("exec") {
        exec.set_fast(|ctx, _| {
            // In a subshell it ends only that.
            if ctx.shell.is_subshell() {
                return None;
            }
            Some(
                writeln!(
                    ctx.stderr(),
                    "exec: use a standalone invocation outside --session"
                )
                .map(|()| 2)
                .map_err(Into::into),
            )
        });
    }
    let mut frame = Vec::new();
    loop {
        frame.clear();
        let size = input
            .by_ref()
            .take(FRAME as u64 + 1)
            .read_until(b'\n', &mut frame)?;
        if size > FRAME && !frame.ends_with(b"\n") {
            input.skip_until(b'\n')?;
        }
        let mut exit = false;
        let mut row = if size == 0 {
            let (mut result, _) = script(&mut shell, None).await?;
            if result["stdout"] == "" && result["stderr"] == "" {
                return Ok(shell.last_exit_status());
            }
            result["id"] = Value::Null;
            exit = true;
            result
        } else if size > FRAME || !frame.ends_with(b"\n") {
            failed("expected a newline-terminated JSON request up to 64 KiB")
        } else if let Ok(Object(Request {
            id,
            script: code,
            plan: steps,
            reads,
        })) = serde_json::from_slice(&frame)
        {
            // Floating-point JSON numbers include out-of-range integers that
            // may already have rounded. Never acknowledge or act on those IDs.
            let valid_id = id.is_string() || id.is_i64() || id.is_u64();
            let mut result = match (code, steps, reads) {
                _ if !valid_id => failed("expected a string or 64-bit integer id"),
                (Some(code), None, None) if !code.contains('\0') => {
                    let (value, terminate) = script(&mut shell, Some(code)).await?;
                    exit = terminate;
                    value
                }
                (None, Some(steps), None) => plan(&shell, &steps, width).await,
                (None, None, Some(reads)) => match &mut core {
                    Some(_) if shell.working_dir() != root => {
                        failed("return to the session root for JCore reads")
                    }
                    Some(c) => {
                        if let Some((ids, request, consumed)) =
                            queued_reads(&id, &reads, input.buffer())
                            // Retry malformed batches only. A write error may have
                            // already delivered a prefix and must propagate.
                            && let Ok(sent) = c.decode(&request, |bytes| {
                                Ok(queued_output(bytes, &ids, &mut output))
                            })
                            && sent?
                        {
                            input.consume(consumed);
                            output.flush()?;
                            continue;
                        }
                        // Only forward a complete success carrying the exact requested ID.
                        // A failed output write must never trigger a second response.
                        enum Reply {
                            Sent(io::Result<()>),
                            Parsed(Value),
                        }
                        let request = json!({"id":id,"reads":reads});
                        match c.decode(&request, |bytes| {
                            if bytes.len() >= 1024
                                && split_success(bytes, reads.len(), &serde_json::to_vec(&id)?)
                                    .is_some()
                            {
                                return Ok(Reply::Sent(output.write_all(bytes)));
                            }
                            Ok(Reply::Parsed(serde_json::from_slice(bytes)?))
                        }) {
                            Ok(Reply::Sent(sent)) => {
                                sent?;
                                output.write_all(b"\n")?;
                                output.flush()?;
                                continue;
                            }
                            Ok(Reply::Parsed(value)) => value,
                            Err(error) => failed(error),
                        }
                    }
                    None => failed("JCore requires a trusted --jcore library at startup"),
                },
                _ => failed("expected exactly one of script, plan or reads"),
            };
            result["id"] = if valid_id { id } else { Value::Null };
            result
        } else {
            failed("invalid session request")
        };
        if row.get("id").is_none() {
            row["id"] = Value::Null;
        }
        serde_json::to_writer(&mut output, &row)?;
        output.write_all(b"\n")?;
        output.flush()?;
        if exit {
            return Ok(shell.last_exit_status());
        }
    }
}

#[test]
fn cached_programs_share_the_tree_only_for_matching_parser_options() {
    let mut shell: Shell = Shell::default();
    let code = "printf '%s' \"$name\"";
    let first = shell.parse_shared_string(code).unwrap();
    let again = shell.parse_shared_string(code).unwrap();
    assert!(Arc::ptr_eq(&first, &again));
    shell.options_mut().posix_mode = !shell.options().posix_mode;
    let changed = shell.parse_shared_string(code).unwrap();
    assert!(!Arc::ptr_eq(&first, &changed));
}

#[tokio::test]
async fn only_a_private_memory_capture_can_batch_output() {
    let frame = Capture::default();
    let descriptor = frame.open_file();
    let OpenFile::Stream(inspected) = descriptor.clone() else {
        panic!("expected a session capture");
    };
    assert!(inspected.can_batch_output());
    let alias = descriptor.clone();
    assert!(!inspected.can_batch_output());
    drop(alias);
    assert!(inspected.can_batch_output());
    assert!(inspected.is_memory_capture());
    frame.pipe().unwrap();
    assert!(!inspected.is_memory_capture());
    assert!(!inspected.can_batch_output());
    drop(inspected);
    drop(descriptor);
    let mut row = json!({});
    frame.finish(&mut row, "stdout").await.unwrap();
    assert_eq!(row["stdout"], "");
}

#[test]
fn queued_reads_stop_at_scripts_and_incomplete_or_ambiguous_frames() {
    let first = vec![vec!["cat".to_string(), "f".to_string()]];
    let one = "{\"id\":2,\"reads\":[[\"head\",\"f\"]]}\n";
    for barrier in [
        r#"{"id":3,"script":"echo edit >f"}"#,
        r#"{"id":3,"id":4,"reads":[["cat","f"]]}"#,
        r#"{"id":3,"plan":[]}"#,
        r#"{"id":3,"reads":[["git","changes"]]}"#,
    ] {
        let pending = format!("{one}{barrier}\n{one}");
        let (ids, _, n) = queued_reads(&json!(1), &first, pending.as_bytes()).unwrap();
        assert_eq!(ids, [json!(1), json!(2)]);
        assert_eq!(n, one.len());
    }
    assert!(queued_reads(&json!(1), &first, one.trim_end().as_bytes()).is_none());
}
