use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::{to_bytes, Bytes};
use axum::extract::{FromRequest, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use shrunk::{Agg, Db, DeleteResult, Error, Point, Predicate, Query, QueryStats};
use subtle::ConstantTimeEq;
use tokio::sync::{watch, Semaphore};

mod runtime;
mod select;
use runtime::{serve_limited, Config, Executor};

const MAX_BODY: usize = 1024 * 1024;
const MAX_BATCH: usize = 10_000;
const MAX_QUERY: usize = 100_000;
const MAX_SERIES: usize = 10_000;
const CHECKPOINT_WAL: u64 = 32 * 1024 * 1024;

#[derive(Clone)]
struct AppState {
    exec: Executor,
    token: Arc<[u8]>,
    reqs: Arc<Semaphore>,
}

impl AppState {
    async fn run<F>(&self, op: F) -> Result<Json<Value>, ApiError>
    where
        F: FnOnce(&mut Store) -> Result<Value, ApiError> + Send + 'static,
    {
        self.exec.run(op).await.map(Json)
    }
}

struct Store {
    db: Db,
    wal_path: PathBuf,
}

#[derive(Debug)]
struct ApiError(StatusCode, &'static str, String);

impl ApiError {
    fn bad(m: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, "invalid_request", m.into())
    }
    fn busy() -> Self {
        Self(
            StatusCode::SERVICE_UNAVAILABLE,
            "busy",
            "database busy; retry later".into(),
        )
    }
    fn internal(m: &str) -> Self {
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            m.into(),
        )
    }
}

impl From<Error> for ApiError {
    fn from(e: Error) -> Self {
        let (st, code) = match &e {
            Error::UnknownSeries(_) => (StatusCode::NOT_FOUND, "unknown_series"),
            Error::OutOfOrder { .. } | Error::Duplicate { .. } => {
                (StatusCode::CONFLICT, "timestamp_conflict")
            }
            Error::InvalidInput(_) => (StatusCode::BAD_REQUEST, "invalid_request"),
            Error::Limit(_) => (StatusCode::PAYLOAD_TOO_LARGE, "limit_exceeded"),
            _ => {
                eprintln!("db error: {e}");
                return Self::internal("database operation failed");
            }
        };
        Self(st, code, e.to_string())
    }
}

impl From<std::io::Error> for ApiError {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e).into()
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = json!({"error": {"code": self.1, "message": self.2}});
        let mut r = (self.0, Json(body)).into_response();
        if self.0 == StatusCode::SERVICE_UNAVAILABLE {
            r.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        } else if self.0 == StatusCode::UNAUTHORIZED {
            r.headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        r
    }
}

struct Body<T>(T);

fn is_json(req: &Request) -> bool {
    let ct = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok());
    ct.and_then(|v| v.split(';').next()).map(str::trim) == Some("application/json")
}

async fn read_body(req: Request) -> Result<Bytes, ApiError> {
    let f = to_bytes(req.into_body(), MAX_BODY);
    let r = tokio::time::timeout(Duration::from_secs(10), f)
        .await
        .map_err(|_| {
            ApiError(
                StatusCode::REQUEST_TIMEOUT,
                "body_timeout",
                "body timeout".into(),
            )
        })?;
    r.map_err(|_| {
        ApiError(
            StatusCode::PAYLOAD_TOO_LARGE,
            "body_limit",
            "body too large".into(),
        )
    })
}

impl<T: DeserializeOwned + Send> FromRequest<AppState> for Body<T> {
    type Rejection = ApiError;
    async fn from_request(req: Request, _: &AppState) -> Result<Self, Self::Rejection> {
        if !is_json(&req) {
            return Err(ApiError(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "content_type",
                "use application/json".into(),
            ));
        }
        let bytes = read_body(req).await?;
        serde_json::from_slice(&bytes)
            .map(Self)
            .map_err(|e| ApiError::bad(format!("invalid JSON: {e}")))
    }
}

async fn authorize(State(st): State<AppState>, req: Request, next: Next) -> Response {
    let auth = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    let supplied = auth.and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
    if !bool::from(supplied.as_bytes().ct_eq(&st.token)) {
        return ApiError(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "bearer token required".into(),
        )
        .into_response();
    }
    let Ok(_permit) = st.reqs.try_acquire() else {
        st.exec
            .metrics()
            .http_rejections
            .fetch_add(1, Ordering::Relaxed);
        return ApiError::busy().into_response();
    };
    let mut r = next.run(req).await;
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

macro_rules! reqs {
    ($($name:ident { $($f:ident : $t:ty),* $(,)? })*) => {
        $(#[derive(Deserialize)] #[serde(deny_unknown_fields)] struct $name { $($f: $t),* })*
    };
}

reqs! {
    InputPt { ts: i64, value: f64 }
    Filter { op: String, value: f64 }
    WriteReq { series: String, points: Vec<InputPt> }
    QueryReq { series: String, from: Option<i64>, to: Option<i64>, limit: Option<usize>, filter: Option<Filter> }
    AggReq { series: String, from: Option<i64>, to: Option<i64>, agg: String, filter: Option<Filter> }
    DeleteReq { series: String, from: Option<i64>, to: Option<i64> }
    SeriesReq { series: String }
    RetainReq { cutoff: Option<i64>, now: Option<i64>, window_ms: Option<i64> }
    DownsampleReq { series: String, from: Option<i64>, to: Option<i64>, interval_ms: i64, agg: String, limit: Option<usize> }
    RollupReq { series: String, target: String, from: Option<i64>, to: Option<i64>, interval_ms: i64, agg: String, max_buckets: Option<usize> }
}

fn check_ref(s: &str) -> Result<(), ApiError> {
    if s.len() <= 1024 {
        Ok(())
    } else {
        Err(ApiError::bad("series name too long"))
    }
}
fn check_new(s: &str) -> Result<(), ApiError> {
    if !s.is_empty() && s.len() <= 255 && !s.chars().any(char::is_control) {
        Ok(())
    } else {
        Err(ApiError::bad("invalid series name"))
    }
}
fn check_range(s: &str, f: Option<i64>, t: Option<i64>) -> Result<(i64, i64), ApiError> {
    check_ref(s)?;
    let (f, t) = (f.unwrap_or(i64::MIN), t.unwrap_or(i64::MAX));
    if f <= t {
        Ok((f, t))
    } else {
        Err(ApiError::bad("from > to"))
    }
}
fn parse_filter(f: Option<&Filter>) -> Result<Option<Predicate>, ApiError> {
    let Some(f) = f else { return Ok(None) };
    if !f.value.is_finite() {
        return Err(ApiError::bad("non-finite filter"));
    }
    Ok(Some(match f.op.as_str() {
        "gt" => Predicate::Gt(f.value),
        "ge" => Predicate::Ge(f.value),
        "lt" => Predicate::Lt(f.value),
        "le" => Predicate::Le(f.value),
        "eq" => Predicate::Eq(f.value),
        "ne" => Predicate::Ne(f.value),
        _ => return Err(ApiError::bad("invalid filter op")),
    }))
}
fn check_bucket(iv: i64, agg: &str, lim: usize) -> Result<Agg, ApiError> {
    if iv <= 0 || lim == 0 || lim > MAX_QUERY {
        return Err(ApiError::bad("invalid interval or limit"));
    }
    Agg::parse(agg).ok_or_else(|| ApiError::bad("invalid agg"))
}
fn stats_json(s: QueryStats) -> Value {
    json!({
        "blocks_total": s.blocks_total, "blocks_visited": s.blocks_visited,
        "blocks_decoded": s.blocks_decoded, "blocks_skipped_time": s.blocks_skipped_time,
        "blocks_skipped_value": s.blocks_skipped_value, "blocks_skipped_limit": s.blocks_skipped_limit,
        "fast_blocks": s.fast_blocks, "points_decoded": s.points_decoded,
        "pending_points": s.pending_points, "bytes_decoded": s.bytes_decoded,
    })
}
fn del_json(r: DeleteResult) -> Value {
    json!({"points_deleted": r.points_deleted, "blocks_dropped": r.blocks_dropped, "blocks_rewritten": r.blocks_rewritten})
}
fn pts_json(pts: &[Point]) -> Vec<Value> {
    pts.iter()
        .map(|p| json!({"ts": p.ts, "value": p.value}))
        .collect()
}

async fn write(
    State(st): State<AppState>,
    Body(r): Body<WriteReq>,
) -> Result<Json<Value>, ApiError> {
    check_ref(&r.series)?;
    if r.points.is_empty()
        || r.points.len() > MAX_BATCH
        || r.points.iter().any(|p| !p.value.is_finite())
    {
        return Err(ApiError::bad("invalid points batch"));
    }
    st.run(move |s| {
        let names = s.db.series_names();
        if !names.contains(&r.series.as_str()) {
            check_new(&r.series)?;
            if names.len() >= MAX_SERIES {
                return Err(ApiError::bad("series limit reached"));
            }
        }
        if fs::metadata(&s.wal_path)?.len() >= CHECKPOINT_WAL {
            s.db.checkpoint()?;
        }
        let pts: Vec<_> = r
            .points
            .into_iter()
            .map(|p| Point::new(p.ts, p.value))
            .collect();
        s.db.append(&r.series, &pts)?;
        Ok(json!({"written": pts.len()}))
    })
    .await
}

async fn query(
    State(st): State<AppState>,
    Body(r): Body<QueryReq>,
) -> Result<Json<Value>, ApiError> {
    let (from, to) = check_range(&r.series, r.from, r.to)?;
    let lim = r.limit.unwrap_or(1000);
    if lim == 0 || lim > MAX_QUERY {
        return Err(ApiError::bad("invalid limit"));
    }
    let pred = parse_filter(r.filter.as_ref())?;
    st.run(move |s| {
        let mut q = Query::new(&r.series, from, to).limit(lim + 1);
        q.predicate = pred;
        let mut res = s.db.query(&q)?;
        let trunc = res.points.len() > lim;
        res.points.truncate(lim);
        Ok(json!({"points": pts_json(&res.points), "truncated": trunc, "stats": stats_json(res.stats)}))
    }).await
}

async fn aggregate(
    State(st): State<AppState>,
    Body(r): Body<AggReq>,
) -> Result<Json<Value>, ApiError> {
    let (from, to) = check_range(&r.series, r.from, r.to)?;
    let agg = Agg::parse(&r.agg).ok_or_else(|| ApiError::bad("invalid agg"))?;
    let pred = parse_filter(r.filter.as_ref())?;
    st.run(move |s| {
        let res = s.db.aggregate(&r.series, from, to, agg, pred)?;
        Ok(json!({"value": res.value, "stats": stats_json(res.stats)}))
    })
    .await
}

async fn delete_range(
    State(st): State<AppState>,
    Body(r): Body<DeleteReq>,
) -> Result<Json<Value>, ApiError> {
    if r.from.is_none() && r.to.is_none() {
        return Err(ApiError::bad("from or to required"));
    }
    let (from, to) = check_range(&r.series, r.from, r.to)?;
    st.run(move |s| Ok(del_json(s.db.delete_range(&r.series, from, to)?)))
        .await
}

async fn delete_series(
    State(st): State<AppState>,
    Body(r): Body<SeriesReq>,
) -> Result<Json<Value>, ApiError> {
    check_ref(&r.series)?;
    st.run(move |s| {
        Ok(json!({"series_deleted": true, "points_deleted": s.db.delete_series(&r.series)?}))
    })
    .await
}

async fn retain(
    State(st): State<AppState>,
    Body(r): Body<RetainReq>,
) -> Result<Json<Value>, ApiError> {
    let cutoff = match (r.cutoff, r.now, r.window_ms) {
        (Some(c), None, None) => c,
        (None, Some(now), Some(w)) if w > 0 => now.saturating_sub(w),
        _ => return Err(ApiError::bad("use cutoff or now + positive window_ms")),
    };
    st.run(move |s| {
        let mut v = del_json(s.db.retain_since(cutoff)?);
        v["cutoff"] = json!(cutoff);
        Ok(v)
    })
    .await
}

async fn downsample(
    State(st): State<AppState>,
    Body(r): Body<DownsampleReq>,
) -> Result<Json<Value>, ApiError> {
    let (from, to) = check_range(&r.series, r.from, r.to)?;
    let lim = r.limit.unwrap_or(1000);
    let agg = check_bucket(r.interval_ms, &r.agg, lim)?;
    st.run(move |s| {
        let mut res = s.db.downsample_with_limit(&r.series, from, to, r.interval_ms, agg, lim + 1)?;
        let trunc = res.points.len() > lim;
        res.points.truncate(lim);
        let w = i128::from(r.interval_ms);
        let next_from = trunc.then(|| {
            res.points.last().and_then(|p| i64::try_from((i128::from(p.ts).div_euclid(w) + 1) * w).ok())
        }).flatten();
        Ok(json!({"points": pts_json(&res.points), "truncated": trunc, "next_from": next_from, "stats": stats_json(res.stats)}))
    }).await
}

async fn rollup(
    State(st): State<AppState>,
    Body(r): Body<RollupReq>,
) -> Result<Json<Value>, ApiError> {
    let (from, to) = check_range(&r.series, r.from, r.to)?;
    check_new(&r.target)?;
    let max_b = r.max_buckets.unwrap_or(MAX_QUERY);
    let agg = check_bucket(r.interval_ms, &r.agg, max_b)?;
    st.run(move |s| {
        let names = s.db.series_names();
        if r.series == r.target || names.contains(&r.target.as_str()) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "series_exists",
                "target exists".into(),
            ));
        }
        if names.len() >= MAX_SERIES {
            return Err(ApiError::bad("series limit reached"));
        }
        let n =
            s.db.rollup_with_limit(&r.series, &r.target, from..=to, r.interval_ms, agg, max_b)?;
        Ok(json!({"series": r.target, "written": n}))
    })
    .await
}

async fn series(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    st.run(|s| {
        let list: Vec<_> = s.db.summaries().into_iter().map(|x| {
            json!({"name": x.name, "points": x.points, "blocks": x.blocks, "stored_bytes": x.stored_bytes, "raw_bytes": x.raw_bytes})
        }).collect();
        Ok(json!({"series": list, "points": s.db.point_count(), "format_version": s.db.format_version()}))
    }).await
}

async fn checkpoint(State(st): State<AppState>, req: Request) -> Result<Json<Value>, ApiError> {
    let has_ct = req.headers().contains_key(header::CONTENT_TYPE);
    let bad_ct = || {
        ApiError(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "content_type",
            "use application/json".into(),
        )
    };
    if has_ct && !is_json(&req) {
        return Err(bad_ct());
    }
    let bytes = read_body(req).await?;
    if !bytes.is_empty() {
        if !has_ct {
            return Err(bad_ct());
        }
        let val: Value = serde_json::from_slice(&bytes)
            .map_err(|e| ApiError::bad(format!("invalid JSON: {e}")))?;
        if !matches!(val, Value::Object(ref m) if m.is_empty()) {
            return Err(ApiError::bad("checkpoint body must be {}"));
        }
    }
    st.run(|s| {
        s.db.checkpoint()?;
        Ok(json!({"checkpointed": true}))
    })
    .await
}

fn retention_env() -> Result<Option<(i64, Duration)>, String> {
    let win = env::var("SHRUNK_RETENTION_MS")
        .ok()
        .filter(|v| !v.is_empty());
    let cad = env::var("SHRUNK_RETENTION_INTERVAL_MS")
        .ok()
        .filter(|v| !v.is_empty());
    let Some(win) = win else {
        return if cad.is_some() {
            Err("interval requires SHRUNK_RETENTION_MS".into())
        } else {
            Ok(None)
        };
    };
    let w: i64 = win
        .parse()
        .ok()
        .filter(|&n| n > 0)
        .ok_or("invalid SHRUNK_RETENTION_MS")?;
    let c: u64 = cad
        .as_deref()
        .unwrap_or("60000")
        .parse()
        .ok()
        .filter(|n| (1..=86_400_000).contains(n))
        .ok_or("invalid SHRUNK_RETENTION_INTERVAL_MS")?;
    Ok(Some((w, Duration::from_millis(c))))
}

fn sweep(db: &mut Db, win_ms: i64) -> Result<(), ApiError> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .ok_or_else(|| ApiError::internal("clock out of range"))?;
    let n = db.retain_since(now.saturating_sub(win_ms))?.points_deleted;
    if n > 0 {
        eprintln!("retention removed {n} expired points");
    }
    Ok(())
}

fn read_token() -> Result<Vec<u8>, String> {
    let tok = match (
        env::var("SHRUNK_TOKEN").ok(),
        env::var_os("SHRUNK_TOKEN_FILE"),
    ) {
        (Some(_), Some(_)) => {
            return Err("set only one of SHRUNK_TOKEN and SHRUNK_TOKEN_FILE".into())
        }
        (Some(t), None) => t,
        (None, Some(p)) => fs::read_to_string(p)
            .map_err(|e| e.to_string())?
            .trim_end_matches(['\r', '\n'])
            .into(),
        (None, None) => return Err("set SHRUNK_TOKEN or SHRUNK_TOKEN_FILE".into()),
    };
    if !(32..=4096).contains(&tok.len()) || !tok.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("token must be 32..=4096 printable ASCII chars".into());
    }
    Ok(tok.into_bytes())
}

fn healthcheck(mut addr: SocketAddr) -> Result<(), Box<dyn std::error::Error>> {
    if addr.ip().is_unspecified() {
        addr.set_ip(if addr.is_ipv4() {
            Ipv4Addr::LOCALHOST.into()
        } else {
            Ipv6Addr::LOCALHOST.into()
        });
    }
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    s.set_write_timeout(Some(Duration::from_secs(2)))?;
    s.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
    let mut buf = [0; 12];
    s.read_exact(&mut buf)?;
    if &buf != b"HTTP/1.1 200" {
        return Err("health check failed".into());
    }
    Ok(())
}

#[tokio::main(worker_threads = 2)]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("shrunk-server: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let listen: SocketAddr = env::var("SHRUNK_LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:8080".into())
        .parse()?;
    match env::args().nth(1).as_deref() {
        Some("healthcheck") => return healthcheck(listen),
        Some(_) => return Err("usage: shrunk-server [healthcheck]".into()),
        None => {}
    }
    let (token, cfg, policy) = (read_token()?, Config::from_env()?, retention_env()?);
    let dir = PathBuf::from(env::var_os("SHRUNK_DATA_DIR").unwrap_or_else(|| "data".into()));
    fs::create_dir_all(&dir)?;
    let listener = tokio::net::TcpListener::bind(listen).await?;
    let mut db = Db::open_rw(&dir.join("shrunk.db"))?;
    if let Some((w, _)) = policy {
        sweep(&mut db, w).map_err(|e| e.2)?;
    }
    let exec = Executor::new(
        Store {
            db,
            wal_path: dir.join("shrunk.db.wal"),
        },
        cfg,
    );
    let st = AppState {
        exec,
        token: token.into(),
        reqs: Arc::new(Semaphore::new(16)),
    };
    let router = Router::new()
        .route("/v1/write", post(write))
        .route("/v1/query", post(query))
        .route("/v1/select", post(select::select))
        .route("/v1/aggregate", post(aggregate))
        .route("/v1/delete", post(delete_range))
        .route("/v1/delete-series", post(delete_series))
        .route("/v1/retain", post(retain))
        .route("/v1/downsample", post(downsample))
        .route("/v1/rollup", post(rollup))
        .route("/v1/series", get(series))
        .route(
            "/v1/status",
            get(|State(s): State<AppState>| async move { Json(s.exec.status()) }),
        )
        .route("/v1/checkpoint", post(checkpoint))
        .route_layer(middleware::from_fn_with_state(st.clone(), authorize))
        .route("/healthz", get(|| async { Json(json!({"status": "ok"})) }))
        .fallback(|| async {
            ApiError(
                StatusCode::NOT_FOUND,
                "not_found",
                "unknown endpoint".into(),
            )
        })
        .with_state(st.clone());

    let ret = policy.map(|(w, cad)| {
        let (stop, mut rx) = watch::channel(false);
        let ex = st.exec.clone();
        let task = tokio::spawn(async move {
            let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + cad, cad);
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = rx.changed() => break,
                    _ = ticks.tick() => {
                        let sw = ex.maintenance(move |s| { sweep(&mut s.db, w)?; Ok(Value::Null) });
                        tokio::select! {
                            biased;
                            _ = rx.changed() => break,
                            r = sw => if let Err(e) = r { eprintln!("retention failed: {}", e.2); }
                        }
                    }
                }
            }
        });
        (stop, task)
    });

    eprintln!("shrunk-server listening on {}", listener.local_addr()?);
    let stop_ret = ret.as_ref().map(|(s, _)| s.clone());
    let shut_ex = st.exec.clone();
    serve_limited(
        listener,
        cfg.max_connections,
        st.exec.metrics(),
        router,
        async move {
            #[cfg(unix)]
            {
                let mut term =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                        .expect("SIGTERM");
                tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
            }
            #[cfg(not(unix))]
            tokio::signal::ctrl_c().await.expect("Ctrl-C");
            shut_ex.close();
            if let Some(s) = stop_ret {
                let _ = s.send(true);
            }
        },
    )
    .await;

    if let Some((s, t)) = ret {
        let _ = s.send(true);
        t.await?;
    }
    st.exec.finish().await.map_err(|e| e.2)?;
    Ok(())
}
