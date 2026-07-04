use crate::config::ViewerConfig;
use crate::state::{SharedState, sse_event};
use crate::ui::INDEX_HTML;
use anyhow::{Context, Result, bail};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const SSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
const SSE_UPDATE_INTERVAL: Duration = Duration::from_millis(50);

pub(crate) fn serve_http(config: ViewerConfig, shared: SharedState) -> Result<()> {
    let listener = TcpListener::bind(&config.bind_addr)
        .with_context(|| format!("failed to bind {}", config.bind_addr))?;
    let address = listener
        .local_addr()
        .context("failed to read listener address")?;
    println!("market data viewer: http://{address}/");
    for stream in listener.incoming() {
        let stream = stream.context("failed to accept HTTP connection")?;
        let shared = shared.clone();
        thread::spawn(move || {
            if let Err(error) = handle_http_client(stream, shared) {
                eprintln!("market data viewer HTTP error: {error:#}");
            }
        });
    }
    Ok(())
}

fn handle_http_client(mut stream: TcpStream, shared: SharedState) -> Result<()> {
    let request = HttpRequest::read(&stream)?;
    match request.path.as_str() {
        "/" | "/index.html" => send_response(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            INDEX_HTML.as_bytes(),
        ),
        "/state.json" => {
            let body = serde_json::to_vec(&shared.snapshot())?;
            send_response(
                &mut stream,
                "200 OK",
                "application/json; charset=utf-8",
                &body,
            )
        }
        "/events" => send_sse(stream, shared),
        "/healthz" => send_response(&mut stream, "200 OK", "text/plain; charset=utf-8", b"ok\n"),
        _ => send_response(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"not found\n",
        ),
    }
}

struct HttpRequest {
    path: String,
}

impl HttpRequest {
    fn read(stream: &TcpStream) -> Result<Self> {
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut first_line = String::new();
        reader
            .read_line(&mut first_line)
            .context("failed to read HTTP request line")?;
        if first_line.trim().is_empty() {
            bail!("empty HTTP request");
        }
        let parts = first_line.split_whitespace().collect::<Vec<_>>();
        if parts.len() < 2 {
            bail!("invalid HTTP request line {}", first_line.trim_end());
        }
        let path = parts[1].split('?').next().unwrap_or(parts[1]).to_owned();
        loop {
            let mut line = String::new();
            reader
                .read_line(&mut line)
                .context("failed to read HTTP header")?;
            if line == "\r\n" || line == "\n" || line.is_empty() {
                break;
            }
        }
        Ok(Self { path })
    }
}

fn send_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .context("failed to write HTTP response headers")?;
    stream
        .write_all(body)
        .context("failed to write HTTP response body")?;
    Ok(())
}

fn send_sse(mut stream: TcpStream, shared: SharedState) -> Result<()> {
    stream
        .set_nodelay(true)
        .context("failed to disable SSE TCP delay")?;
    stream
        .write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-store\r\nConnection: keep-alive\r\nX-Accel-Buffering: no\r\n\r\n",
        )
        .context("failed to write SSE headers")?;
    stream
        .write_all(sse_event("snapshot", &shared.snapshot()).as_bytes())
        .context("failed to write initial SSE snapshot")?;
    stream
        .flush()
        .context("failed to flush initial SSE snapshot")?;

    let rx = shared.subscribe();
    let mut pending_event: Option<String> = None;
    let mut last_send = Instant::now()
        .checked_sub(SSE_UPDATE_INTERVAL)
        .unwrap_or_else(Instant::now);
    let mut last_keepalive = Instant::now();
    loop {
        let timeout = if pending_event.is_some() {
            SSE_UPDATE_INTERVAL.saturating_sub(last_send.elapsed())
        } else {
            SSE_KEEPALIVE_INTERVAL.saturating_sub(last_keepalive.elapsed())
        };
        match rx.recv_timeout(timeout) {
            Ok(event) => {
                pending_event = Some(event);
                while let Ok(event) = rx.try_recv() {
                    pending_event = Some(event);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if pending_event.is_some() && last_send.elapsed() >= SSE_UPDATE_INTERVAL {
            let event = pending_event.take().expect("pending event disappeared");
            stream
                .write_all(event.as_bytes())
                .context("failed to write SSE event")?;
            stream.flush().context("failed to flush SSE event")?;
            let now = Instant::now();
            last_send = now;
            last_keepalive = now;
        } else if pending_event.is_none() && last_keepalive.elapsed() >= SSE_KEEPALIVE_INTERVAL {
            stream
                .write_all(b": keepalive\n\n")
                .context("failed to write SSE keepalive")?;
            stream.flush().context("failed to flush SSE keepalive")?;
            last_keepalive = Instant::now();
        }
    }
    Ok(())
}
