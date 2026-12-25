//! Ephemeral single-use loopback HTTP/1.1 browser trampoline server.

use crate::error::{ProviderError, ProviderResult};
use crate::preprocess::PreparedImage;
use crate::security::constant_time_eq;
use std::fmt::Write as _;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, Notify, Semaphore, mpsc};
use tokio::task::JoinHandle;
use tracing::{debug, warn};
use wayloop_core::{ResolvedLanguage, VisualSearchEngine, get_messages};

/// Maximum HTTP request head size (request line + headers) accepted per connection.
pub const MAX_REQUEST_HEAD_BYTES: usize = 8192;

/// Per-connection timeout waiting for the client to send HTTP request headers.
pub const CONN_READ_TIMEOUT: Duration = Duration::from_secs(2);

/// Brief half-close read drain after sending `/i/<token>` to avoid premature TCP `RST`.
pub const PEER_EOF_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

/// Short post-image grace window allowing JS to send `/ack/` or `/fail/` after fetching `/i/<token>`.
pub const POST_IMAGE_ACK_TIMEOUT: Duration = Duration::from_secs(2);

/// Maximum number of invalid/unauthorized requests before closing the session early.
pub const MAX_REJECTED_REQUESTS: usize = 32;

/// Maximum concurrent accepted connections handled by the ephemeral loopback listener.
pub const MAX_CONCURRENT_CONNS: usize = 8;

/// Strict CSP header preventing external script/network loads while allowing HTTPS redirect chains.
const TRAMPOLINE_CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; img-src 'self' blob:; form-action https:";

/// Builds the exact HTTPS upload endpoint URL for the configured visual search engine.
pub fn build_target_url(
    engine: VisualSearchEngine,
    lang: ResolvedLanguage,
    unix_ms: u128,
) -> String {
    match engine {
        VisualSearchEngine::Google => "https://www.google.com/searchbyimage/upload".to_string(),
        VisualSearchEngine::GoogleLensV3 => {
            let hl = match lang {
                ResolvedLanguage::En => "en",
                ResolvedLanguage::Ru => "ru",
            };
            format!("https://lens.google.com/v3/upload?hl={hl}&re=df&st={unix_ms}&ep=gsbubb")
        }
        VisualSearchEngine::Bing => {
            "https://www.bing.com/images/search?view=detailv2&iss=sbiupload&FORM=SBIIDP".to_string()
        }
    }
}

/// Configuration for a single-use loopback trampoline session.
#[derive(Debug)]
pub struct TrampolineConfig {
    /// Selected search engine governing form construction.
    pub engine: VisualSearchEngine,
    /// Validated HTTPS upload URL.
    pub target_url: String,
    /// 128-bit CSPRNG hex session token.
    pub token: String,
    /// Resolved interface language for trampoline UI text.
    pub lang: ResolvedLanguage,
    /// Preprocessed image served once from `/i/<token>`.
    pub image: PreparedImage,
}

/// Running loopback trampoline session handle.
#[derive(Debug)]
pub struct TrampolineHandle {
    url: String,
    port: u16,
    result_rx: mpsc::Receiver<ProviderResult<()>>,
    finished: bool,
    server_task: JoinHandle<()>,
}

impl TrampolineHandle {
    /// Returns the `http://127.0.0.1:<port>/s/<token>` URL to open in the browser.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Returns the OS-assigned loopback TCP port.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Waits until the trampoline session finishes (via `/ack/`, `/fail/`, grace expiry, or flood cap).
    ///
    /// Cancel-safe: dropping the future before a result arrives leaves the handle pending
    /// so subsequent `tokio::select!` iterations continue awaiting completion.
    pub async fn wait_completion(&mut self) -> ProviderResult<()> {
        if self.finished {
            return Ok(());
        }
        let res = match self.result_rx.recv().await {
            Some(res) => res,
            None => Err(ProviderError::ServerIo(
                "trampoline server exited unexpectedly".to_string(),
            )),
        };
        self.finished = true;
        res
    }

    /// Immediately aborts the loopback server task and releases the bound port.
    pub fn abort(self) {
        self.server_task.abort();
    }
}

impl Drop for TrampolineHandle {
    fn drop(&mut self) {
        self.server_task.abort();
    }
}

struct SharedState {
    token: String,
    html: String,
    image: Mutex<Option<PreparedImage>>,
    image_consumed: AtomicBool,
    rejections: AtomicUsize,
    image_served_notify: Notify,
    done_notify: Notify,
    result_tx: mpsc::Sender<ProviderResult<()>>,
    done: AtomicBool,
}

impl SharedState {
    fn finish(&self, outcome: ProviderResult<()>) {
        if !self.done.swap(true, Ordering::AcqRel) {
            let _ = self.result_tx.try_send(outcome);
            self.done_notify.notify_one();
        }
    }
}

/// Binds an ephemeral `127.0.0.1:0` HTTP/1.1 listener and starts serving the trampoline session.
pub async fn start_trampoline(cfg: TrampolineConfig) -> ProviderResult<TrampolineHandle> {
    let bind_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|err| ProviderError::BindFailed(err.to_string()))?;
    let port = listener
        .local_addr()
        .map_err(|err| ProviderError::BindFailed(err.to_string()))?
        .port();

    let url = format!("http://127.0.0.1:{port}/s/{}", cfg.token);
    let html = render_trampoline_html(&cfg);
    let (result_tx, result_rx) = mpsc::channel(1);

    let state = Arc::new(SharedState {
        token: cfg.token,
        html,
        image: Mutex::new(Some(cfg.image)),
        image_consumed: AtomicBool::new(false),
        rejections: AtomicUsize::new(0),
        image_served_notify: Notify::new(),
        done_notify: Notify::new(),
        result_tx,
        done: AtomicBool::new(false),
    });

    let server_task = tokio::spawn(run_server_loop(listener, state));
    Ok(TrampolineHandle {
        url,
        port,
        result_rx,
        finished: false,
        server_task,
    })
}

async fn run_server_loop(listener: TcpListener, state: Arc<SharedState>) {
    let conn_sem = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNS));
    let mut grace_started = false;
    let grace_sleep = tokio::time::sleep(POST_IMAGE_ACK_TIMEOUT);
    tokio::pin!(grace_sleep);

    loop {
        if state.done.load(Ordering::Acquire) {
            break;
        }

        tokio::select! {
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _peer)) => {
                        let Ok(permit) = Arc::clone(&conn_sem).try_acquire_owned() else {
                            drop(stream);
                            continue;
                        };
                        let conn_state = Arc::clone(&state);
                        tokio::spawn(async move {
                            let _permit = permit;
                            handle_connection(stream, conn_state).await;
                        });
                    }
                    Err(err) => {
                        warn!(error = %err, "Loopback trampoline accept error");
                        state.finish(Err(ProviderError::ServerIo(err.to_string())));
                        break;
                    }
                }
            }
            _ = state.done_notify.notified() => {
                break;
            }
            _ = state.image_served_notify.notified(), if !grace_started => {
                grace_started = true;
                grace_sleep
                    .as_mut()
                    .reset(tokio::time::Instant::now() + POST_IMAGE_ACK_TIMEOUT);
            }
            _ = &mut grace_sleep, if grace_started => {
                debug!("Post-image grace window elapsed; resolving visual search handoff as Ok");
                state.finish(Ok(()));
                break;
            }
        }
    }
}

async fn handle_connection(mut stream: TcpStream, state: Arc<SharedState>) {
    let head_bytes =
        match tokio::time::timeout(CONN_READ_TIMEOUT, read_request_head(&mut stream)).await {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(ReadHeadError::TooLarge)) => {
                let _ = write_http_response(
                    &mut stream,
                    "431 Request Header Fields Too Large",
                    Some("text/plain; charset=utf-8"),
                    &[],
                    b"Header fields too large",
                )
                .await;
                let _ = stream.shutdown().await;
                drain_peer_eof(&mut stream).await;
                record_rejection(&state);
                return;
            }
            Ok(Err(ReadHeadError::EofOrIo)) | Err(_) => return,
        };

    let Some((method, path)) = parse_request_line(&head_bytes) else {
        let _ = write_http_response(
            &mut stream,
            "400 Bad Request",
            Some("text/plain; charset=utf-8"),
            &[],
            b"Bad request",
        )
        .await;
        record_rejection(&state);
        return;
    };

    if method == "GET" && path == "/favicon.ico" {
        let _ = write_http_response(&mut stream, "204 No Content", None, &[], &[]).await;
        return;
    }

    if let Some(tok) = path.strip_prefix("/s/") {
        if method == "GET" && constant_time_eq(tok.as_bytes(), state.token.as_bytes()) {
            if state.image_consumed.load(Ordering::Acquire) {
                debug!(
                    route = "/s/",
                    status = 410,
                    "Trampoline page already consumed"
                );
                let _ = write_http_response(
                    &mut stream,
                    "410 Gone",
                    Some("text/plain; charset=utf-8"),
                    &[],
                    b"Gone",
                )
                .await;
                return;
            }
            debug!(route = "/s/", status = 200, "Serving trampoline HTML page");
            let headers = [
                ("Cache-Control", "no-store"),
                ("Referrer-Policy", "no-referrer"),
                ("X-Content-Type-Options", "nosniff"),
                ("Content-Security-Policy", TRAMPOLINE_CSP),
            ];
            let _ = write_http_response(
                &mut stream,
                "200 OK",
                Some("text/html; charset=utf-8"),
                &headers,
                state.html.as_bytes(),
            )
            .await;
            return;
        }
    } else if let Some(tok) = path.strip_prefix("/i/") {
        if method == "GET" && constant_time_eq(tok.as_bytes(), state.token.as_bytes()) {
            let taken = {
                let mut guard = state.image.lock().await;
                let img = guard.take();
                if img.is_some() {
                    state.image_consumed.store(true, Ordering::Release);
                }
                img
            };
            if let Some(img) = taken {
                debug!(
                    route = "/i/",
                    status = 200,
                    bytes = img.bytes.len(),
                    mime = img.mime,
                    "Serving single-use visual search image"
                );
                let headers = [
                    ("Cache-Control", "no-store"),
                    ("X-Content-Type-Options", "nosniff"),
                ];
                let write_ok = write_http_response(
                    &mut stream,
                    "200 OK",
                    Some(img.mime),
                    &headers,
                    &img.bytes,
                )
                .await
                .is_ok();
                drop(img);

                let _ = stream.shutdown().await;
                drain_peer_eof(&mut stream).await;

                if write_ok {
                    state.image_served_notify.notify_one();
                } else {
                    state.finish(Err(ProviderError::ServerIo(
                        "failed writing image response to browser".to_string(),
                    )));
                }
                return;
            }
            let _ = write_http_response(
                &mut stream,
                "410 Gone",
                Some("text/plain; charset=utf-8"),
                &[],
                b"Gone",
            )
            .await;
            return;
        }
    } else if let Some(tok) = path.strip_prefix("/ack/") {
        if method == "POST"
            && constant_time_eq(tok.as_bytes(), state.token.as_bytes())
            && state.image_consumed.load(Ordering::Acquire)
        {
            debug!(
                route = "/ack/",
                status = 204,
                "Received trampoline handoff ack"
            );
            let _ = write_http_response(&mut stream, "204 No Content", None, &[], &[]).await;
            state.finish(Ok(()));
            return;
        }
    } else if let Some(tok) = path.strip_prefix("/fail/")
        && method == "POST"
        && constant_time_eq(tok.as_bytes(), state.token.as_bytes())
    {
        debug!(
            route = "/fail/",
            status = 204,
            "Received trampoline client failure"
        );
        let _ = write_http_response(&mut stream, "204 No Content", None, &[], &[]).await;
        let _ = stream.shutdown().await;
        drain_peer_eof(&mut stream).await;
        state.finish(Err(ProviderError::ClientReportedFailure(
            "trampoline script reported upload error".to_string(),
        )));
        return;
    }

    let _ = write_http_response(
        &mut stream,
        "404 Not Found",
        Some("text/plain; charset=utf-8"),
        &[],
        b"Not found",
    )
    .await;
    record_rejection(&state);
}

fn record_rejection(state: &SharedState) {
    let count = state.rejections.fetch_add(1, Ordering::AcqRel) + 1;
    if count >= MAX_REJECTED_REQUESTS {
        state.finish(Err(ProviderError::ServerIo(format!(
            "exceeded maximum rejected requests ({MAX_REJECTED_REQUESTS})"
        ))));
    }
}

enum ReadHeadError {
    TooLarge,
    EofOrIo,
}

async fn read_request_head(stream: &mut TcpStream) -> Result<Vec<u8>, ReadHeadError> {
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 1024];

    loop {
        let n = stream
            .read(&mut chunk)
            .await
            .map_err(|_| ReadHeadError::EofOrIo)?;
        if n == 0 {
            return Err(ReadHeadError::EofOrIo);
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(head_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            if head_end + 4 > MAX_REQUEST_HEAD_BYTES {
                return Err(ReadHeadError::TooLarge);
            }
            buf.truncate(head_end + 4);
            return Ok(buf);
        }
        if buf.len() > MAX_REQUEST_HEAD_BYTES {
            return Err(ReadHeadError::TooLarge);
        }
    }
}

fn parse_request_line(head: &[u8]) -> Option<(&str, &str)> {
    let end = head.windows(2).position(|w| w == b"\r\n")?;
    let line = std::str::from_utf8(&head[..end]).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?;
    let target = parts.next()?;
    let version = parts.next()?;
    if parts.next().is_some() || !matches!(version, "HTTP/1.0" | "HTTP/1.1") {
        return None;
    }
    let path = target.split('?').next().unwrap_or(target);
    Some((method, path))
}

async fn drain_peer_eof(stream: &mut TcpStream) {
    let mut scratch = [0u8; 64];
    let _ = tokio::time::timeout(PEER_EOF_DRAIN_TIMEOUT, async {
        loop {
            match stream.read(&mut scratch).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    })
    .await;
}

/// Shared response writer enforcing `Connection: close` on every HTTP/1.1 response.
async fn write_http_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: Option<&str>,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) -> std::io::Result<()> {
    let mut head = String::with_capacity(256);
    let _ = write!(&mut head, "HTTP/1.1 {status}\r\n");
    if let Some(ct) = content_type {
        let _ = write!(&mut head, "Content-Type: {ct}\r\n");
        let _ = write!(&mut head, "Content-Length: {}\r\n", body.len());
    }
    for (name, value) in extra_headers {
        let _ = write!(&mut head, "{name}: {value}\r\n");
    }
    head.push_str("Connection: close\r\n\r\n");

    stream.write_all(head.as_bytes()).await?;
    if !body.is_empty() {
        stream.write_all(body).await?;
    }
    stream.flush().await
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

fn render_trampoline_html(cfg: &TrampolineConfig) -> String {
    let msgs = get_messages(cfg.lang);
    let title = escape_html(msgs.trampoline_title);
    let searching = escape_html(msgs.trampoline_searching);
    let noscript = escape_html(msgs.trampoline_noscript);
    let err_prefix = escape_html(msgs.trampoline_error_prefix);
    let manual_btn = escape_html(msgs.trampoline_manual_submit);
    let action_attr = escape_html(&cfg.target_url);
    let token_path_i = format!("/i/{}", cfg.token);
    let token_path_ack = format!("/ack/{}", cfg.token);
    let token_path_fail = format!("/fail/{}", cfg.token);
    let html_lang = match cfg.lang {
        ResolvedLanguage::En => "en",
        ResolvedLanguage::Ru => "ru",
    };

    let (form_fields, script_body) = match cfg.engine {
        VisualSearchEngine::Google => (
            r#"<input id="wl-i" type="file" name="encoded_image">"#.to_string(),
            render_google_script(
                &token_path_i,
                &token_path_ack,
                &token_path_fail,
                cfg.image.filename,
                cfg.image.mime,
                msgs.trampoline_error_prefix,
            ),
        ),
        VisualSearchEngine::GoogleLensV3 => (
            format!(
                r#"<input id="wl-i" type="file" name="encoded_image"><input type="hidden" name="processed_image_dimensions" value="{},{}">"#,
                cfg.image.width, cfg.image.height
            ),
            render_google_script(
                &token_path_i,
                &token_path_ack,
                &token_path_fail,
                cfg.image.filename,
                cfg.image.mime,
                msgs.trampoline_error_prefix,
            ),
        ),
        VisualSearchEngine::Bing => (
            r#"<input type="hidden" name="cbir" value="sbi"><input id="wl-b" type="hidden" name="imageBin" value="">"#.to_string(),
            render_bing_script(
                &token_path_i,
                &token_path_ack,
                &token_path_fail,
                msgs.trampoline_error_prefix,
            ),
        ),
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="{html_lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title>
<style>
body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#111318;color:#e2e2e9;font:15px/1.5 system-ui,-apple-system,sans-serif}}
.card{{max-width:420px;padding:24px 28px;border-radius:16px;background:#1b1f27;box-shadow:0 12px 32px rgba(0,0,0,.35);text-align:center}}
#wl-err{{display:none;margin-top:12px;color:#ffb4ab}}
#wl-btn{{display:none;margin-top:14px;padding:10px 18px;border:0;border-radius:999px;background:#a8c7fa;color:#062e6f;font-weight:600;cursor:pointer}}
form{{display:none}}
</style>
</head>
<body>
<div class="card">
<div id="wl-status">{searching}</div>
<noscript><p>{noscript}</p></noscript>
<p id="wl-err">{err_prefix}</p>
<button id="wl-btn" type="button">{manual_btn}</button>
<form id="wl-f" method="POST" enctype="multipart/form-data" action="{action_attr}">{form_fields}</form>
</div>
<script>{script_body}</script>
</body>
</html>"#
    )
}

fn render_common_js_helpers(ack_path: &str, fail_path: &str, err_prefix: &str) -> String {
    let prefix_json = serde_json_string(err_prefix);
    let ack_json = serde_json_string(ack_path);
    let fail_json = serde_json_string(fail_path);
    format!(
        r#"const wlForm=document.getElementById('wl-f');
const wlErr=document.getElementById('wl-err');
const wlBtn=document.getElementById('wl-btn');
const wlStatus=document.getElementById('wl-status');
let wlReady=false;
function wlAck(){{if(navigator.sendBeacon){{navigator.sendBeacon({ack_json});}}else{{fetch({ack_json},{{method:'POST',keepalive:true}}).catch(function(){{}});}}}}
function wlFail(e){{const msg=e&&e.message?e.message:String(e);wlStatus.style.display='none';wlErr.textContent={prefix_json}+' '+msg;wlErr.style.display='block';if(wlReady){{wlBtn.style.display='inline-block';wlBtn.onclick=function(){{wlForm.submit();}};}}fetch({fail_json},{{method:'POST',keepalive:true}}).catch(function(){{}});}}"#
    )
}

fn render_google_script(
    img_path: &str,
    ack_path: &str,
    fail_path: &str,
    filename: &str,
    mime: &str,
    err_prefix: &str,
) -> String {
    let helpers = render_common_js_helpers(ack_path, fail_path, err_prefix);
    let img_json = serde_json_string(img_path);
    let file_json = serde_json_string(filename);
    let mime_json = serde_json_string(mime);
    format!(
        r#"(async function(){{
{helpers}
try{{
const r=await fetch({img_json},{{cache:'no-store'}});
if(!r.ok)throw new Error('HTTP '+r.status);
const blob=await r.blob();
const file=new File([blob],{file_json},{{type:{mime_json}}});
const dt=new DataTransfer();
dt.items.add(file);
document.getElementById('wl-i').files=dt.files;
wlReady=true;
wlAck();
wlForm.submit();
}}catch(e){{wlFail(e);}}
}})();"#
    )
}

fn render_bing_script(img_path: &str, ack_path: &str, fail_path: &str, err_prefix: &str) -> String {
    let helpers = render_common_js_helpers(ack_path, fail_path, err_prefix);
    let img_json = serde_json_string(img_path);
    // Uses native FileReader.readAsDataURL so 3-byte Base64 groups are never split across chunks.
    format!(
        r#"(async function(){{
{helpers}
try{{
const r=await fetch({img_json},{{cache:'no-store'}});
if(!r.ok)throw new Error('HTTP '+r.status);
const blob=await r.blob();
const dataUrl=await new Promise(function(resolve,reject){{
const reader=new FileReader();
reader.onload=function(){{resolve(reader.result);}};
reader.onerror=function(){{reject(reader.error||new Error('FileReader error'));}};
reader.readAsDataURL(blob);
}});
const s=String(dataUrl);
const idx=s.indexOf(',');
if(idx<0)throw new Error('Invalid data URL');
document.getElementById('wl-b').value=s.slice(idx+1);
wlReady=true;
wlAck();
wlForm.submit();
}}catch(e){{wlFail(e);}}
}})();"#
    )
}

fn serde_json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            c if c.is_control() => {
                let _ = write!(&mut out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
#[path = "trampoline_test.rs"]
mod tests;
