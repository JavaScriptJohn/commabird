//! Optional account integration for a separately configured project.
//! Disabled in standalone builds.
//!
//! Sign-in happens in your own browser. CommaBird listens on a one-time port on
//! 127.0.0.1 for Google to send you back (the loopback flow for desktop apps,
//! with PKCE), then Firebase turns the Google sign-in into a CommaBird account.
//! Each person has one Firestore document, users/{uid}, holding the same sync
//! file the folder sync uses. The operator must restrict Firestore reads
//! and writes to that user. The refresh token stays in the system's credential
//! store; nothing here runs a server of our own.

use crate::sync::SyncFile;
use base64::Engine;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

// This standalone build has no publisher accounts. Integrators can use
// credentials for their own project only by deliberately enabling the
// custom-account feature. No official build environment variables apply.
#[cfg(feature = "custom-account")]
mod project {
    const fn value(setting: Option<&'static str>) -> &'static str {
        match setting {
            Some(s) => s,
            None => "",
        }
    }

    pub const API_KEY: &str = value(option_env!("COMMABIRD_SOURCE_FIREBASE_API_KEY"));
    pub const PROJECT_ID: &str = value(option_env!("COMMABIRD_SOURCE_FIREBASE_PROJECT"));
    pub const CLIENT_ID: &str = value(option_env!("COMMABIRD_SOURCE_GOOGLE_CLIENT_ID"));
    pub const CLIENT_SECRET: &str = value(option_env!("COMMABIRD_SOURCE_GOOGLE_CLIENT_SECRET"));
}

#[cfg(not(feature = "custom-account"))]
mod project {
    pub const API_KEY: &str = "";
    pub const PROJECT_ID: &str = "";
    pub const CLIENT_ID: &str = "";
    pub const CLIENT_SECRET: &str = "";
}
use project::*;

/// How long the browser has to come back before sign-in gives up.
const SIGN_IN_WAIT: Duration = Duration::from_secs(300);

pub fn configured() -> bool {
    !API_KEY.is_empty() && !PROJECT_ID.is_empty() && !CLIENT_ID.is_empty() && !CLIENT_SECRET.is_empty()
}

/// Who is signed in, kept in account.json next to the settings.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Account {
    pub uid: String,
    pub email: String,
    pub name: String,
    /// False until the first sync with this account finishes. That first sync
    /// merges what's here with what's there, so nothing is lost.
    pub joined: bool,
    /// When the last sync finished, in ms since the epoch.
    pub last_sync: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// This build knows its Firebase project.
    pub configured: bool,
    pub email: Option<String>,
    pub name: Option<String>,
    pub last_sync: i64,
    pub error: Option<String>,
    pub signing_in: bool,
}

struct State {
    path: Option<PathBuf>,
    account: Option<Account>,
    /// Firebase ID token and when to stop using it.
    token: Option<(String, Instant)>,
    error: Option<String>,
}

static STATE: Mutex<State> = Mutex::new(State { path: None, account: None, token: None, error: None });
static SIGNING_IN: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);
/// One sync at a time.
static SYNCING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn init(config_dir: PathBuf) {
    if !configured() {
        return;
    }
    let path = config_dir.join("account.json");
    let account = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<Account>(&s).ok())
        .filter(|a| !a.uid.is_empty());
    let mut st = STATE.lock();
    st.path = Some(path);
    st.account = account;
}

fn save(account: Option<&Account>) {
    let st = STATE.lock();
    let Some(path) = st.path.clone() else { return };
    drop(st);
    match account {
        Some(a) => {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&path, serde_json::to_vec_pretty(a).unwrap_or_default());
        }
        None => {
            let _ = std::fs::remove_file(&path);
        }
    }
}

pub fn current() -> Option<Account> {
    if !configured() {
        return None;
    }
    STATE.lock().account.clone()
}

pub fn status() -> Status {
    let st = STATE.lock();
    let a = st.account.as_ref().filter(|_| configured());
    Status {
        configured: configured(),
        email: a.map(|a| a.email.clone()),
        name: a.map(|a| a.name.clone()).filter(|n| !n.is_empty()),
        last_sync: a.map(|a| a.last_sync).unwrap_or(0),
        error: st.error.clone(),
        signing_in: SIGNING_IN.load(Ordering::SeqCst),
    }
}

pub fn set_error(e: Option<String>) {
    STATE.lock().error = e;
}

/// The first sync with this account is done, or another one finished.
pub fn synced(now: i64) {
    let mut st = STATE.lock();
    st.error = None;
    let Some(a) = st.account.as_mut() else { return };
    a.joined = true;
    a.last_sync = now;
    let a = a.clone();
    drop(st);
    save(Some(&a));
}

/// Waits for any sync in progress, and keeps others out until dropped.
pub async fn sync_guard() -> tokio::sync::MutexGuard<'static, ()> {
    SYNCING.lock().await
}

pub fn sign_out() {
    crate::keys::delete_secret("account:refresh-token");
    let mut st = STATE.lock();
    st.account = None;
    st.token = None;
    st.error = None;
    drop(st);
    save(None);
}

/// Deletes the synced document and the Firebase user, then signs out.
/// Nothing of this person is left in the account afterwards.
pub async fn delete_account() -> Result<(), String> {
    let uid = current().ok_or("You're not signed in.")?.uid;
    let token = id_token().await?;
    let res = crate::pipeline::client().delete(doc_url(&uid)).bearer_auth(&token).send().await.map_err(offline)?;
    if !res.status().is_success() && res.status().as_u16() != 404 {
        return Err(format!("Couldn't delete your synced data. {}", short(&res.text().await.unwrap_or_default())));
    }
    let res = crate::pipeline::client()
        .post(format!("https://identitytoolkit.googleapis.com/v1/accounts:delete?key={API_KEY}"))
        .json(&json!({ "idToken": token }))
        .send()
        .await
        .map_err(offline)?;
    if !res.status().is_success() {
        return Err(format!("Your synced data is gone, but the account couldn't be removed. {}", short(&res.text().await.unwrap_or_default())));
    }
    sign_out();
    Ok(())
}

pub fn cancel_sign_in() {
    CANCEL.store(true, Ordering::SeqCst);
}

// ---- signing in ---------------------------------------------------------------

/// Opens Google sign-in in the browser (through `open`) and waits for it.
pub async fn sign_in(open: impl FnOnce(&str) -> Result<(), String>) -> Result<Account, String> {
    if !configured() {
        return Err("Accounts aren't set up in this version of CommaBird yet.".into());
    }
    if SIGNING_IN.swap(true, Ordering::SeqCst) {
        // A second click: bring the browser back rather than starting over.
        return Err("Sign-in is already open in your browser.".into());
    }
    CANCEL.store(false, Ordering::SeqCst);
    let result = sign_in_inner(open).await;
    SIGNING_IN.store(false, Ordering::SeqCst);
    let account = result?;
    let mut st = STATE.lock();
    st.account = Some(account.clone());
    st.error = None;
    drop(st);
    save(Some(&account));
    Ok(account)
}

/// A consent Google sent back from the browser: the code, and what it takes
/// to trade it for tokens.
pub(crate) struct Consent {
    code: String,
    redirect: String,
    verifier: String,
}

/// Asks for Google's consent to `scope` in the browser (through `open`), by
/// the loopback flow for desktop apps with PKCE, and waits for it. `extra`
/// is added to the consent URL; `done` is what the tab says once it's back.
pub(crate) async fn consent(
    scope: &str,
    extra: &str,
    done: &'static str,
    open: impl FnOnce(&str) -> Result<(), String>,
) -> Result<Consent, String> {
    if !configured() {
        return Err("This build has no Google account configuration.".into());
    }
    CANCEL.store(false, Ordering::SeqCst);
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Couldn't start sign-in: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = format!("http://127.0.0.1:{port}");
    let verifier = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = uuid::Uuid::new_v4().simple().to_string();
    let url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope={}&code_challenge={}&code_challenge_method=S256&state={}{extra}",
        urlencoding::encode(CLIENT_ID),
        urlencoding::encode(&redirect),
        urlencoding::encode(scope),
        challenge,
        state,
    );
    open(&url)?;
    let code = tauri::async_runtime::spawn_blocking(move || wait_for_code(listener, &state, done))
        .await
        .map_err(|_| "Sign-in stopped unexpectedly.".to_string())??;
    Ok(Consent { code, redirect, verifier })
}

/// Google's tokens for a consent (id_token, access_token, and a
/// refresh_token when offline access was asked for).
pub(crate) async fn tokens(c: &Consent) -> Result<Value, String> {
    let res = crate::pipeline::client()
        .post("https://oauth2.googleapis.com/token")
        .form(&[
            ("code", c.code.as_str()),
            ("client_id", CLIENT_ID),
            ("client_secret", CLIENT_SECRET),
            ("redirect_uri", c.redirect.as_str()),
            ("grant_type", "authorization_code"),
            ("code_verifier", c.verifier.as_str()),
        ])
        .send()
        .await
        .map_err(offline)?;
    read_json(res, "Google").await
}

/// A fresh Google access token from a refresh token. Err(None) when Google
/// no longer accepts the refresh token (access was taken away).
pub(crate) async fn google_refresh(refresh: &str) -> Result<Value, Option<String>> {
    let res = crate::pipeline::client()
        .post("https://oauth2.googleapis.com/token")
        .form(&[
            ("client_id", CLIENT_ID),
            ("client_secret", CLIENT_SECRET),
            ("refresh_token", refresh),
            ("grant_type", "refresh_token"),
        ])
        .send()
        .await
        .map_err(|e| Some(offline(e)))?;
    if res.status() == reqwest::StatusCode::BAD_REQUEST || res.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(None);
    }
    read_json(res, "Google").await.map_err(Some)
}

async fn sign_in_inner(open: impl FnOnce(&str) -> Result<(), String>) -> Result<Account, String> {
    let c = consent("openid email profile", "&prompt=select_account", "You can close this tab and go back to CommaBird.", open).await?;
    // Google: the code becomes tokens.
    let google = tokens(&c).await?;
    let id_token = google["id_token"].as_str().unwrap_or_default().to_string();
    let access_token = google["access_token"].as_str().unwrap_or_default().to_string();

    // Firebase: the Google sign-in becomes a CommaBird account.
    let mut fb = firebase_sign_in(&format!("id_token={id_token}&providerId=google.com")).await;
    if matches!(&fb, Err(e) if e.contains("INVALID_IDP_RESPONSE")) && !access_token.is_empty() {
        // Firebase only takes ID tokens made for clients it knows; an access
        // token works for any client in the project.
        fb = firebase_sign_in(&format!("access_token={access_token}&providerId=google.com")).await;
    }
    let fb = fb.map_err(|e| explain_firebase(&e))?;
    let uid = fb["localId"].as_str().unwrap_or_default().to_string();
    if uid.is_empty() {
        return Err("Sign-in didn't finish. Try again.".into());
    }
    remember_tokens(&fb, "idToken", "refreshToken", "expiresIn")?;
    Ok(Account {
        uid,
        email: fb["email"].as_str().unwrap_or_default().to_string(),
        name: fb["displayName"].as_str().unwrap_or_default().to_string(),
        joined: false,
        last_sync: 0,
    })
}

async fn firebase_sign_in(post_body: &str) -> Result<Value, String> {
    let res = crate::pipeline::client()
        .post(format!("https://identitytoolkit.googleapis.com/v1/accounts:signInWithIdp?key={API_KEY}"))
        .json(&json!({
            "postBody": post_body,
            "requestUri": "http://localhost",
            "returnIdpCredential": true,
            "returnSecureToken": true,
        }))
        .send()
        .await
        .map_err(offline)?;
    read_json(res, "Firebase").await
}

fn explain_firebase(e: &str) -> String {
    if e.contains("OPERATION_NOT_ALLOWED") {
        "Google sign-in isn't switched on for this CommaBird account service yet.".into()
    } else if e.contains("USER_DISABLED") {
        "This account has been turned off.".into()
    } else {
        format!("Sign-in didn't finish. {e}")
    }
}

/// Waits for the browser to come back with `?code=…&state=…`, answering it
/// with a page that says what happened. Each connection gets its own thread,
/// so an idle one (a browser preconnect) can't hold up the real one.
fn wait_for_code(listener: TcpListener, state: &str, done: &'static str) -> Result<String, String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let (tx, rx) = std::sync::mpsc::channel::<Result<String, String>>();
    let started = Instant::now();
    loop {
        if CANCEL.load(Ordering::SeqCst) {
            return Err("Sign-in was cancelled.".into());
        }
        if started.elapsed() > SIGN_IN_WAIT {
            return Err("Sign-in timed out. Try again when you're ready.".into());
        }
        if let Ok(result) = rx.try_recv() {
            return result;
        }
        match listener.accept() {
            Ok((stream, _)) => {
                let (tx, state) = (tx.clone(), state.to_string());
                std::thread::spawn(move || {
                    if let Some(result) = answer(stream, &state, done) {
                        let _ = tx.send(result);
                    }
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(format!("Sign-in stopped: {e}")),
        }
    }
}

/// One visit to the loopback address. None when it isn't Google coming back
/// for this sign-in (a favicon, or a stray visit).
fn answer(stream: TcpStream, state: &str, done: &'static str) -> Option<Result<String, String>> {
    let query = read_request(&stream)?;
    let param = |name: &str| {
        query.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            (k == name).then(|| urlencoding::decode(v).map(|v| v.into_owned()).unwrap_or_default())
        })
    };
    if param("state").as_deref() != Some(state) {
        respond(stream, 404, "Not found", "");
        return None;
    }
    if let Some(code) = param("code").filter(|c| !c.is_empty()) {
        respond(stream, 200, "You're all set", done);
        return Some(Ok(code));
    }
    respond(stream, 200, "Sign-in didn't finish", "Go back to CommaBird and try again.");
    Some(Err(match param("error").as_deref() {
        Some("access_denied") => "Sign-in was cancelled.".into(),
        Some(e) => format!("Google said: {e}"),
        None => "Sign-in didn't finish. Try again.".into(),
    }))
}

/// The query string of a GET request, or None for anything else.
fn read_request(mut stream: &TcpStream) -> Option<String> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < 16 * 1024 {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let text = String::from_utf8_lossy(&buf);
    let target = text.lines().next()?.strip_prefix("GET ")?.split(' ').next()?;
    Some(target.split_once('?').map(|(_, q)| q.to_string()).unwrap_or_default())
}

// Only the fixed UI strings above may enter this page. Never reflect a
// parameter from the callback URL or load an asset over the network.
fn sign_in_page(title: &'static str, body: &'static str) -> String {
    let bird = base64::engine::general_purpose::STANDARD.encode(include_bytes!("../icons/128x128.png"));
    include_str!("signin.html")
        .replace("%HEADING%", title)
        .replace("%DETAIL%", body)
        .replace("%BIRD%", &bird)
}

fn respond(mut stream: TcpStream, code: u16, title: &'static str, body: &'static str) {
    let page = if body.is_empty() { String::new() } else { sign_in_page(title, body) };
    let reason = if code == 200 { "OK" } else { "Not Found" };
    let _ = write!(
        stream,
        "HTTP/1.1 {code} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{page}",
        page.len()
    );
    let _ = stream.flush();
}

// ---- tokens ---------------------------------------------------------------------

fn remember_tokens(v: &Value, id: &str, refresh: &str, expires: &str) -> Result<String, String> {
    let token = v[id].as_str().unwrap_or_default().to_string();
    let refresh = v[refresh].as_str().unwrap_or_default();
    if token.is_empty() || refresh.is_empty() {
        return Err("Sign-in didn't finish. Try again.".into());
    }
    crate::keys::set_secret("account:refresh-token", refresh)?;
    let secs = v[expires].as_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(3600);
    // Renew a few minutes early so a sync never starts with a dying token.
    let until = Instant::now() + Duration::from_secs(secs.saturating_sub(300).max(60));
    STATE.lock().token = Some((token.clone(), until));
    Ok(token)
}

async fn id_token() -> Result<String, String> {
    if let Some((t, until)) = STATE.lock().token.clone() {
        if Instant::now() < until {
            return Ok(t);
        }
    }
    let refresh = crate::keys::get_secret("account:refresh-token").ok_or(SIGN_IN_AGAIN)?;
    let res = crate::pipeline::client()
        .post(format!("https://securetoken.googleapis.com/v1/token?key={API_KEY}"))
        .form(&[("grant_type", "refresh_token"), ("refresh_token", refresh.as_str())])
        .send()
        .await
        .map_err(offline)?;
    if res.status().as_u16() == 400 || res.status().as_u16() == 403 {
        return Err(SIGN_IN_AGAIN.into());
    }
    let v = read_json(res, "Your account").await?;
    remember_tokens(&v, "id_token", "refresh_token", "expires_in")
}

const SIGN_IN_AGAIN: &str = "Sign in again to keep syncing.";

// ---- the synced document --------------------------------------------------------

fn doc_url(uid: &str) -> String {
    format!("https://firestore.googleapis.com/v1/projects/{PROJECT_ID}/databases/(default)/documents/users/{uid}")
}

/// The account's sync file, and the document's version to write against
/// (None when there's no document yet).
pub async fn fetch(uid: &str) -> Result<(Option<SyncFile>, Option<String>), String> {
    let token = id_token().await?;
    let res = crate::pipeline::client().get(doc_url(uid)).bearer_auth(&token).send().await.map_err(offline)?;
    if res.status().as_u16() == 404 {
        return Ok((None, None));
    }
    let doc = read_json(res, "Your account").await?;
    let version = doc["updateTime"].as_str().map(str::to_string);
    let file = doc["fields"]["data"]["stringValue"].as_str().and_then(|s| serde_json::from_str::<SyncFile>(s).ok());
    Ok((file, version))
}

/// Writes the sync file, only if nobody else wrote since `version` was read.
/// Ok(false) means someone did: read again and merge.
pub async fn store(uid: &str, file: &SyncFile, version: Option<&str>) -> Result<bool, String> {
    let token = id_token().await?;
    let precondition = match version {
        Some(v) => format!("currentDocument.updateTime={}", urlencoding::encode(v)),
        None => "currentDocument.exists=false".into(),
    };
    let data = serde_json::to_string(file).map_err(|e| e.to_string())?;
    let body = json!({ "fields": {
        "data": { "stringValue": data },
        "app": { "stringValue": format!("CommaBird {}", env!("CARGO_PKG_VERSION")) },
    }});
    let res = crate::pipeline::client()
        .patch(format!("{}?{precondition}", doc_url(uid)))
        .bearer_auth(&token)
        .json(&body)
        .send()
        .await
        .map_err(offline)?;
    let code = res.status().as_u16();
    if code == 409 || code == 404 {
        return Ok(false);
    }
    if code == 400 {
        let text = res.text().await.unwrap_or_default();
        if text.contains("FAILED_PRECONDITION") {
            return Ok(false);
        }
        return Err(format!("Your account didn't take the change. {}", short(&text)));
    }
    read_json(res, "Your account").await.map(|_| true)
}

fn offline(e: reqwest::Error) -> String {
    if e.is_timeout() || e.is_connect() {
        "Can't reach your account right now. CommaBird will keep trying.".into()
    } else {
        format!("Can't reach your account right now: {e}")
    }
}

async fn read_json(res: reqwest::Response, who: &str) -> Result<Value, String> {
    let code = res.status();
    let text = res.text().await.unwrap_or_default();
    if code.is_success() {
        return serde_json::from_str(&text).map_err(|_| format!("{who} sent something CommaBird didn't understand."));
    }
    if code.as_u16() == 401 {
        STATE.lock().token = None;
        return Err(SIGN_IN_AGAIN.into());
    }
    if code.as_u16() == 403 && who == "Your account" {
        return Err("Your account's storage turned CommaBird away. Check the Firestore rules.".into());
    }
    Err(format!("{who} said no ({}). {}", code.as_u16(), short(&text)))
}

/// The useful part of an error reply.
fn short(text: &str) -> String {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let msg = v["error"]["message"].as_str().or(v["error_description"].as_str()).or(v["error"].as_str()).unwrap_or(text);
    msg.chars().take(200).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(feature = "custom-account"))]
    #[test]
    fn standalone_build_cannot_start_account_or_calendar_consent() {
        assert!(!configured());
        tauri::async_runtime::block_on(async {
            assert!(sign_in(|_| panic!("unexpected account browser")).await.is_err());
            assert!(crate::calendar::connect(|_| panic!("unexpected calendar browser")).await.is_err());
        });
    }

    #[test]
    fn sign_in_page_is_self_contained() {
        let page = sign_in_page("All set", "Go back to CommaBird.");
        assert!(page.contains("<h1>All set</h1>"));
        assert!(page.contains("<p>Go back to CommaBird.</p>"));
        assert!(page.contains("data:image/png;base64,iVBOR"));
        assert!(!page.contains("https:") && !page.contains("http:"));
    }

    #[test]
    fn pkce_challenge_matches_the_rfc_example() {
        // RFC 7636, appendix B.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }
}
