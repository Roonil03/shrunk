//! Single-owner FIFO store executor and connection-limited HTTP/1.1 listener.

use std::env;
use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::{watch, Mutex, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio::time::{sleep, sleep_until, timeout, Instant as TokioInstant};

use crate::{ApiError, Store};

const R: Ordering = Ordering::Relaxed;

struct Defer<F: FnOnce()>(Option<F>);
impl<F: FnOnce()> Drop for Defer<F> {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f();
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Config {
    pub max_inflight: usize,
    pub queue_timeout: Duration,
    pub max_connections: usize,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let max_inflight = env_pos("SHRUNK_MAX_INFLIGHT_OPERATIONS", 8)?;
        let max_connections = env_pos("SHRUNK_MAX_CONNECTIONS", 16)?;
        if max_connections > Semaphore::MAX_PERMITS {
            return Err("SHRUNK_MAX_CONNECTIONS too large".into());
        }
        let ms = env_pos("SHRUNK_QUEUE_TIMEOUT_MS", 1000)?;
        let queue_timeout =
            Duration::from_millis(u64::try_from(ms).map_err(|_| "timeout too large")?);
        if Instant::now().checked_add(queue_timeout).is_none() {
            return Err("SHRUNK_QUEUE_TIMEOUT_MS too large".into());
        }
        Ok(Self {
            max_inflight,
            queue_timeout,
            max_connections,
        })
    }
}

fn env_pos(name: &str, default: usize) -> Result<usize, String> {
    match env::var(name) {
        Ok(v) => v
            .parse()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| format!("{name} must be > 0")),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(e) => Err(format!("{name}: {e}")),
    }
}

#[derive(Default)]
pub(super) struct Metrics {
    pub active_connections: AtomicUsize,
    pub connection_rejections: AtomicU64,
    pub http_rejections: AtomicU64,
    queued: AtomicUsize,
    running: AtomicUsize,
    admission_rejections: AtomicU64,
    queue_expiries: AtomicU64,
    completed: AtomicU64,
    last_queue_us: AtomicU64,
    last_op_us: AtomicU64,
}

#[derive(Clone)]
pub(super) struct Executor {
    store: Arc<Mutex<Store>>,
    inflight: Arc<Semaphore>,
    closed: Arc<AtomicBool>,
    metrics: Arc<Metrics>,
    config: Config,
}

impl Executor {
    pub fn new(store: Store, config: Config) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
            inflight: Arc::new(Semaphore::new(config.max_inflight)),
            closed: Arc::new(AtomicBool::new(false)),
            metrics: Arc::new(Metrics::default()),
            config,
        }
    }

    pub fn metrics(&self) -> Arc<Metrics> {
        self.metrics.clone()
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    pub async fn finish(&self) -> Result<(), ApiError> {
        self.close();
        let guard = self.store.clone().lock_owned().await;
        tokio::task::spawn_blocking(move || {
            let mut s = guard;
            s.db.checkpoint().map_err(ApiError::from)
        })
        .await
        .map_err(|_| ApiError::internal("checkpoint worker failed"))?
    }

    pub fn status(&self) -> Value {
        let (m, c) = (&self.metrics, self.config);
        json!({
            "active_connections": m.active_connections.load(R),
            "max_connections": c.max_connections,
            "queued_operations": m.queued.load(R),
            "running_operations": m.running.load(R),
            "admission_target": c.max_inflight,
            "max_inflight_operations": c.max_inflight,
            "queue_timeout_ms": c.queue_timeout.as_millis(),
            "connection_rejections": m.connection_rejections.load(R),
            "http_rejections": m.http_rejections.load(R),
            "admission_rejections": m.admission_rejections.load(R),
            "queue_expiries": m.queue_expiries.load(R),
            "completed_operations": m.completed.load(R),
            "last_queue_us": m.last_queue_us.load(R),
            "last_operation_us": m.last_op_us.load(R),
        })
    }

    pub async fn run<F>(&self, op: F) -> Result<Value, ApiError>
    where
        F: FnOnce(&mut Store) -> Result<Value, ApiError> + Send + 'static,
    {
        if self.closed.load(Ordering::Acquire) {
            self.metrics.admission_rejections.fetch_add(1, R);
            return Err(ApiError::busy());
        }
        let Ok(_permit) = self.inflight.clone().try_acquire_owned() else {
            self.metrics.admission_rejections.fetch_add(1, R);
            return Err(ApiError::busy());
        };
        let submitted = Instant::now();
        self.metrics.queued.fetch_add(1, R);
        let m_drop = self.metrics.clone();
        let mut q_guard = Defer(Some(move || {
            m_drop.queued.fetch_sub(1, R);
        }));
        let Ok(guard) = timeout(self.config.queue_timeout, self.store.clone().lock_owned()).await
        else {
            self.metrics.queue_expiries.fetch_add(1, R);
            return Err(ApiError::busy());
        };
        drop(q_guard.0.take());
        self.metrics.queued.fetch_sub(1, R);
        self.exec_locked(guard, submitted, op).await
    }

    pub async fn maintenance<F>(&self, op: F) -> Result<Value, ApiError>
    where
        F: FnOnce(&mut Store) -> Result<Value, ApiError> + Send + 'static,
    {
        if self.closed.load(Ordering::Acquire) {
            return Err(ApiError::busy());
        }
        let guard = self.store.clone().lock_owned().await;
        self.exec_locked(guard, Instant::now(), op).await
    }

    async fn exec_locked<F>(
        &self,
        mut guard: tokio::sync::OwnedMutexGuard<Store>,
        submitted: Instant,
        op: F,
    ) -> Result<Value, ApiError>
    where
        F: FnOnce(&mut Store) -> Result<Value, ApiError> + Send + 'static,
    {
        let m = self.metrics.clone();
        tokio::task::spawn_blocking(move || {
            let start = Instant::now();
            m.last_queue_us
                .store(start.duration_since(submitted).as_micros() as u64, R);
            m.running.store(1, R);
            let res = op(&mut guard);
            m.last_op_us.store(start.elapsed().as_micros() as u64, R);
            m.completed.fetch_add(1, R);
            m.running.store(0, R);
            res
        })
        .await
        .map_err(|_| ApiError::internal("database worker failed"))?
    }
}

pub(super) async fn serve_limited(
    listener: TcpListener,
    max_conns: usize,
    metrics: Arc<Metrics>,
    router: Router,
    shutdown: impl Future<Output = ()>,
) {
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(10));
    let permits = Arc::new(Semaphore::new(max_conns));
    let svc = TowerToHyperService::new(router.with_state(()));
    let (stop, stopped) = watch::channel(());
    let (mut conns, mut shutdown) = (JoinSet::new(), pin!(shutdown));
    loop {
        tokio::select! {
            biased;
            _ = &mut shutdown => break,
            _ = conns.join_next(), if !conns.is_empty() => {},
            acc = listener.accept() => match acc {
                Ok((stream, _)) => {
                    let Ok(p): Result<OwnedSemaphorePermit, _> = permits.clone().try_acquire_owned() else {
                        metrics.connection_rejections.fetch_add(1, R);
                        continue;
                    };
                    metrics.active_connections.fetch_add(1, R);
                    let m = metrics.clone();
                    let conn = http.serve_connection(TokioIo::new(stream), svc.clone());
                    let mut stopped = stopped.clone();
                    conns.spawn(async move {
                        let _drop = Defer(Some(move || {
                            drop(p);
                            m.active_connections.fetch_sub(1, R);
                        }));
                        let (mut conn, mut draining) = (pin!(conn), false);
                        let mut exp = pin!(sleep_until(TokioInstant::now() + Duration::from_secs(60)));
                        loop {
                            tokio::select! {
                                biased;
                                _ = &mut exp => break,
                                _ = stopped.changed(), if !draining => {
                                    draining = true;
                                    conn.as_mut().graceful_shutdown();
                                }
                                _ = &mut conn => break,
                            }
                        }
                    });
                }
                Err(e) => {
                    eprintln!("accept failed: {e}");
                    sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }
    drop((listener, stop));
    while conns.join_next().await.is_some() {}
}
