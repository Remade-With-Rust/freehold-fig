//! Localhost JSON-lines control server: each line `{"id", "method", "params"}` is queued for the UI
//! thread; the reply line `{"id", "ok", "result" | "error"}` is written when the frame handled it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use figcraft_engine::control_auth;
use figcraft_engine::events::{self, EventLog};
use figcraft_ui_egui::{ControlReply, ControlRequest, RequestGate, RequestState};
use serde_json::{Value, json};

type Queue = Arc<Mutex<Vec<ControlRequest>>>;
type CtxSlot = Arc<Mutex<Option<egui::Context>>>;

const MAX_LINE: usize = 32 * 1024 * 1024;
const MAX_CONNECTIONS: usize = 8;
const MAX_QUEUED_REQUESTS: usize = 8;
const TIMEOUT: Duration = Duration::from_secs(60);
/// The longest a request's `timeoutMs` can make it wait: a client can raise the wait, never lift it.
const MAX_TIMEOUT: Duration = Duration::from_secs(600);
/// How long the accepting thread waits after a failed accept. Accepting can keep failing, for
/// example while the process has no file descriptors left, and retrying at once would keep a
/// core busy until it recovers.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

/// Why a request's transport wait ended without a control reply.
#[derive(Debug, PartialEq, Eq)]
enum WaitFailure {
    Timeout,
    /// The UI side dropped its sender before replying (the app is closing).
    Disconnected,
    /// The UI started the request before the timeout and is still running it: it takes effect
    /// when it finishes, though nobody waits for its reply (#1673).
    StillRunning,
}

/// Wait for the UI's reply, and settle a timeout under the same gate the UI's final commit uses.
/// A commit that got the gate first has already queued its reply: consume that reply instead of
/// reporting a timeout. If the gate is still open, cancel it so the UI writes nothing.
fn wait_for_reply(rx: &std::sync::mpsc::Receiver<ControlReply>, gate: &RequestGate, timeout: Duration) -> Result<ControlReply, WaitFailure> {
    match rx.recv_timeout(timeout) {
        Ok(reply) => Ok(reply),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => after_timeout(rx, gate),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(WaitFailure::Disconnected),
    }
}

/// The timeout branch of [`wait_for_reply`]. Kept separate so it can be tested deterministically
/// against a gate whose commit already happened.
fn after_timeout(rx: &std::sync::mpsc::Receiver<ControlReply>, gate: &RequestGate) -> Result<ControlReply, WaitFailure> {
    match gate.cancel_if_open() {
        RequestState::Replied => rx.try_recv().map_err(|_| WaitFailure::Disconnected),
        // It may have finished just now: its reply is the truth then.
        RequestState::Running => rx.try_recv().map_err(|_| WaitFailure::StillRunning),
        RequestState::Open | RequestState::Cancelled => Err(WaitFailure::Timeout),
    }
}

/// How long to wait for the reply to request `v`: its `timeoutMs` (a whole number, at most
/// [`MAX_TIMEOUT`]), else `default` (#1696).
fn request_timeout(v: &Value, default: Duration) -> Duration {
    v.get("timeoutMs").and_then(Value::as_u64).map_or(default, |ms| Duration::from_millis(ms).min(MAX_TIMEOUT))
}

/// What a request that got no reply after `waited` is told. Only a request that needs a drawn frame
/// can be held up by the window being out of sight; any other was either never started (the app
/// was busy, so it was dropped and never applied) or is still running and will be applied (#1673).
fn timeout_message(failure: &WaitFailure, needs_frame: bool, waited: Duration) -> String {
    let secs = waited.as_secs_f64().ceil();
    match failure {
        WaitFailure::Disconnected => "the Freehold Fig window closed before answering".into(),
        WaitFailure::StillRunning => format!(
            "the app is still running this request after {secs} s: it will take effect when it finishes, but its reply is lost. Check the document before retrying"
        ),
        WaitFailure::Timeout if needs_frame => {
            "timed out waiting for the UI: screenshots and input need the Freehold Fig window on screen (is it minimised or covered?)".into()
        }
        WaitFailure::Timeout => {
            format!("timed out after {secs} s before the app started this request (it was busy, or its window isn't drawing): it was not applied")
        }
    }
}

/// Deferred requests for a hidden window must not make the UI's queue grow without a bound.
pub fn drain_queue(queue: &Queue, target: &mut Vec<ControlRequest>) {
    target.retain(|request| !request.is_cancelled());
    let mut queue = queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    queue.retain(|request| !request.is_cancelled());
    let count = queue.len().min(MAX_QUEUED_REQUESTS.saturating_sub(target.len()));
    target.extend(queue.drain(..count));
}

/// Bind `port`, waiting up to `busy` for it while another process holds it: an app started again on
/// other graphics ([`crate::graphics`]) starts beside the one ending, which still holds it.
pub fn bind(port: u16, busy: Duration) -> std::io::Result<TcpListener> {
    let since = std::time::Instant::now();
    loop {
        match TcpListener::bind(("127.0.0.1", port)) {
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && since.elapsed() < busy => std::thread::sleep(Duration::from_millis(50)),
            bound => return bound,
        }
    }
}

/// The secret of this run (Freehold): the one given in the token variable, else 256 random bits from
/// the operating system, written to a file only this user can read.
fn make_token(port: u16) -> std::io::Result<String> {
    let chosen = std::env::var(control_auth::TOKEN_ENV).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    if let Some(token) = chosen {
        if token.len() < control_auth::MIN_TOKEN_LEN {
            return Err(std::io::Error::other(format!("{} must have at least {} characters", control_auth::TOKEN_ENV, control_auth::MIN_TOKEN_LEN)));
        }
        return Ok(token);
    }
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| std::io::Error::other(format!("no random numbers for the control token: {e}")))?;
    let token = control_auth::hex(&bytes);
    let path = control_auth::write_token_file(port, &token)?;
    log::info!("the control token is in {}", path.display());
    Ok(token)
}

pub fn start(port: u16, busy: Duration, queue: Queue, ctx: CtxSlot, events: Arc<EventLog>) {
    let listener = match bind(port, busy) {
        Ok(l) => l,
        Err(e) => {
            log::error!("control server: can't bind 127.0.0.1:{port}: {e} (another app may own it; pick another port)");
            eprintln!("Freehold Fig control server failed to bind port {port}: {e}");
            return;
        }
    };
    // Freehold: no token, no server.
    let token: Arc<str> = match make_token(listener.local_addr().map_or(port, |a| a.port())) {
        Ok(token) => token.into(),
        Err(e) => {
            log::error!("control server not started, as it has no token: {e}");
            eprintln!("Freehold Fig control server not started: {e}");
            return;
        }
    };
    eprintln!("Freehold Fig control server listening on 127.0.0.1:{port}");
    let spawned = std::thread::Builder::new().name("figcraft-control".into()).spawn(move || {
        let mut workers = Vec::new();
        for stream in accepted(listener.incoming(), || std::thread::sleep(ACCEPT_RETRY)) {
            spawn_connection_with(stream, queue.clone(), ctx.clone(), events.clone(), &mut workers, TIMEOUT, Some(token.clone()));
        }
    });
    if let Err(e) = spawned {
        log::error!("control server thread: {e}");
    }
}

/// The connections `incoming` accepts, calling `wait` after each failed accept.
fn accepted<T>(incoming: impl Iterator<Item = std::io::Result<T>>, mut wait: impl FnMut()) -> impl Iterator<Item = T> {
    incoming.filter_map(move |stream| stream.map_err(|_| wait()).ok())
}

/// Upstream's tests, which aren't about the handshake.
#[cfg(test)]
fn spawn_connection(stream: TcpStream, queue: Queue, ctx: CtxSlot, events: Arc<EventLog>, workers: &mut Vec<std::thread::JoinHandle<()>>, timeout: Duration) {
    spawn_connection_with(stream, queue, ctx, events, workers, timeout, None)
}

/// [`spawn_connection`], with every connection's first line checked against `token` (Freehold).
fn spawn_connection_with(
    stream: TcpStream,
    queue: Queue,
    ctx: CtxSlot,
    events: Arc<EventLog>,
    workers: &mut Vec<std::thread::JoinHandle<()>>,
    timeout: Duration,
    token: Option<Arc<str>>,
) {
    workers.retain(|worker| !worker.is_finished());
    if workers.len() >= MAX_CONNECTIONS {
        return;
    }
    match std::thread::Builder::new().name("figcraft-control-conn".into()).spawn(move || {
        let _ = serve_with_events_authed(stream, queue, ctx, events, timeout, token.as_deref());
    }) {
        Ok(worker) => workers.push(worker),
        Err(e) => log::error!("control connection thread: {e}"),
    }
}

/// Serve one control connection: read bounded JSON lines, reject oversized frames and a
/// full queue, queue one request, wait under its gate, and write one reply. Non-JSON input
/// answers with an error and closes the connection so HTTP body lines cannot become commands.
/// Serve a connection with a private event log (the tests; the app shares its session's log).
#[cfg(test)]
fn serve(out: TcpStream, queue: Queue, ctx: CtxSlot, timeout: Duration) -> std::io::Result<()> {
    serve_with_events(out, queue, ctx, Arc::new(EventLog::default()), timeout)
}

/// Upstream's tests, which aren't about the handshake.
#[cfg(test)]
fn serve_with_events(out: TcpStream, queue: Queue, ctx: CtxSlot, events: Arc<EventLog>, timeout: Duration) -> std::io::Result<()> {
    serve_with_events_authed(out, queue, ctx, events, timeout, None)
}

/// With `token` (Freehold), a connection's first line must be the handshake.
fn serve_with_events_authed(mut out: TcpStream, queue: Queue, ctx: CtxSlot, events: Arc<EventLog>, timeout: Duration, token: Option<&str>) -> std::io::Result<()> {
    out.set_read_timeout(Some(timeout))?;
    out.set_write_timeout(Some(timeout))?;
    let mut reader = BufReader::new(out.try_clone()?);
    // Freehold: the first line must be the handshake, and is read short; the long lines are for after
    // it. Anything else (an HTTP request line, a request without it, nothing) is refused the same way.
    if let Some(token) = token {
        let mut first = Vec::new();
        let _ = (&mut reader).take(control_auth::MAX_AUTH_LINE as u64).read_until(b'\n', &mut first);
        let answer = control_auth::check_first_line(&String::from_utf8_lossy(&first), token);
        let authenticated = answer.is_ok();
        writeln!(out, "{}", answer.unwrap_or_else(|refused| refused))?;
        if !authenticated {
            // Read what the peer sent on (briefly) before closing, so the refusal isn't lost to a reset.
            let _ = out.flush();
            let _ = out.shutdown(std::net::Shutdown::Write);
            let _ = out.set_read_timeout(Some(Duration::from_millis(500)));
            let _ = std::io::copy(&mut (&mut reader).take(64 * 1024), &mut std::io::sink());
            return Ok(());
        }
    }
    let mut line = Vec::new();
    loop {
        line.clear();
        if (&mut reader).take((MAX_LINE + 1) as u64).read_until(b'\n', &mut line)? == 0 {
            break;
        }
        if line.last() == Some(&b'\n') {
            line.pop();
        }
        if line.len() > MAX_LINE {
            writeln!(out, "{}", json!({"id": null, "ok": false, "error": "message too large"}))?;
            break;
        }
        let Ok(line) = std::str::from_utf8(&line) else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(line) {
            Ok(v) => {
                let id = v.get("id").cloned().unwrap_or(Value::Null);
                let method = v.get("method").and_then(Value::as_str).unwrap_or("").to_string();
                let params = v.get("params").cloned().unwrap_or(json!({}));
                // A poll waits on the shared log, not on a frame: it needs no UI thread and no
                // request slot, and it works while the window is minimised.
                if method == "events.poll" {
                    let reply = match event_poll(&events, &params) {
                        Ok(result) => json!({"id": id, "ok": true, "result": result}),
                        Err(error) => json!({"id": id, "ok": false, "error": error}),
                    };
                    writeln!(out, "{reply}")?;
                    continue;
                }
                let waits = request_timeout(&v, timeout);
                let (tx, rx) = std::sync::mpsc::channel();
                let gate = RequestGate::new();
                let mut pending = queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                pending.retain(|request| !request.is_cancelled());
                if pending.len() >= MAX_QUEUED_REQUESTS {
                    drop(pending);
                    writeln!(out, "{}", json!({"id": id, "ok": false, "error": "control request queue is full"}))?;
                    continue;
                }
                let needs_frame = matches!(method.as_str(), "ui.screenshot" | "ui.input");
                pending.push(ControlRequest { id: id.clone(), method, params, reply: tx, state: gate.clone() });
                drop(pending);
                if let Some(c) = ctx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref() {
                    c.request_repaint();
                }
                match wait_for_reply(&rx, &gate, waits) {
                    Ok(r) => match r.result {
                        Ok(res) => json!({"id": r.id, "ok": true, "result": res}),
                        Err(e) => json!({"id": r.id, "ok": false, "error": e}),
                    },
                    Err(failure) => json!({"id": id, "ok": false, "error": timeout_message(&failure, needs_frame, waits)}),
                }
            }
            Err(e) => {
                // A line that isn't JSON ends the connection: a web page can make the browser send
                // an HTTP request here, and its header lines must not let the JSON lines of its body
                // through as commands.
                writeln!(out, "{}", json!({"id": null, "ok": false, "error": format!("bad JSON: {e}")}))?;
                break;
            }
        };
        writeln!(out, "{reply}")?;
    }
    Ok(())
}

/// `events.poll {after?, timeoutMs?, topics?, limit?}`: read the shared log, waiting up to 25 s.
fn event_poll(log: &EventLog, params: &Value) -> Result<Value, String> {
    let after = params.get("after").and_then(Value::as_u64).unwrap_or(0);
    let timeout = params.get("timeoutMs").and_then(Value::as_u64).unwrap_or(20_000).min(25_000);
    let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(100).clamp(1, 1000) as usize;
    let topics = events::topics(params.get("topics"))?;
    let result = log.poll(after, &topics, limit, Duration::from_millis(timeout));
    serde_json::to_value(result).map_err(|e| format!("serialize events: {e}"))
}

#[cfg(test)]
#[path = "control_server_tests.rs"]
mod tests;

#[cfg(test)]
mod freehold_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The whole server with a real token, and a stand-in UI that counts what reaches it.
    fn serve_locked() -> (std::net::SocketAddr, Arc<AtomicUsize>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let queue: Queue = Arc::new(Mutex::new(Vec::new()));
        let reached = Arc::new(AtomicUsize::new(0));
        let (q, count) = (queue.clone(), reached.clone());
        std::thread::spawn(move || {
            loop {
                let taken: Vec<ControlRequest> = std::mem::take(&mut *q.lock().unwrap());
                for req in taken {
                    count.fetch_add(1, Ordering::SeqCst);
                    let _ = req.reply.send(ControlReply { id: req.id.clone(), result: Ok(json!({"method": req.method})) });
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let ctx: CtxSlot = Arc::new(Mutex::new(None));
        std::thread::spawn(move || {
            let mut workers = Vec::new();
            for stream in listener.incoming().flatten() {
                spawn_connection_with(stream, queue.clone(), ctx.clone(), Arc::new(EventLog::default()), &mut workers, Duration::from_secs(5), Some(Arc::from("the right token, long enough")));
            }
        });
        (addr, reached)
    }

    /// Sends `lines`; returns each reply line until the server closes or stops answering.
    fn talk(addr: std::net::SocketAddr, lines: &str) -> Vec<String> {
        let mut c = TcpStream::connect(addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(lines.as_bytes()).unwrap();
        c.shutdown(std::net::Shutdown::Write).unwrap();
        BufReader::new(c).lines().map_while(Result::ok).collect()
    }

    #[test]
    fn only_the_right_token_reaches_the_app() {
        let (addr, reached) = serve_locked();
        let ping = "{\"id\":1,\"method\":\"ui.inspect\"}\n";
        for (what, first) in [
            ("no token", String::new()),
            ("wrong token", "{\"id\":0,\"method\":\"auth\",\"params\":{\"token\":\"wrong\"}}\n".to_string()),
            ("a web page's POST", "POST / HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: text/plain\r\n\r\n".to_string()),
        ] {
            let replies = talk(addr, &format!("{first}{ping}"));
            assert_eq!(replies.len(), 1, "{what}: {replies:?}");
            assert!(replies[0].contains("authentication required"), "{what}: {replies:?}");
            assert_eq!(reached.load(Ordering::SeqCst), 0, "{what} reached the app");
        }
        let right = "{\"id\":0,\"method\":\"auth\",\"params\":{\"token\":\"the right token, long enough\"}}\n";
        let replies = talk(addr, &format!("{right}{ping}"));
        assert!(replies[0].contains("\"authenticated\":true"), "{replies:?}");
        assert!(replies[1].contains("ui.inspect"), "{replies:?}");
        assert_eq!(reached.load(Ordering::SeqCst), 1, "the same request gets through with the right token");
    }
}
