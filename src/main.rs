// Donasi QRIS (statis -> dinamis) untuk streamer — Rust, tanpa dependency.
// Env: HOST (default 127.0.0.1), PORT (default 3000), DATA_FILE (default ./data.json)
mod auth;
mod json;
mod qris;

use json::{n, obj, s, Json};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const PENDING_TTL: i64 = 15 * 60 * 1000;
const DONATE_HTML: &str = include_str!("../public/donate.html");
const ADMIN_HTML: &str = include_str!("../public/admin.html");
const OVERLAY_HTML: &str = include_str!("../public/overlay.html");
const LOGIN_HTML: &str = include_str!("../public/login.html");
const SESSION_TTL: i64 = 30 * 24 * 3600 * 1000; // login berlaku 30 hari
const COOKIE: &str = "qd_session";

// Tampilan & suara bawaan alert. Placeholder: {{name}} {{amount}} {{message}}
const DEFAULT_ALERT_HTML: &str = r#"<div class="box">
  <div class="who"><span class="name">{{name}}</span> donasi {{amount}}</div>
  <div class="msg">{{message}}</div>
</div>"#;
const DEFAULT_ALERT_CSS: &str = r#"/* #alert = wadah alert. Class .show ditambahkan saat alert tampil. */
#alert {
  position: fixed; left: 50%; top: 40px;
  transform: translate(-50%, -30px); opacity: 0;
  transition: all .45s cubic-bezier(.2,.8,.2,1);
}
#alert.show { opacity: 1; transform: translate(-50%, 0); }

.box {
  min-width: 420px; max-width: 720px;
  background: rgba(20,22,30,.92);
  border: 3px solid #ff5c8a; border-radius: 20px;
  padding: 22px 28px; text-align: center; color: #fff;
  box-shadow: 0 10px 40px rgba(255,92,138,.35);
  font-family: system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
}
.who  { font-size: 28px; font-weight: 800; }
.name { color: #ff5c8a; }
.msg  { font-size: 22px; margin-top: 10px; line-height: 1.35; word-wrap: break-word; }
.msg:empty { display: none; }"#;
const DEFAULT_TTS_TEXT: &str = "{{name}} donasi {{amount}} rupiah. {{message}}";

// ---------- model ----------
struct Config {
    qris: String,
    streamer_name: String,
    min_amount: i64,
    max_amount: i64,
    unique_code: bool,
    tts: bool,
    alert_seconds: i64,
    alert_html: String, // tampilan alert kustom (kosong = bawaan)
    alert_css: String,
    tts_voice: String,  // nama suara (kosong = otomatis, bahasa Indonesia)
    tts_rate: f64,      // kecepatan 0.5 - 2
    tts_pitch: f64,     // nada 0 - 2
    tts_volume: f64,    // volume 0 - 1
    tts_text: String,   // kalimat yang dibacakan (kosong = bawaan)
    beep: bool,         // bunyi "ting" saat alert muncul
}

struct Donation {
    id: String,
    name: String,
    message: String,
    amount: i64,
    total: i64,
    status: String,
    created_at: i64,
    paid_at: Option<i64>,
}

struct Db {
    admin_key: String,
    password_hash: String,
    config: Config,
    donations: Vec<Donation>,
}

impl Donation {
    fn public(&self) -> Json {
        obj(vec![
            ("id", s(&self.id)), ("name", s(&self.name)), ("message", s(&self.message)),
            ("amount", n(self.amount)), ("total", n(self.total)), ("status", s(&self.status)),
            ("createdAt", n(self.created_at)),
        ])
    }
    fn full(&self) -> Json {
        let mut j = self.public();
        if let (Json::Obj(v), Some(p)) = (&mut j, self.paid_at) {
            v.push(("paidAt".into(), n(p)));
        }
        j
    }
    fn from(j: &Json) -> Option<Donation> {
        let st = |k: &str| j.get(k).and_then(|v| v.as_string()).unwrap_or_default();
        let num = |k: &str| j.get(k).and_then(|v| v.as_f64()).map(|x| x as i64);
        Some(Donation {
            id: j.get("id")?.as_string()?,
            name: st("name"), message: st("message"),
            amount: num("amount")?, total: num("total")?,
            status: st("status"), created_at: num("createdAt").unwrap_or(0), paid_at: num("paidAt"),
        })
    }
}

impl Config {
    fn to_json(&self) -> Json {
        obj(vec![
            ("qris", s(&self.qris)), ("streamerName", s(&self.streamer_name)),
            ("minAmount", n(self.min_amount)), ("maxAmount", n(self.max_amount)),
            ("uniqueCode", Json::Bool(self.unique_code)), ("tts", Json::Bool(self.tts)),
            ("alertSeconds", n(self.alert_seconds)),
            ("alertHtml", s(&self.alert_html)), ("alertCss", s(&self.alert_css)),
            ("ttsVoice", s(&self.tts_voice)), ("ttsRate", Json::Num(self.tts_rate)),
            ("ttsPitch", Json::Num(self.tts_pitch)), ("ttsVolume", Json::Num(self.tts_volume)),
            ("ttsText", s(&self.tts_text)), ("beep", Json::Bool(self.beep)),
        ])
    }
}

impl Db {
    fn to_json(&self) -> Json {
        obj(vec![
            ("adminKey", s(&self.admin_key)),
            ("passwordHash", s(&self.password_hash)),
            ("config", self.config.to_json()),
            ("donations", Json::Arr(self.donations.iter().map(|d| d.full()).collect())),
        ])
    }
    fn load(path: &str) -> Db {
        let mut db = Db {
            admin_key: rand_hex(12),
            password_hash: String::new(),
            config: Config { qris: String::new(), streamer_name: "Streamer".into(), min_amount: 1000, max_amount: 10_000_000, unique_code: true, tts: true, alert_seconds: 8, alert_html: String::new(), alert_css: String::new(),
                tts_voice: String::new(), tts_rate: 1.0, tts_pitch: 1.0, tts_volume: 1.0, tts_text: String::new(), beep: true },
            donations: vec![],
        };
        let Ok(txt) = fs::read_to_string(path) else { return db };
        let j = match json::parse(&txt) {
            Ok(j) => j,
            Err(e) => { eprintln!("data file rusak ({}), mulai baru", e); return db; }
        };
        if let Some(k) = j.get("adminKey").and_then(|v| v.as_string()).filter(|k| !k.is_empty()) { db.admin_key = k; }
        if let Some(h) = j.get("passwordHash").and_then(|v| v.as_string()) { db.password_hash = h; }
        if let Some(c) = j.get("config") {
            apply_config(&mut db.config, c, false).ok();
        }
        if let Some(a) = j.get("donations").and_then(|v| v.as_arr()) {
            db.donations = a.iter().filter_map(Donation::from).collect();
        }
        db
    }
}

fn apply_config(c: &mut Config, b: &Json, validate_qris: bool) -> Result<(), String> {
    let num = |k: &str| b.get(k).and_then(|v| v.as_f64()).filter(|x| x.is_finite()).map(|x| x.round() as i64);
    if let Some(q) = b.get("qris").and_then(|v| v.as_string()) {
        let q = q.trim().to_string();
        if validate_qris && !q.is_empty() { qris::validate(&q)?; }
        c.qris = q;
    }
    if let Some(v) = b.get("streamerName").and_then(|v| v.as_string()) {
        let v = clean(&v, 40);
        c.streamer_name = if v.is_empty() { "Streamer".into() } else { v };
    }
    if b.get("minAmount").is_some() { c.min_amount = num("minAmount").unwrap_or(1000).max(1); }
    if b.get("maxAmount").is_some() { c.max_amount = num("maxAmount").unwrap_or(10_000_000).max(c.min_amount); }
    if let Some(v) = b.get("uniqueCode").and_then(|v| v.as_bool()) { c.unique_code = v; }
    if let Some(v) = b.get("tts").and_then(|v| v.as_bool()) { c.tts = v; }
    if b.get("alertSeconds").is_some() { c.alert_seconds = num("alertSeconds").unwrap_or(8).clamp(3, 60); }
    // HTML/CSS kustom: baris baru dipertahankan, batas 20.000 karakter
    let code = |k: &str| b.get(k).and_then(|v| v.as_string()).map(|v| v.replace('\0', "").trim().to_string());
    if let Some(v) = code("alertHtml") {
        if v.chars().count() > 20_000 { return Err("HTML alert terlalu panjang (maks 20.000 karakter)".into()); }
        c.alert_html = v;
    }
    if let Some(v) = code("alertCss") {
        if v.chars().count() > 20_000 { return Err("CSS alert terlalu panjang (maks 20.000 karakter)".into()); }
        c.alert_css = v;
    }
    let flt = |k: &str| b.get(k).and_then(|v| v.as_f64()).filter(|x| x.is_finite());
    if let Some(v) = b.get("ttsVoice").and_then(|v| v.as_string()) { c.tts_voice = clean(&v, 200); }
    if let Some(v) = flt("ttsRate") { c.tts_rate = v.clamp(0.5, 2.0); }
    if let Some(v) = flt("ttsPitch") { c.tts_pitch = v.clamp(0.0, 2.0); }
    if let Some(v) = flt("ttsVolume") { c.tts_volume = v.clamp(0.0, 1.0); }
    if let Some(v) = b.get("ttsText").and_then(|v| v.as_string()) { c.tts_text = clean(&v, 300); }
    if let Some(v) = b.get("beep").and_then(|v| v.as_bool()) { c.beep = v; }
    Ok(())
}

// ---------- app state ----------
struct App {
    db: Mutex<Db>,
    data_file: String,
    admin_clients: Mutex<Vec<TcpStream>>,
    overlay_clients: Mutex<Vec<TcpStream>>,
    sessions: Mutex<HashMap<String, i64>>, // token -> kedaluwarsa (ms)
    voices: Mutex<Json>,                   // daftar suara TTS yang tersedia di overlay (OBS)
}

impl App {
    fn session_valid(&self, token: Option<&str>) -> bool {
        let Some(t) = token else { return false };
        let mut ss = self.sessions.lock().unwrap();
        match ss.get(t) {
            Some(&exp) if exp > now_ms() => true,
            Some(_) => { ss.remove(t); false }
            None => false,
        }
    }
    fn new_session(&self) -> String {
        let t = rand_hex(24);
        let mut ss = self.sessions.lock().unwrap();
        let now = now_ms();
        ss.retain(|_, exp| *exp > now);
        ss.insert(t.clone(), now + SESSION_TTL);
        format!("{}={}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}", COOKIE, t, SESSION_TTL / 1000)
    }
    fn save(&self, db: &Db) {
        let tmp = format!("{}.tmp", self.data_file);
        if fs::write(&tmp, db.to_json().to_string()).and_then(|_| fs::rename(&tmp, &self.data_file)).is_err() {
            eprintln!("Gagal menyimpan {}", self.data_file);
        }
    }
    fn emit(&self, admin: bool, event: &str, data: &Json) {
        let msg = format!("event: {}\ndata: {}\n\n", event, data);
        let list = if admin { &self.admin_clients } else { &self.overlay_clients };
        list.lock().unwrap().retain_mut(|c| c.write_all(msg.as_bytes()).and_then(|_| c.flush()).is_ok());
    }
    fn expire_old(&self) {
        let now = now_ms();
        let mut db = self.db.lock().unwrap();
        let mut changed = false;
        for d in db.donations.iter_mut() {
            if d.status == "pending" && now - d.created_at > PENDING_TTL {
                d.status = "expired".into();
                changed = true;
            }
        }
        if changed {
            self.save(&db);
            drop(db);
            self.emit(true, "update", &obj(vec![]));
        }
    }
    // Pengaturan yang dikirim ke overlay (kolom kosong diisi bawaan)
    fn overlay_cfg(c: &Config) -> Json {
        let or = |v: &str, d: &str| if v.trim().is_empty() { d.to_string() } else { v.to_string() };
        obj(vec![
            ("tts", Json::Bool(c.tts)), ("alertSeconds", n(c.alert_seconds)),
            ("alertHtml", s(&or(&c.alert_html, DEFAULT_ALERT_HTML))),
            ("alertCss", s(&or(&c.alert_css, DEFAULT_ALERT_CSS))),
            ("ttsVoice", s(&c.tts_voice)), ("ttsRate", Json::Num(c.tts_rate)),
            ("ttsPitch", Json::Num(c.tts_pitch)), ("ttsVolume", Json::Num(c.tts_volume)),
            ("ttsText", s(&or(&c.tts_text, DEFAULT_TTS_TEXT))), ("beep", Json::Bool(c.beep)),
        ])
    }
}

// ---------- util ----------
fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}
fn rand_bytes(len: usize) -> Vec<u8> {
    let mut b = vec![0u8; len];
    if fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_err() {
        // fallback (misal di Windows): campuran waktu & alamat
        let mut x = now_ms() as u64 ^ (&b as *const _ as u64) ^ ((std::process::id() as u64) << 32);
        for v in b.iter_mut() {
            x ^= x << 13; x ^= x >> 7; x ^= x << 17;
            *v = x as u8;
        }
    }
    b
}
fn rand_hex(len: usize) -> String {
    rand_bytes(len).iter().map(|b| format!("{:02x}", b)).collect()
}
fn rand_u32() -> u32 {
    let b = rand_bytes(4);
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}
fn clean(v: &str, max: usize) -> String {
    let t: String = v.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    t.trim().chars().take(max).collect::<String>().trim().to_string()
}
fn fmt_rp(v: i64) -> String {
    let d = v.abs().to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i) % 3 == 0 { out.push('.'); }
        out.push(c);
    }
    format!("Rp{}{}", if v < 0 { "-" } else { "" }, out)
}
fn url_decode(v: &str) -> String {
    let b = v.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => { out.push(b' '); i += 1; }
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(x) => { out.push(x); i += 3; }
                    Err(_) => { out.push(b'%'); i += 1; }
                }
            }
            c => { out.push(c); i += 1; }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
fn parse_query(q: &str) -> HashMap<String, String> {
    q.split('&').filter(|x| !x.is_empty()).map(|kv| {
        let mut it = kv.splitn(2, '=');
        (url_decode(it.next().unwrap_or("")), url_decode(it.next().unwrap_or("")))
    }).collect()
}

// ---------- http ----------
enum Resp {
    Json(u16, Json),
    JsonCookie(u16, Json, String),
    Html(&'static str),
    Redirect(&'static str),
    Sse(bool),
}

fn ok_json() -> Json {
    obj(vec![("ok", Json::Bool(true))])
}

fn err(code: u16, m: &str) -> Resp {
    Resp::Json(code, obj(vec![("error", s(m))]))
}

fn write_resp(stream: &mut TcpStream, code: u16, ctype: &str, body: &[u8]) {
    write_resp_h(stream, code, ctype, body, "");
}

fn write_resp_h(stream: &mut TcpStream, code: u16, ctype: &str, body: &[u8], extra: &str) {
    let text = match code { 200 => "OK", 302 => "Found", 400 => "Bad Request", 401 => "Unauthorized", 403 => "Forbidden", 404 => "Not Found", 413 => "Payload Too Large", 503 => "Service Unavailable", _ => "Error" };
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\n{}Connection: close\r\n\r\n",
        code, text, ctype, body.len(), extra
    );
    let _ = stream.write_all(head.as_bytes()).and_then(|_| stream.write_all(body)).and_then(|_| stream.flush());
}

fn handle(mut stream: TcpStream, app: Arc<App>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let Ok(clone) = stream.try_clone() else { return };
    let mut reader = BufReader::new(clone);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 { return; }
    let mut parts = line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else { return };
    let (method, target) = (method.to_string(), target.to_string());

    let mut content_len = 0usize;
    let mut session: Option<String> = None;
    let mut header_bytes = 0usize;
    loop {
        let mut h = String::new();
        let r = reader.read_line(&mut h).unwrap_or(0);
        header_bytes += r;
        if r == 0 || h == "\r\n" || h == "\n" || header_bytes > 16_384 { break; }
        if let Some((k, v)) = h.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            } else if k.trim().eq_ignore_ascii_case("cookie") {
                for c in v.split(';') {
                    if let Some((ck, cv)) = c.trim().split_once('=') {
                        if ck == COOKIE { session = Some(cv.trim().to_string()); }
                    }
                }
            }
        }
    }
    if content_len > 100_000 {
        return write_resp(&mut stream, 413, "application/json", b"{\"error\":\"Terlalu besar\"}");
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 && reader.read_exact(&mut body).is_err() { return; }

    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let q = parse_query(query);

    let resp = match route(&app, &method, path, &q, &body, session.as_deref()) {
        Ok(r) => r,
        Err(e) => err(400, &e),
    };
    match resp {
        Resp::Json(code, j) => write_resp(&mut stream, code, "application/json; charset=utf-8", j.to_string().as_bytes()),
        Resp::JsonCookie(code, j, cookie) => write_resp_h(&mut stream, code, "application/json; charset=utf-8", j.to_string().as_bytes(), &format!("Set-Cookie: {}\r\n", cookie)),
        Resp::Html(h) => write_resp(&mut stream, 200, "text/html; charset=utf-8", h.as_bytes()),
        Resp::Redirect(to) => write_resp_h(&mut stream, 302, "text/plain", b"", &format!("Location: {}\r\n", to)),
        Resp::Sse(admin) => {
            let cfg = App::overlay_cfg(&app.db.lock().unwrap().config);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nX-Accel-Buffering: no\r\nConnection: keep-alive\r\n\r\nretry: 3000\nevent: config\ndata: {}\n\n",
                cfg
            );
            if stream.write_all(head.as_bytes()).is_ok() {
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                let list = if admin { &app.admin_clients } else { &app.overlay_clients };
                list.lock().unwrap().push(stream);
            }
        }
    }
}

fn route(app: &App, method: &str, path: &str, q: &HashMap<String, String>, body: &[u8], session: Option<&str>) -> Result<Resp, String> {
    let get = method == "GET";
    let post = method == "POST";
    let parse_body = || -> Result<Json, String> {
        if body.is_empty() { return Ok(obj(vec![])); }
        json::parse(std::str::from_utf8(body).map_err(|_| "Body bukan UTF-8")?)
    };

    // halaman
    if get && (path == "/" || path == "/donate") { return Ok(Resp::Html(DONATE_HTML)); }
    let logged_in = app.session_valid(session);
    let key_ok = {
        let key = app.db.lock().unwrap().admin_key.clone();
        q.get("key").map(|k| auth::ct_eq(k.as_bytes(), key.as_bytes())).unwrap_or(false)
    };
    if get && path == "/login" { return Ok(Resp::Html(LOGIN_HTML)); }
    if get && path == "/admin" {
        return Ok(if logged_in || key_ok { Resp::Html(ADMIN_HTML) } else { Resp::Redirect("/login") });
    }
    if get && path == "/overlay" { return Ok(Resp::Html(OVERLAY_HTML)); }
    if get && path == "/healthz" { return Ok(Resp::Json(200, obj(vec![("ok", Json::Bool(true))]))); }

    // publik
    if get && path == "/api/info" {
        let db = app.db.lock().unwrap();
        let c = &db.config;
        return Ok(Resp::Json(200, obj(vec![
            ("streamerName", s(&c.streamer_name)), ("minAmount", n(c.min_amount)), ("maxAmount", n(c.max_amount)),
            ("ready", Json::Bool(!c.qris.is_empty())), ("uniqueCode", Json::Bool(c.unique_code)),
        ])));
    }
    if post && path == "/api/donate" {
        let b = parse_body()?;
        let mut db = app.db.lock().unwrap();
        if db.config.qris.is_empty() { return Ok(err(503, "Streamer belum mengatur QRIS")); }
        let amount = b.get("amount").and_then(|v| v.as_f64()).filter(|x| x.is_finite()).map(|x| x.round() as i64).unwrap_or(0);
        let (min, max) = (db.config.min_amount, db.config.max_amount);
        if amount < min || amount > max {
            return Ok(err(400, &format!("Nominal harus {} – {}", fmt_rp(min), fmt_rp(max))));
        }
        let total = if db.config.unique_code {
            let used: Vec<i64> = db.donations.iter().filter(|d| d.status == "pending").map(|d| d.total).collect();
            (0..200).map(|_| amount + 1 + (rand_u32() % 99) as i64).find(|t| !used.contains(t))
                .unwrap_or(amount + 1 + (rand_u32() % 999) as i64)
        } else { amount };
        let name = clean(&b.get("name").and_then(|v| v.as_string()).unwrap_or_default(), 40);
        let d = Donation {
            id: rand_hex(6),
            name: if name.is_empty() { "Anonim".into() } else { name },
            message: clean(&b.get("message").and_then(|v| v.as_string()).unwrap_or_default(), 200),
            amount, total, status: "pending".into(), created_at: now_ms(), paid_at: None,
        };
        let payload = qris::to_dynamic(&db.config.qris, total)?;
        let mut out = d.public();
        if let Json::Obj(v) = &mut out {
            v.push(("payload".into(), s(&payload)));
            v.push(("expiresAt".into(), n(d.created_at + PENDING_TTL)));
        }
        db.donations.insert(0, d);
        db.donations.truncate(1000);
        app.save(&db);
        drop(db);
        app.emit(true, "update", &obj(vec![]));
        return Ok(Resp::Json(200, out));
    }
    if get && path.starts_with("/api/donation/") {
        let id = &path["/api/donation/".len()..];
        let db = app.db.lock().unwrap();
        return Ok(match db.donations.iter().find(|d| d.id == id) {
            Some(d) => Resp::Json(200, d.public()),
            None => err(404, "Tidak ditemukan"),
        });
    }

    // ---------- login ----------
    if get && path == "/api/auth/status" {
        let setup = app.db.lock().unwrap().password_hash.is_empty();
        return Ok(Resp::Json(200, obj(vec![("setup", Json::Bool(setup)), ("loggedIn", Json::Bool(logged_in))])));
    }
    if post && path == "/api/auth/setup" {
        let b = parse_body()?;
        let pw = b.get("password").and_then(|v| v.as_string()).unwrap_or_default();
        if pw.chars().count() < 8 { return Ok(err(400, "Password minimal 8 karakter")); }
        if pw.len() > 200 { return Ok(err(400, "Password terlalu panjang")); }
        let hash = auth::hash_password(&pw, &rand_bytes(16));
        let mut db = app.db.lock().unwrap();
        if !db.password_hash.is_empty() { return Ok(err(403, "Password sudah pernah dibuat. Silakan login.")); }
        db.password_hash = hash;
        app.save(&db);
        drop(db);
        return Ok(Resp::JsonCookie(200, ok_json(), app.new_session()));
    }
    if post && path == "/api/auth/login" {
        let b = parse_body()?;
        let pw = b.get("password").and_then(|v| v.as_string()).unwrap_or_default();
        let stored = app.db.lock().unwrap().password_hash.clone();
        if stored.is_empty() { return Ok(err(400, "Password belum dibuat")); }
        if pw.len() > 200 || !auth::verify_password(&pw, &stored) {
            thread::sleep(Duration::from_secs(1)); // perlambat tebak-tebakan password
            return Ok(err(401, "Password salah"));
        }
        return Ok(Resp::JsonCookie(200, ok_json(), app.new_session()));
    }
    if post && path == "/api/auth/logout" {
        if let Some(t) = session { app.sessions.lock().unwrap().remove(t); }
        return Ok(Resp::JsonCookie(200, ok_json(), format!("{}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0", COOKIE)));
    }

    // ---------- admin & overlay: butuh login (atau ?key= untuk overlay OBS) ----------
    if path.starts_with("/api/admin") || path == "/api/events" {
        if !(logged_in || key_ok) {
            return Ok(err(401, "Belum login"));
        }
    } else {
        return Ok(err(404, "Not found"));
    }

    if post && path == "/api/admin/password" {
        let b = parse_body()?;
        let old = b.get("old").and_then(|v| v.as_string()).unwrap_or_default();
        let new = b.get("new").and_then(|v| v.as_string()).unwrap_or_default();
        if new.chars().count() < 8 { return Ok(err(400, "Password baru minimal 8 karakter")); }
        if new.len() > 200 { return Ok(err(400, "Password terlalu panjang")); }
        let stored = app.db.lock().unwrap().password_hash.clone();
        if !stored.is_empty() && !auth::verify_password(&old, &stored) {
            thread::sleep(Duration::from_secs(1));
            return Ok(err(400, "Password lama salah"));
        }
        let hash = auth::hash_password(&new, &rand_bytes(16));
        let mut db = app.db.lock().unwrap();
        db.password_hash = hash;
        app.save(&db);
        return Ok(Resp::Json(200, ok_json()));
    }

    if get && path == "/api/events" {
        return Ok(Resp::Sse(q.get("role").map(|r| r == "admin").unwrap_or(false)));
    }
    if get && path == "/api/admin/state" {
        app.expire_old();
        let db = app.db.lock().unwrap();
        let info = if db.config.qris.is_empty() { Json::Null } else {
            match qris::validate(&db.config.qris) {
                Ok(i) => obj(vec![("merchantName", s(&i.merchant_name)), ("city", s(&i.city)), ("isStatic", Json::Bool(i.is_static))]),
                Err(e) => obj(vec![("error", s(&e))]),
            }
        };
        let paid: Vec<&Donation> = db.donations.iter().filter(|d| d.status == "paid").collect();
        return Ok(Resp::Json(200, obj(vec![
            ("overlayKey", s(&db.admin_key)),
            ("overlayVoices", app.voices.lock().unwrap().clone()),
            ("defaults", obj(vec![
                ("alertHtml", s(DEFAULT_ALERT_HTML)), ("alertCss", s(DEFAULT_ALERT_CSS)), ("ttsText", s(DEFAULT_TTS_TEXT)),
            ])),
            ("hasPassword", Json::Bool(!db.password_hash.is_empty())),
            ("config", db.config.to_json()),
            ("qrisInfo", info),
            ("donations", Json::Arr(db.donations.iter().take(200).map(|d| d.full()).collect())),
            ("stats", obj(vec![("count", n(paid.len() as i64)), ("total", n(paid.iter().map(|d| d.total).sum()))])),
        ])));
    }
    if post && path == "/api/admin/config" {
        let b = parse_body()?;
        let mut db = app.db.lock().unwrap();
        apply_config(&mut db.config, &b, true)?;
        app.save(&db);
        let cfg = App::overlay_cfg(&db.config);
        drop(db);
        app.emit(false, "config", &cfg);
        return Ok(Resp::Json(200, obj(vec![("ok", Json::Bool(true))])));
    }
    // Overlay (OBS) melaporkan suara TTS yang tersedia di komputernya
    if post && path == "/api/admin/voices" {
        let b = parse_body()?;
        let list: Vec<Json> = b.get("voices").and_then(|v| v.as_arr()).map(|a| {
            a.iter().take(300).filter_map(|v| {
                let name = clean(&v.get("name")?.as_string()?, 200);
                if name.is_empty() { return None; }
                let lang = clean(&v.get("lang").and_then(|x| x.as_string()).unwrap_or_default(), 20);
                Some(obj(vec![("name", s(&name)), ("lang", s(&lang))]))
            }).collect()
        }).unwrap_or_default();
        *app.voices.lock().unwrap() = Json::Arr(list);
        app.emit(true, "voices", &obj(vec![]));
        return Ok(Resp::Json(200, ok_json()));
    }
    if post && path == "/api/admin/test" {
        app.emit(false, "alert", &obj(vec![
            ("name", s("Tes Alert")), ("amount", n(10000)), ("total", n(10000)), ("message", s("Halo! Ini cuma tes overlay 👋")),
        ]));
        return Ok(Resp::Json(200, obj(vec![("ok", Json::Bool(true))])));
    }
    if post {
        for action in ["confirm", "reject", "replay"] {
            let prefix = format!("/api/admin/{}/", action);
            if let Some(id) = path.strip_prefix(&prefix) {
                let mut db = app.db.lock().unwrap();
                let Some(d) = db.donations.iter_mut().find(|d| d.id == id) else { return Ok(err(404, "Tidak ditemukan")) };
                let mut alert = None;
                if action == "reject" {
                    d.status = "rejected".into();
                } else {
                    d.status = "paid".into();
                    if d.paid_at.is_none() { d.paid_at = Some(now_ms()); }
                    alert = Some(d.public());
                }
                app.save(&db);
                drop(db);
                if let Some(a) = alert { app.emit(false, "alert", &a); }
                app.emit(true, "update", &obj(vec![]));
                return Ok(Resp::Json(200, obj(vec![("ok", Json::Bool(true))])));
            }
        }
    }
    Ok(err(404, "Not found"))
}

fn main() {
    let host = env::var("HOST").unwrap_or_else(|_| "127.0.0.1".into());
    let port = env::var("PORT").unwrap_or_else(|_| "3000".into());
    let data_file = env::var("DATA_FILE").unwrap_or_else(|_| "data.json".into());

    let mut db = Db::load(&data_file);
    // ADMIN_KEY dari env (misal Kubernetes Secret) mengalahkan key di data file
    if let Ok(k) = env::var("ADMIN_KEY") {
        let k = k.trim().to_string();
        if k.len() >= 16 { db.admin_key = k; }
        else if !k.is_empty() { eprintln!("ADMIN_KEY terlalu pendek (min 16 karakter), diabaikan"); }
    }
    // RESET_PASSWORD=true: hapus password admin (untuk lupa password), lalu buat lagi di /login
    if matches!(env::var("RESET_PASSWORD").as_deref(), Ok("true") | Ok("1")) {
        db.password_hash.clear();
        eprintln!("RESET_PASSWORD aktif: password admin dihapus, buat password baru di /login");
    }
    let app = Arc::new(App {
        db: Mutex::new(db),
        data_file,
        admin_clients: Mutex::new(vec![]),
        overlay_clients: Mutex::new(vec![]),
        sessions: Mutex::new(HashMap::new()),
        voices: Mutex::new(Json::Arr(vec![])),
    });
    { let db = app.db.lock().unwrap(); app.save(&db); }

    // ping SSE + kedaluwarsa donasi
    let bg = app.clone();
    thread::spawn(move || loop {
        thread::sleep(Duration::from_secs(25));
        for list in [&bg.admin_clients, &bg.overlay_clients] {
            list.lock().unwrap().retain_mut(|c| c.write_all(b": ping\n\n").is_ok());
        }
        bg.expire_old();
    });

    let addr = format!("{}:{}", host, port);
    let listener = TcpListener::bind(&addr).unwrap_or_else(|e| { eprintln!("Gagal bind {}: {}", addr, e); std::process::exit(1) });
    println!("\n=== Donasi QRIS siap di http://{} ===", addr);
    println!("Halaman donasi : /");
    println!("Panel admin    : /admin  (login pakai password; link overlay OBS ada di panel admin)\n");

    for conn in listener.incoming() {
        if let Ok(stream) = conn {
            let app = app.clone();
            thread::spawn(move || handle(stream, app));
        }
    }
}
