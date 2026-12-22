//! The local API the app and the command line use to talk to the engine (in the service or in
//! the app), and the optional status page for phones on the home network.


use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use crate::engine::Engine;
use crate::util::*;

pub const PORT: u16 = 47812;

fn key_file() -> std::path::PathBuf {
    data_dir().join("api.key")
}

/// The key every API call must carry. The engine runs as SYSTEM or an administrator, so only
/// administrators can read it (see `system::protect_data_folder`).
pub fn read_key() -> Res<Option<String>> {
    match std::fs::read_to_string(key_file()) {
        Ok(s) => Ok(Some(s.trim().to_string()).filter(|s| !s.is_empty())),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            bail!("Flash Backup needs administrator rights. Open Terminal or Command Prompt as administrator and try again.")
        }
        Err(_) => Ok(None),
    }
}

/// A new key in a new file, so it never keeps an older file's owner or permissions.
fn make_key() -> std::io::Result<String> {
    use std::io::Write;
    let k = hex::encode(rand::random::<[u8; 24]>());
    match std::fs::remove_file(key_file()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::fs::OpenOptions::new().write(true).create_new(true).open(key_file())?.write_all(k.as_bytes())?;
    Ok(k)
}

fn respond_json(req: tiny_http::Request, code: u16, v: &Value) {
    let body = serde_json::to_vec(v).unwrap_or_default();
    let resp = tiny_http::Response::from_data(body)
        .with_status_code(code)
        .with_header(tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json; charset=utf-8"[..]).unwrap())
        .with_header(tiny_http::Header::from_bytes(&b"Cache-Control"[..], &b"no-store"[..]).unwrap());
    let _ = req.respond(resp);
}

/// Starts the API on 127.0.0.1. Returns false when the port is taken (another copy is serving).
pub fn serve(engine: Arc<Engine>) -> bool {
    let server = match tiny_http::Server::http(("127.0.0.1", PORT)) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            crate::log::warn(&format!("The local API couldn't start on port {PORT}: {e}"));
            return false;
        }
    };
    if let Err(e) = crate::system::protect_data_folder() {
        crate::log::error(&format!("The local API wasn't started, because its folder couldn't be protected: {e}"));
        return false;
    }
    let key = match make_key() {
        Ok(k) => k,
        Err(e) => {
            crate::log::error(&format!("The local API wasn't started, because its key couldn't be saved: {e}"));
            return false;
        }
    };
    for i in 0..6 {
        let (server, engine, key) = (server.clone(), engine.clone(), key.clone());
        std::thread::Builder::new()
            .name(format!("api-{i}"))
            .spawn(move || loop {
                let Ok(mut req) = server.recv() else { break };
                let ok_key = req.headers().iter().any(|h| h.field.equiv("X-Key") && h.value.as_str() == key);
                // Browsers send an Origin header; the app and the command line don't.
                let from_browser = req.headers().iter().any(|h| h.field.equiv("Origin"));
                if !ok_key || from_browser || req.url() != "/api" {
                    respond_json(req, 403, &json!({ "ok": false, "error": "Not allowed." }));
                    continue;
                }
                let mut body = String::new();
                if req.as_reader().read_to_string(&mut body).is_err() {
                    respond_json(req, 400, &json!({ "ok": false, "error": "Bad request." }));
                    continue;
                }
                let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let cmd = parsed.get("cmd").and_then(|c| c.as_str()).unwrap_or("").to_string();
                let data = parsed.get("data").cloned().unwrap_or(Value::Null);
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| engine.handle(&cmd, data)));
                let reply = match result {
                    Ok(Ok(v)) => json!({ "ok": true, "data": v }),
                    Ok(Err(e)) => json!({ "ok": false, "error": e.message }),
                    Err(_) => {
                        crate::log::error(&format!("Command '{cmd}' crashed."));
                        json!({ "ok": false, "error": "Something went wrong inside Flash Backup. The details are in the log." })
                    }
                };
                respond_json(req, 200, &reply);
            })
            .ok();
    }
    crate::log::info(&format!("Local API listening on 127.0.0.1:{PORT}."));
    true
}

/// Talks to the engine over the local API.
#[derive(Clone)]
pub struct Client {
    agent: ureq::Agent,
    key: Arc<Mutex<Option<String>>>,
}

impl Client {
    pub fn new() -> Self {
        Client {
            agent: ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(3)).timeout_read(Duration::from_secs(600)).build(),
            key: Arc::new(Mutex::new(None)),
        }
    }

    pub fn call(&self, cmd: &str, data: Value) -> Res<Value> {
        let key = {
            let mut k = self.key.lock().unwrap();
            if k.is_none() {
                *k = read_key()?;
            }
            k.clone()
        };
        let Some(key) = key else { bail!("Flash Backup's engine isn't running.") };
        let url = format!("http://127.0.0.1:{PORT}/api");
        match self.agent.post(&url).set("X-Key", &key).send_json(json!({ "cmd": cmd, "data": data })) {
            Ok(r) => {
                let v: Value = r.into_json().map_err(|e| Error::msg(format!("Unexpected answer: {e}")))?;
                if v.get("ok").and_then(|o| o.as_bool()).unwrap_or(false) {
                    Ok(v.get("data").cloned().unwrap_or(Value::Null))
                } else {
                    Err(Error::msg(v.get("error").and_then(|e| e.as_str()).unwrap_or("Unknown error.").to_string()))
                }
            }
            Err(ureq::Error::Status(403, _)) => {
                // The engine restarted with a new key.
                *self.key.lock().unwrap() = None;
                Err(Error::msg("Reconnecting to Flash Backup's engine…"))
            }
            Err(ureq::Error::Status(code, _)) => Err(Error::msg(format!("The engine answered {code}."))),
            Err(e) => {
                *self.key.lock().unwrap() = None;
                Err(Error::msg(format!("Flash Backup's engine isn't running ({e}).")))
            }
        }
    }

    pub fn get<T: serde::de::DeserializeOwned>(&self, cmd: &str, data: Value) -> Res<T> {
        let v = self.call(cmd, data)?;
        serde_json::from_value(v).map_err(|e| Error::msg(format!("Unexpected answer to '{cmd}': {e}")))
    }

    /// True when an engine answers.
    pub fn alive(&self) -> bool {
        self.call("status", Value::Null).is_ok()
    }
}

// ------------------------------------------------------------------ status page

static PAGE_RUNNING: AtomicBool = AtomicBool::new(false);

/// Keeps the status page on or off to match the settings (called now and then by the host).
pub fn sync_status_page(engine: &Arc<Engine>) {
    let s = engine.settings.get();
    if s.status_page && !PAGE_RUNNING.load(Ordering::SeqCst) {
        let port = s.status_page_port;
        match tiny_http::Server::http(("0.0.0.0", port)) {
            Ok(server) => {
                PAGE_RUNNING.store(true, Ordering::SeqCst);
                let ip = local_ip().unwrap_or_else(|| "this-pc".into());
                let key = s.status_page_key.trim().to_string();
                let url = if key.is_empty() { format!("http://{ip}:{port}/") } else { format!("http://{ip}:{port}/?key={key}") };
                *engine.status_page_url.lock().unwrap() = Some(url.clone());
                crate::log::info(&format!("Status page at {url}"));
                let engine = engine.clone();
                std::thread::Builder::new()
                    .name("status-page".into())
                    .spawn(move || {
                        let server = Arc::new(server);
                        loop {
                            let Ok(Some(req)) = server.recv_timeout(Duration::from_secs(2)) else {
                                if !engine.settings.get().status_page {
                                    break;
                                }
                                continue;
                            };
                            page_request(&engine, req);
                        }
                        PAGE_RUNNING.store(false, Ordering::SeqCst);
                        *engine.status_page_url.lock().unwrap() = None;
                        crate::log::info("Status page stopped.");
                    })
                    .ok();
            }
            Err(e) => crate::log::warn(&format!("The status page couldn't start on port {port}: {e}")),
        }
    }
}

fn local_ip() -> Option<String> {
    // The address this PC would use to reach the internet (no data is sent).
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("8.8.8.8:80").ok()?;
    Some(s.local_addr().ok()?.ip().to_string())
}

fn page_request(engine: &Arc<Engine>, req: tiny_http::Request) {
    let s = engine.settings.get();
    let url = req.url().to_string();
    let key = s.status_page_key.trim();
    if !key.is_empty() && !url.contains(&format!("key={key}")) {
        let _ = req.respond(tiny_http::Response::from_string("Add ?key=… to the address.").with_status_code(403));
        return;
    }
    if url.starts_with("/status.json") {
        respond_json(req, 200, &public_status(engine));
        return;
    }
    let html = tiny_http::Response::from_string(STATUS_PAGE)
        .with_header(tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"text/html; charset=utf-8"[..]).unwrap());
    let _ = req.respond(html);
}

/// What the status page shows: task names and results only (no paths or settings).
pub fn public_status(engine: &Arc<Engine>) -> Value {
    let st = engine.status();
    let jobs = engine.jobs.all();
    let tasks: Vec<Value> = jobs
        .iter()
        .map(|j| {
            let (ok, last) = engine.history.job_state(&j.id);
            let next = st.next_runs.iter().find(|n| n.job_id == j.id).and_then(|n| n.when);
            json!({
                "name": j.name,
                "kind": j.kind.label(),
                "enabled": j.enabled,
                "schedule": j.schedule_text(),
                "lastResult": last.as_ref().map(|l| l.status.label()),
                "lastRun": last.as_ref().map(|l| l.started.to_rfc3339()),
                "lastMessage": last.as_ref().map(|l| l.message.clone()),
                "lastSuccess": ok.map(|d| d.to_rfc3339()),
                "next": next.map(|d| d.to_rfc3339()),
            })
        })
        .collect();
    let failing = tasks.iter().filter(|t| t["lastResult"] == "Failed").count();
    json!({
        "computer": machine_name(),
        "version": VERSION,
        "time": chrono::Local::now().to_rfc3339(),
        "running": st.current.as_ref().map(|c| json!({
            "name": c.job_name, "phase": c.phase, "percent": c.percent, "paused": c.paused,
            "bytesDone": c.bytes_done, "bytesTotal": c.bytes_total,
        })),
        "healthy": failing == 0,
        "failing": failing,
        "tasks": tasks,
        "update": st.update.ready_file.as_ref().and(st.update.available.clone()),
    })
}

const STATUS_PAGE: &str = r##"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Flash Backup</title>
<style>
body{margin:0;background:#1f1f1f;color:#f2f2f2;font-family:-apple-system,Segoe UI,Roboto,sans-serif}
header{display:flex;align-items:center;gap:10px;padding:14px 16px;background:#1b1b1b;border-bottom:1px solid #2e2e2e}
header b{font-size:17px;font-weight:600}header span{color:#a8a8a8;font-size:13px;margin-left:auto}
main{padding:14px;max-width:640px;margin:0 auto}
.card{background:#2b2b2b;border:1px solid #353535;border-radius:10px;margin-bottom:12px;overflow:hidden}
.row{display:flex;align-items:center;gap:12px;padding:12px 14px;border-bottom:1px solid #353535}.row:last-child{border-bottom:0}
.dot{width:10px;height:10px;border-radius:50%;flex:none}.ok{background:#3ecf6e}.warn{background:#f0b232}.bad{background:#f05454}.idle{background:#6b6b6b}
.t{flex:1;min-width:0}.t b{display:block;font-weight:500}.t small{color:#9a9a9a;font-size:12px}
.r{color:#a8a8a8;font-size:12px;text-align:right}
.big{padding:16px 14px}.big b{font-size:18px;font-weight:600}.big p{margin:4px 0 0;color:#a8a8a8;font-size:13px}
.bar{height:6px;background:#3a3a3a;border-radius:3px;margin-top:10px;overflow:hidden}.bar i{display:block;height:100%;background:#3B82F6}
</style></head><body>
<header><svg width="22" height="22" viewBox="0 0 24 24"><circle cx="12" cy="12" r="11" fill="#1e2a44"/><path d="M12 5a7 7 0 1 0 7 7" stroke="#3B82F6" stroke-width="2.6" fill="none" stroke-linecap="round"/><path d="M15 3.5l4.3 1.2-1.3 4.4" stroke="#6EA8FF" stroke-width="2.4" fill="none" stroke-linecap="round"/><circle cx="12" cy="12" r="2.2" fill="#3B82F6"/></svg><b>Flash Backup</b><span id="pc"></span></header>
<main><div class="card big" id="sum"><b>Loading…</b></div><div class="card" id="tasks"></div></main>
<script>
const q=location.search;
function fmt(s){if(!s)return'—';const d=new Date(s),n=new Date();const t=d.toLocaleTimeString([], {hour:'2-digit',minute:'2-digit'});
if(d.toDateString()==n.toDateString())return'Today '+t;const y=new Date(n);y.setDate(n.getDate()-1);if(d.toDateString()==y.toDateString())return'Yesterday '+t;
const m=new Date(n);m.setDate(n.getDate()+1);if(d.toDateString()==m.toDateString())return'Tomorrow '+t;return d.toLocaleDateString()+' '+t}
function esc(s){return String(s??'').replace(/[&<>"]/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[c]))}
async function load(){try{const r=await fetch('status.json'+q);const s=await r.json();
document.getElementById('pc').textContent=s.computer;
let h='';if(s.running){const p=s.running.percent>=0?Math.round(s.running.percent):0;
h=`<b>${esc(s.running.paused?'Paused: ':'Running: ')+esc(s.running.name)}</b><p>${esc(s.running.phase)} · ${p}%</p><div class="bar"><i style="width:${p}%"></i></div>`}
else if(s.healthy){h='<b>All backups OK</b><p>Nothing is running right now.</p>'}else{h=`<b>${s.failing} task(s) need attention</b><p>Open Flash Backup on ${esc(s.computer)} for details.</p>`}
if(s.update)h+=`<p>Update ${esc(s.update)} is ready to install.</p>`;
document.getElementById('sum').innerHTML=h;
document.getElementById('tasks').innerHTML=s.tasks.map(t=>{const c=!t.enabled?'idle':t.lastResult=='Failed'?'bad':(t.lastResult||'').includes('warning')||t.lastResult=='Stopped part-way'?'warn':t.lastResult?'ok':'idle';
return `<div class="row"><span class="dot ${c}"></span><div class="t"><b>${esc(t.name)}</b><small>${esc(t.lastResult||'Not run yet')} · ${esc(fmt(t.lastRun))}</small></div><div class="r">${t.next?'Next<br>'+esc(fmt(t.next)):esc(t.schedule)}</div></div>`}).join('')||'<div class="row"><div class="t"><b>No tasks yet</b></div></div>';
}catch(e){document.getElementById('sum').innerHTML='<b>Can\'t reach Flash Backup</b><p>Is the PC on?</p>'}}
load();setInterval(load,5000);
</script></body></html>"##;
