mod crawl;
mod db;
mod model;
mod search;

use rusqlite::{Connection, ErrorCode};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use tiny_http::{Header, Method, Request, Response, Server};
use tokio::sync::Mutex;

const BIND_ADDRESS: &str = "127.0.0.1:8082";
const LOCALHOST_ADDRESS: &str = "localhost:8082";

type Reply = Response<Cursor<Vec<u8>>>;
type ApiResult = Result<Reply, ApiError>;
type AppResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

struct ApiError(u16, &'static str);

impl From<rusqlite::Error> for ApiError {
    fn from(error: rusqlite::Error) -> Self {
        if let rusqlite::Error::SqliteFailure(code, _) = &error {
            match code.code {
                ErrorCode::ConstraintViolation => return Self(400, "Invalid job fields."),
                ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => {
                    return Self(503, "Database busy. Try again.");
                }
                _ => {}
            }
        }
        eprintln!("Database error: {error}");
        Self(500, "Database error.")
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> AppResult<()> {
    let path = env::var_os("JOB_SEARCH_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("data/jobs.sqlite3"));
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    db::initialize(&path)?;
    let schedule_connection = db::open(&path)?;

    let server = Arc::new(Server::http(BIND_ADDRESS)?);
    let stopping = Arc::new(AtomicBool::new(false));
    let search_lock = Arc::new(Mutex::new(()));
    let mut workers = Vec::new();
    for _ in 0..4 {
        let server = Arc::clone(&server);
        let stopping = Arc::clone(&stopping);
        let search_lock = Arc::clone(&search_lock);
        // Each worker owns its connection instead of sharing one behind a lock
        let mut connection = db::open(&path)?;
        let path = path.clone();
        workers.push(thread::spawn(move || {
            while !stopping.load(Ordering::Relaxed) {
                let mut request = match server.recv_timeout(Duration::from_secs(1)) {
                    Ok(Some(request)) => request,
                    Ok(None) => continue,
                    Err(error) => {
                        eprintln!("Request error: {error}");
                        break;
                    }
                };
                // Keep browser requests on the local website
                let reply = if request.headers().iter().any(|header| {
                    (header.field.equiv("Host")
                        && !matches!(header.value.as_str(), BIND_ADDRESS | LOCALHOST_ADDRESS))
                        || (header.field.equiv("Origin")
                            && !matches!(
                                header.value.as_str().strip_prefix("http://"),
                                Some(BIND_ADDRESS | LOCALHOST_ADDRESS)
                            ))
                }) {
                    json_reply(403, json!({"error": "Invalid host or origin."}))
                } else if request.method() == &Method::Post && request.url() == "/api/search" {
                    manual_search(&path, &stopping, &search_lock)
                } else {
                    route(&mut request, &mut connection).unwrap_or_else(
                        |ApiError(status, message)| json_reply(status, json!({"error": message})),
                    )
                };
                if let Err(error) = request.respond(reply) {
                    eprintln!("Response error: {error}");
                }
            }
        }));
    }
    println!("Job Search is running at http://{BIND_ADDRESS}");
    let outcome = tokio::select! {
        _ = run_scheduled_searches(&path, &schedule_connection, &stopping, &search_lock) => Ok(()),
        result = shutdown_signal() => result.map_err(Into::into),
    };
    stopping.store(true, Ordering::Relaxed);
    for worker in workers {
        worker.join().map_err(|_| "Request worker stopped")?;
    }
    outcome
}

async fn shutdown_signal() -> io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result?,
            _ = terminate.recv() => {},
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    Ok(())
}

fn manual_search(path: &Path, stopping: &AtomicBool, search_lock: &Mutex<()>) -> Reply {
    let Ok(_permit) = search_lock.try_lock() else {
        return json_reply(409, json!({"error": "A search is already running."}));
    };
    println!("Manual job search started");
    match search::run(path, stopping) {
        Ok(added) => json_reply(200, json!({"added": added})),
        Err(error) => {
            eprintln!("Manual job search: {error}");
            json_reply(
                500,
                json!({"error": "Search failed. Check the backend terminal."}),
            )
        }
    }
}

async fn run_scheduled_searches(
    path: &Path,
    connection: &Connection,
    stopping: &Arc<AtomicBool>,
    search_lock: &Arc<Mutex<()>>,
) {
    let mut ticks = tokio::time::interval(Duration::from_secs(1));
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        ticks.tick().await;
        match db::claim_scheduled_search(connection) {
            Ok(true) => {
                let permit = Arc::clone(search_lock).lock_owned().await;
                println!("Scheduled job search started");
                let path = path.to_owned();
                let stopping = Arc::clone(stopping);
                match tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    search::run(&path, &stopping)
                })
                .await
                {
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) => eprintln!("Job search: {error}"),
                    Err(error) => eprintln!("Job search worker: {error}"),
                }
            }
            Ok(false) => {}
            Err(error) => eprintln!("Job search schedule: {error}"),
        }
    }
}

fn reply(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> Reply {
    Response::from_data(body.into())
        .with_status_code(status)
        .with_header(Header::from_bytes("Content-Type", content_type).expect("valid header"))
        .with_header(Header::from_bytes("X-Content-Type-Options", "nosniff").expect("valid header"))
        .with_header(Header::from_bytes("Cache-Control", "no-store").expect("valid header"))
}

fn json_reply(status: u16, value: Value) -> Reply {
    reply(status, "application/json; charset=utf-8", value.to_string())
}

fn read_job(request: &mut Request) -> Result<db::JobInput, ApiError> {
    let json_type = request.headers().iter().any(|header| {
        header.field.equiv("Content-Type")
            && header
                .value
                .as_str()
                .split(';')
                .next()
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
    });
    if !json_type {
        return Err(ApiError(415, "Expected JSON."));
    }
    const MAX_BODY: usize = 16_384;
    if request
        .body_length()
        .is_some_and(|length| length > MAX_BODY)
    {
        return Err(ApiError(413, "Posting too large."));
    }
    let mut body = Vec::new();
    request
        .as_reader()
        .take((MAX_BODY + 1) as u64)
        .read_to_end(&mut body)
        .map_err(|_| ApiError(400, "Could not read posting."))?;
    if body.len() > MAX_BODY {
        return Err(ApiError(413, "Posting too large."));
    }
    let mut job: db::JobInput =
        serde_json::from_slice(&body).map_err(|_| ApiError(400, "Invalid posting JSON."))?;
    for value in [
        &mut job.title,
        &mut job.company,
        &mut job.location,
        &mut job.url,
        &mut job.notes,
        &mut job.applied_on,
    ] {
        *value = value.trim().to_owned();
    }
    let authority = job
        .url
        .strip_prefix("https://")
        .or_else(|| job.url.strip_prefix("http://"))
        .and_then(|rest| rest.split(['/', '?', '#']).next());
    if authority.is_none_or(str::is_empty)
        || job
            .url
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(ApiError(400, "Use an http or https listing URL."));
    }
    Ok(job)
}

fn route(request: &mut Request, connection: &mut Connection) -> ApiResult {
    let method = request.method().clone();
    let url = request.url().to_owned();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));

    if method == Method::Get {
        let asset: Option<(&str, &[u8])> = match path {
            "/" => Some((
                "text/html; charset=utf-8",
                include_bytes!("../../frontend/index.html"),
            )),
            "/styles.css" => Some((
                "text/css; charset=utf-8",
                include_bytes!("../../frontend/styles.css"),
            )),
            "/background.js" => Some((
                "text/javascript; charset=utf-8",
                include_bytes!("../../frontend/background.js"),
            )),
            "/script.js" => Some((
                "text/javascript; charset=utf-8",
                include_bytes!("../../frontend/script.js"),
            )),
            "/verses.json" => Some((
                "application/json; charset=utf-8",
                include_bytes!("../../frontend/verses.json"),
            )),
            "/robots.txt" => Some((
                "text/plain; charset=utf-8",
                include_bytes!("../../frontend/robots.txt"),
            )),
            "/favicon.ico" | "/images/favicon.ico" => Some((
                "image/vnd.microsoft.icon",
                include_bytes!("../../frontend/favicon.ico"),
            )),
            _ => None,
        };
        if let Some((content_type, body)) = asset {
            return Ok(reply(200, content_type, body));
        }
    }

    if path == "/api/jobs" {
        return match method {
            Method::Get => {
                let view = query
                    .split('&')
                    .find_map(|pair| pair.strip_prefix("view="))
                    .unwrap_or("opportunities");
                if !matches!(view, "all" | "opportunities" | "applied" | "dismissed") {
                    return Err(ApiError(400, "Invalid view."));
                }
                Ok(json_reply(200, json!(db::list_jobs(connection, view)?)))
            }
            Method::Post => {
                let job = read_job(request)?;
                let id = db::insert(connection, &job)?;
                Ok(json_reply(201, json!({"id": id})))
            }
            _ => Err(ApiError(405, "Method not allowed.")),
        };
    }

    if let Some(id) = path.strip_prefix("/api/jobs/") {
        let id = id
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or(ApiError(404, "Posting not found."))?;
        let changed = match method {
            Method::Put => db::update(connection, id, &read_job(request)?)?,
            Method::Delete => db::delete(connection, id)?,
            _ => return Err(ApiError(405, "Method not allowed.")),
        };
        return if changed {
            Ok(reply(204, "application/json", Vec::new()))
        } else {
            Err(ApiError(404, "Posting not found."))
        };
    }
    Err(ApiError(404, "Not found."))
}
