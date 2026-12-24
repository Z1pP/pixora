//! Attached AppHost RPC endpoint (loopback-only JSON-lines TCP).
//!
//! `pixora-mcp --attach <instance>` connects here to forward Application API
//! calls to the running Desktop's in-process `PixoraApp`. This keeps attached
//! MCP clients on the same document state, leases, events and AI Activity as
//! the Desktop UI while remaining stateless across MCP process restarts.
//!
//! Security:
//! * loopback bind only (`127.0.0.1`);
//! * discovery is written atomically into a per-user private directory with
//!   owner-only permissions (Unix `0700`/`0600`, Windows protected owner-only
//!   DACL) and symlink/reparse-point checks;
//! * one capability token per profile (`viewer`, `editor`, `exporter`,
//!   `admin`); the token is authoritative for scopes and identity, clients may
//!   only narrow their scope set and can never claim `lease:revoke`;
//! * tokens are compared in constant time and redacted from `Debug`, logs and
//!   UI snapshots; token authentication runs on the reader thread before a
//!   request can occupy worker/queue capacity;
//! * bounded lines, connection/in-flight limits, bounded worker pool, queue
//!   deadlines, idle/write timeouts, retryable `SERVER_BUSY`/`REQUEST_TIMEOUT`
//!   and oversized-response fallback;
//! * graceful shutdown closes active peers, drops queued jobs and joins all
//!   connection/worker/timer threads before removing the discovery file.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pixora_app::{
    is_two_phase_operation, scope, AuditEvent, CallOptions, ContextId, JsonValue, OriginMeta, Principal,
    PrincipalKind, TransactionId,
};
use pixora_platform::{ensure_private_dir, remove_private_file, write_private_file_atomic};

use crate::controller::DesktopApp;
use crate::web::{constant_time_eq, WebServer};

/// Discovery protocol identifier (must match `pixora-mcp::attached::ATTACH_PROTOCOL`).
pub const ATTACH_PROTOCOL: &str = "pixora-attach/1";
/// Environment override for the discovery directory (tests/isolated hosts).
pub const INSTANCE_DIR_ENV: &str = "PIXORA_DESKTOP_INSTANCE_DIR";
/// Maximum accepted request line (16 MiB).
pub const MAX_REQUEST_LINE_BYTES: usize = 16 * 1024 * 1024;
/// Capability profiles published for attached MCP clients.
pub const ATTACHED_PROFILES: [&str; 4] = ["viewer", "editor", "exporter", "admin"];
/// Default maximum simultaneously active attached RPC connections.
pub const DEFAULT_MAX_CONNECTIONS: usize = 32;
/// Default number of worker threads executing attached RPC requests.
pub const DEFAULT_WORKER_THREADS: usize = 8;
/// Default maximum in-flight requests globally (queued + executing).
pub const DEFAULT_MAX_IN_FLIGHT_REQUESTS: usize = 64;
/// Default maximum in-flight requests per connection.
pub const DEFAULT_MAX_IN_FLIGHT_PER_CONNECTION: usize = 8;
/// Default idle read timeout for an attached RPC connection.
pub const DEFAULT_IDLE_TIMEOUT_MS: u64 = 60_000;
/// Default write timeout for attached RPC responses.
pub const DEFAULT_WRITE_TIMEOUT_MS: u64 = 10_000;
/// Default maximum queue wait for requests without an explicit `timeout_ms`.
pub const DEFAULT_MAX_QUEUE_WAIT_MS: u64 = 30_000;
/// Default maximum serialized response line (64 MiB, matching the MCP client).
pub const DEFAULT_MAX_RESPONSE_LINE_BYTES: usize = 64 * 1024 * 1024;
/// Default shared request budget across all attached clients per window.
pub const DEFAULT_RATE_LIMIT_REQUESTS: usize = 600;
/// Default shared rate-limit window for attached clients.
pub const DEFAULT_RATE_LIMIT_WINDOW_MS: u64 = 10_000;
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(20);
const READ_POLL_INTERVAL: Duration = Duration::from_millis(50);
const BUSY_RETRY_AFTER_MS: u64 = 25;
const MIN_RESPONSE_LINE_BYTES: usize = 512;
const MAX_EXPLICIT_QUEUE_WAIT_MS: u64 = 300_000;

/// Tunable limits/backpressure configuration for the attached AppHost RPC.
#[derive(Clone, Debug)]
pub struct AttachedHostConfig {
    /// Maximum simultaneously active connections.
    pub max_connections: usize,
    /// Worker threads executing requests.
    pub worker_threads: usize,
    /// Maximum in-flight requests globally (queued + executing).
    pub max_in_flight_requests: usize,
    /// Maximum in-flight requests per connection.
    pub max_in_flight_per_connection: usize,
    /// Idle read timeout for connections (closes idle peers).
    pub idle_timeout: Duration,
    /// Write timeout for responses (slow readers).
    pub write_timeout: Duration,
    /// Default maximum time a request may wait in the queue.
    pub max_queue_wait: Duration,
    /// Maximum serialized response line size.
    pub max_response_line_bytes: usize,
    /// Shared authenticated request budget across all connections per window.
    pub rate_limit_requests: usize,
    /// Shared rate-limit window duration.
    pub rate_limit_window: Duration,
}

impl Default for AttachedHostConfig {
    fn default() -> Self {
        Self {
            max_connections: DEFAULT_MAX_CONNECTIONS,
            worker_threads: DEFAULT_WORKER_THREADS,
            max_in_flight_requests: DEFAULT_MAX_IN_FLIGHT_REQUESTS,
            max_in_flight_per_connection: DEFAULT_MAX_IN_FLIGHT_PER_CONNECTION,
            idle_timeout: Duration::from_millis(DEFAULT_IDLE_TIMEOUT_MS),
            write_timeout: Duration::from_millis(DEFAULT_WRITE_TIMEOUT_MS),
            max_queue_wait: Duration::from_millis(DEFAULT_MAX_QUEUE_WAIT_MS),
            max_response_line_bytes: DEFAULT_MAX_RESPONSE_LINE_BYTES,
            rate_limit_requests: DEFAULT_RATE_LIMIT_REQUESTS,
            rate_limit_window: Duration::from_millis(DEFAULT_RATE_LIMIT_WINDOW_MS),
        }
    }
}

impl AttachedHostConfig {
    fn normalized(mut self) -> Self {
        self.max_connections = self.max_connections.max(1);
        self.worker_threads = self.worker_threads.clamp(1, 64);
        self.max_in_flight_requests = self.max_in_flight_requests.max(1);
        self.max_in_flight_per_connection = self
            .max_in_flight_per_connection
            .clamp(1, self.max_in_flight_requests);
        self.idle_timeout = self.idle_timeout.max(Duration::from_millis(1));
        self.write_timeout = self.write_timeout.max(Duration::from_millis(1));
        self.max_queue_wait = self.max_queue_wait.max(Duration::from_millis(1));
        self.max_response_line_bytes = self.max_response_line_bytes.max(MIN_RESPONSE_LINE_BYTES);
        self.rate_limit_requests = self.rate_limit_requests.max(1);
        self.rate_limit_window = self.rate_limit_window.max(Duration::from_millis(1));
        self
    }
}

/// Public metadata of a published attached AppHost endpoint.
#[derive(Clone)]
pub struct AttachedInfo {
    /// Instance id used as `pixora-mcp --attach <instance_id>`.
    pub instance_id: String,
    /// Loopback endpoint (`127.0.0.1:<port>`).
    pub endpoint: String,
    /// Default editor capability token (also written to the discovery file; never logged).
    pub token: String,
    /// Capability tokens per profile (`viewer`, `editor`, `exporter`, `admin`).
    pub profile_tokens: BTreeMap<String, String>,
    /// Discovery file path.
    pub discovery_path: PathBuf,
}

impl std::fmt::Debug for AttachedInfo {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AttachedInfo")
            .field("instance_id", &self.instance_id)
            .field("endpoint", &self.endpoint)
            .field("token", &"<redacted>")
            .field("profile_tokens", &"<redacted>")
            .field("discovery_path", &self.discovery_path)
            .finish()
    }
}

impl AttachedInfo {
    /// Safe UI/snapshot view (never includes tokens).
    pub fn to_ui_json(&self) -> JsonValue {
        JsonValue::object([
            ("enabled", true.into()),
            ("protocol", ATTACH_PROTOCOL.into()),
            ("instance_id", self.instance_id.clone().into()),
            ("endpoint", self.endpoint.clone().into()),
            (
                "attach_command",
                format!("pixora-mcp --attach {}", self.instance_id).into(),
            ),
        ])
    }
}

#[derive(Clone, Debug)]
struct AttachedCapability {
    profile: &'static str,
    scopes: BTreeSet<String>,
}

impl AttachedCapability {
    fn for_profile(profile: &'static str) -> Self {
        let names: &[&str] = match profile {
            "viewer" => &[scope::DOCUMENTS_READ],
            "editor" | "admin" => &[
                scope::DOCUMENTS_READ,
                scope::DOCUMENTS_CREATE,
                scope::DOCUMENTS_WRITE,
                scope::EXPORT,
            ],
            "exporter" => &[scope::DOCUMENTS_READ, scope::EXPORT],
            _ => &[scope::DOCUMENTS_READ],
        };
        Self {
            profile,
            scopes: names.iter().map(|name| (*name).to_string()).collect(),
        }
    }
}

fn capability_principal(capability: &AttachedCapability) -> Principal {
    Principal {
        id: format!("mcp_{}", capability.profile),
        kind: PrincipalKind::Mcp,
        display_name: Some(format!("pixora-mcp (attached profile: {})", capability.profile)),
        scopes: capability.scopes.clone(),
    }
}

/// Discovery directory: env override or the OS temp dir.
pub fn default_instance_dir() -> PathBuf {
    std::env::var_os(INSTANCE_DIR_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("pixora-desktop").join("instances"))
}

fn system_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Running attached AppHost endpoint (accept loop, worker pool, discovery cleanup).
pub struct AttachedHost {
    info: AttachedInfo,
    runtime: Arc<HostRuntime>,
    accept_thread: Option<JoinHandle<()>>,
}

impl AttachedHost {
    /// Published metadata.
    pub fn info(&self) -> &AttachedInfo {
        &self.info
    }
}

impl Drop for AttachedHost {
    fn drop(&mut self) {
        self.runtime.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        // Unblock readers/writers first, then stop workers and drain queued jobs.
        self.runtime.registry.shutdown_all();
        self.runtime.pool.shutdown();
        let handles: Vec<JoinHandle<()>> = {
            let mut guard = self
                .runtime
                .connection_handles
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            std::mem::take(&mut *guard)
        };
        for handle in handles {
            let _ = handle.join();
        }
        let _ = remove_private_file(&self.info.discovery_path);
    }
}

struct HostRuntime {
    capabilities: Arc<BTreeMap<String, AttachedCapability>>,
    registry: Arc<ConnectionRegistry>,
    pool: Arc<WorkerPool>,
    rate_limiter: RateLimiter,
    config: Arc<AttachedHostConfig>,
    stop: Arc<AtomicBool>,
    connection_handles: Mutex<Vec<JoinHandle<()>>>,
}

/// Shared fixed-window request limiter across all attached client connections.
struct RateLimiter {
    state: Mutex<RateWindow>,
}

struct RateWindow {
    started: Instant,
    used: usize,
}

impl RateLimiter {
    fn new() -> Self {
        Self {
            state: Mutex::new(RateWindow {
                started: Instant::now(),
                used: 0,
            }),
        }
    }

    /// Consumes one unit from the shared window, or returns the remaining
    /// window time in milliseconds (at least 1) when the budget is exhausted.
    fn try_acquire(&self, limit: usize, window: Duration) -> Result<(), u64> {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = Instant::now();
        let elapsed = now.duration_since(state.started);
        if elapsed >= window {
            state.started = now;
            state.used = 0;
        }
        if state.used >= limit {
            let elapsed = now.duration_since(state.started);
            let remaining = window.saturating_sub(elapsed).as_millis().max(1);
            return Err(remaining.min(i64::MAX as u128) as u64);
        }
        state.used += 1;
        Ok(())
    }
}

struct ConnectionTable {
    active: BTreeMap<u64, TcpStream>,
    next_id: u64,
}

struct ConnectionRegistry {
    max_connections: usize,
    table: Mutex<ConnectionTable>,
}

impl ConnectionRegistry {
    fn new(max_connections: usize) -> Self {
        Self {
            max_connections,
            table: Mutex::new(ConnectionTable {
                active: BTreeMap::new(),
                next_id: 1,
            }),
        }
    }

    fn register(self: &Arc<Self>, stream: &TcpStream) -> Option<ConnectionLease> {
        let shutdown_stream = stream.try_clone().ok()?;
        let mut table = self.table.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if table.active.len() >= self.max_connections {
            return None;
        }
        let id = table.next_id;
        table.next_id = table.next_id.wrapping_add(1);
        table.active.insert(id, shutdown_stream);
        Some(ConnectionLease {
            registry: Arc::clone(self),
            id,
        })
    }

    fn shutdown_all(&self) {
        let table = self.table.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        for stream in table.active.values() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

struct ConnectionLease {
    registry: Arc<ConnectionRegistry>,
    id: u64,
}

impl Drop for ConnectionLease {
    fn drop(&mut self) {
        if let Ok(mut table) = self.registry.table.lock() {
            table.active.remove(&self.id);
        }
    }
}

struct InFlightGuard {
    global: Arc<AtomicUsize>,
    connection: Arc<AtomicUsize>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.global.fetch_sub(1, Ordering::AcqRel);
        self.connection.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_in_flight(
    global: &Arc<AtomicUsize>,
    connection: &Arc<AtomicUsize>,
    max_global: usize,
    max_connection: usize,
) -> Option<InFlightGuard> {
    let acquire = |counter: &AtomicUsize, limit: usize| {
        let mut current = counter.load(Ordering::Acquire);
        loop {
            if current >= limit {
                return false;
            }
            match counter.compare_exchange_weak(current, current + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
    };
    if !acquire(connection, max_connection) {
        return None;
    }
    if !acquire(global, max_global) {
        connection.fetch_sub(1, Ordering::AcqRel);
        return None;
    }
    Some(InFlightGuard {
        global: Arc::clone(global),
        connection: Arc::clone(connection),
    })
}

struct Job {
    id: JsonValue,
    capability: AttachedCapability,
    request: JsonValue,
    writer: Arc<Mutex<TcpStream>>,
    deadline: Instant,
    _permit: InFlightGuard,
}

struct QueueState {
    jobs: VecDeque<Job>,
    closed: bool,
}

struct WorkerPool {
    state: Mutex<QueueState>,
    wakeup: Condvar,
    workers: Mutex<Vec<JoinHandle<()>>>,
    monitor: Mutex<Option<JoinHandle<()>>>,
    global_in_flight: Arc<AtomicUsize>,
    max_response_line_bytes: usize,
    closed: AtomicBool,
}

impl WorkerPool {
    fn start(desktop: Arc<Mutex<DesktopApp>>, config: &AttachedHostConfig) -> std::io::Result<Arc<Self>> {
        let pool = Arc::new(Self {
            state: Mutex::new(QueueState {
                jobs: VecDeque::new(),
                closed: false,
            }),
            wakeup: Condvar::new(),
            workers: Mutex::new(Vec::new()),
            monitor: Mutex::new(None),
            global_in_flight: Arc::new(AtomicUsize::new(0)),
            max_response_line_bytes: config.max_response_line_bytes,
            closed: AtomicBool::new(false),
        });
        let mut workers: Vec<JoinHandle<()>> = Vec::with_capacity(config.worker_threads);
        for index in 0..config.worker_threads {
            let pool_for_worker = Arc::clone(&pool);
            let desktop_for_worker = Arc::clone(&desktop);
            let handle = match thread::Builder::new()
                .name(format!("pixora-attach-worker-{index}"))
                .spawn(move || worker_loop(&pool_for_worker, &desktop_for_worker))
            {
                Ok(handle) => handle,
                Err(error) => {
                    pool.close();
                    for handle in workers {
                        let _ = handle.join();
                    }
                    return Err(error);
                }
            };
            workers.push(handle);
        }
        let pool_for_monitor = Arc::clone(&pool);
        let monitor = thread::Builder::new()
            .name("pixora-attach-timer".into())
            .spawn(move || monitor_loop(&pool_for_monitor));
        let monitor = match monitor {
            Ok(handle) => handle,
            Err(error) => {
                pool.close();
                for handle in workers {
                    let _ = handle.join();
                }
                return Err(error);
            }
        };
        *pool
            .workers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = workers;
        *pool
            .monitor
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(monitor);
        Ok(pool)
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn submit(&self, job: Job) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.closed {
            return false;
        }
        state.jobs.push_back(job);
        self.wakeup.notify_all();
        true
    }

    fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.closed = true;
        // Queued jobs are dropped on shutdown, releasing in-flight permits and
        // dropping their writers.
        state.jobs.clear();
        self.wakeup.notify_all();
    }

    fn shutdown(&self) {
        self.close();
        let workers: Vec<JoinHandle<()>> = {
            let mut guard = self
                .workers
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            std::mem::take(&mut *guard)
        };
        for handle in workers {
            let _ = handle.join();
        }
        let monitor = self
            .monitor
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(handle) = monitor {
            let _ = handle.join();
        }
    }
}

fn worker_loop(pool: &Arc<WorkerPool>, desktop: &Arc<Mutex<DesktopApp>>) {
    loop {
        let job = {
            let mut state = pool.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            loop {
                if let Some(job) = state.jobs.pop_front() {
                    break Some(job);
                }
                if state.closed {
                    break None;
                }
                state = pool
                    .wakeup
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };
        let Some(job) = job else {
            return;
        };
        process_job(desktop, job, pool.max_response_line_bytes);
    }
}

fn queue_timeout_response(id: JsonValue) -> JsonValue {
    transport_error_json(
        id,
        "REQUEST_TIMEOUT",
        "Attached request exceeded its queue wait deadline before execution",
        true,
        Some(BUSY_RETRY_AFTER_MS),
        false,
    )
}

fn monitor_loop(pool: &Arc<WorkerPool>) {
    loop {
        let expired: Vec<Job> = {
            let mut state = pool.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            loop {
                if state.closed {
                    return;
                }
                let now = Instant::now();
                let mut expired = Vec::new();
                let mut retained = VecDeque::with_capacity(state.jobs.len());
                while let Some(job) = state.jobs.pop_front() {
                    if job.deadline <= now {
                        expired.push(job);
                    } else {
                        retained.push_back(job);
                    }
                }
                state.jobs = retained;
                if !expired.is_empty() {
                    break expired;
                }
                match state.jobs.iter().map(|job| job.deadline).min() {
                    Some(deadline) => {
                        let wait = deadline.saturating_duration_since(Instant::now());
                        if !wait.is_zero() {
                            let (guard, _) = pool
                                .wakeup
                                .wait_timeout(state, wait)
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            state = guard;
                        }
                    }
                    None => {
                        state = pool
                            .wakeup
                            .wait(state)
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                    }
                }
            }
        };
        for job in expired {
            let response = queue_timeout_response(job.id.clone());
            let _ = write_transport_response(&job.writer, &response, pool.max_response_line_bytes);
        }
    }
}

fn process_job(desktop: &Mutex<DesktopApp>, job: Job, max_response_line_bytes: usize) {
    let (response, close) = if Instant::now() >= job.deadline {
        (queue_timeout_response(job.id.clone()), false)
    } else {
        handle_authorized_request(desktop, &job.capability, &job.request)
    };
    let _ = write_transport_response(&job.writer, &response, max_response_line_bytes);
    if close {
        if let Ok(stream) = job.writer.lock() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

fn queue_wait_for_request(request: &JsonValue, default_wait: Duration) -> Duration {
    let explicit = request
        .get("options")
        .and_then(|options| options.get("timeout_ms"))
        .and_then(JsonValue::as_i64);
    match explicit {
        Some(ms) if ms > 0 => Duration::from_millis((ms as u64).min(MAX_EXPLICIT_QUEUE_WAIT_MS)),
        _ => default_wait,
    }
}

/// Binds `127.0.0.1:0`, publishes the discovery file and starts the accept loop
/// with the default attached RPC limits.
pub fn start_attached_host(
    desktop: Arc<Mutex<DesktopApp>>,
    instance_dir: Option<PathBuf>,
) -> std::io::Result<AttachedHost> {
    start_attached_host_with_config(desktop, instance_dir, AttachedHostConfig::default())
}

/// Binds `127.0.0.1:0`, publishes the discovery file and starts the accept loop
/// with explicit concurrency/backpressure limits.
pub fn start_attached_host_with_config(
    desktop: Arc<Mutex<DesktopApp>>,
    instance_dir: Option<PathBuf>,
    config: AttachedHostConfig,
) -> std::io::Result<AttachedHost> {
    let config = Arc::new(config.normalized());
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))?;
    let addr = listener.local_addr()?;
    let _ = listener.set_nonblocking(true);
    let editor_token = WebServer::generate_token();
    let suffix: String = editor_token.chars().take(8).collect();
    let instance_id = format!("desktop-{}-{suffix}", std::process::id());
    let dir = instance_dir.unwrap_or_else(default_instance_dir);
    ensure_private_dir(&dir)?;
    let discovery_path = dir.join(format!("{instance_id}.json"));
    let mut profile_tokens = BTreeMap::new();
    let mut capabilities: BTreeMap<String, AttachedCapability> = BTreeMap::new();
    for profile in ATTACHED_PROFILES {
        let token = if profile == "editor" {
            editor_token.clone()
        } else {
            WebServer::generate_token()
        };
        profile_tokens.insert(profile.to_string(), token.clone());
        capabilities.insert(token, AttachedCapability::for_profile(profile));
    }
    let now = system_time_ms();
    let discovery = JsonValue::object([
        ("protocol", ATTACH_PROTOCOL.into()),
        ("instance_id", instance_id.clone().into()),
        ("app", "pixora-desktop".into()),
        ("version", env!("CARGO_PKG_VERSION").into()),
        ("pid", i64::from(std::process::id()).into()),
        ("addr", addr.to_string().into()),
        ("token", editor_token.clone().into()),
        (
            "tokens",
            JsonValue::object(
                profile_tokens
                    .iter()
                    .map(|(profile, token)| (profile.clone(), JsonValue::String(token.clone()))),
            ),
        ),
        ("created_at_ms", (now as i64).into()),
    ]);
    write_private_file_atomic(&discovery_path, discovery.to_json_string().as_bytes())?;
    let info = AttachedInfo {
        instance_id: instance_id.clone(),
        endpoint: addr.to_string(),
        token: editor_token,
        profile_tokens,
        discovery_path,
    };
    let pool = match WorkerPool::start(Arc::clone(&desktop), &config) {
        Ok(pool) => pool,
        Err(error) => {
            let _ = remove_private_file(&info.discovery_path);
            return Err(error);
        }
    };
    let registry = Arc::new(ConnectionRegistry::new(config.max_connections));
    if let Ok(mut guard) = desktop.lock() {
        guard.set_mcp_attach_info(Some(info.to_ui_json()));
    }
    let stop = Arc::new(AtomicBool::new(false));
    let runtime = Arc::new(HostRuntime {
        capabilities: Arc::new(capabilities),
        registry,
        pool,
        rate_limiter: RateLimiter::new(),
        config,
        stop: Arc::clone(&stop),
        connection_handles: Mutex::new(Vec::new()),
    });
    let runtime_thread = Arc::clone(&runtime);
    let thread = match thread::Builder::new()
        .name("pixora-attach-rpc".into())
        .spawn(move || accept_loop(listener, runtime_thread))
    {
        Ok(handle) => handle,
        Err(error) => {
            runtime.pool.shutdown();
            let _ = remove_private_file(&info.discovery_path);
            return Err(error);
        }
    };
    Ok(AttachedHost {
        info,
        runtime,
        accept_thread: Some(thread),
    })
}

fn reap_finished_connections(handles: &Mutex<Vec<JoinHandle<()>>>) {
    if let Ok(mut handles) = handles.lock() {
        let mut index = 0;
        while index < handles.len() {
            if handles[index].is_finished() {
                let handle = handles.remove(index);
                let _ = handle.join();
            } else {
                index += 1;
            }
        }
    }
}

fn accept_loop(listener: TcpListener, runtime: Arc<HostRuntime>) {
    while !runtime.stop.load(Ordering::SeqCst) {
        reap_finished_connections(&runtime.connection_handles);
        match listener.accept() {
            Ok((stream, _peer)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_nodelay(true);
                let _ = stream.set_read_timeout(Some(runtime.config.idle_timeout));
                let _ = stream.set_write_timeout(Some(runtime.config.write_timeout));
                let runtime_conn = Arc::clone(&runtime);
                let spawned = thread::Builder::new()
                    .name("pixora-attach-conn".into())
                    .spawn(move || {
                        let _ = handle_connection(stream, runtime_conn);
                    });
                if let Ok(handle) = spawned {
                    let mut handles = runtime
                        .connection_handles
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    handles.push(handle);
                }
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_POLL_INTERVAL);
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

fn transport_ok(id: JsonValue, result: JsonValue, server_time_ms: u64) -> JsonValue {
    JsonValue::object([
        ("id", id),
        ("ok", true.into()),
        ("result", result),
        ("server_time_ms", (server_time_ms as i64).into()),
    ])
}

fn transport_error_json(
    id: JsonValue,
    code: &str,
    message: &str,
    retryable: bool,
    retry_after_ms: Option<u64>,
    close: bool,
) -> JsonValue {
    let mut error = JsonValue::object([
        ("code", code.to_string().into()),
        ("message", message.to_string().into()),
        ("retryable", retryable.into()),
    ]);
    if let Some(retry_after_ms) = retry_after_ms {
        error.insert("retry_after_ms", retry_after_ms.min(i64::MAX as u64) as i64);
    }
    let mut response = JsonValue::object([("id", id), ("ok", false.into()), ("error", error)]);
    if close {
        response.insert("close", true);
    }
    response
}

fn transport_error(id: JsonValue, code: &str, message: &str) -> JsonValue {
    transport_error_json(id, code, message, false, None, false)
}

fn write_transport_response(
    writer: &Mutex<TcpStream>,
    response: &JsonValue,
    max_bytes: usize,
) -> std::io::Result<()> {
    let mut line = response.to_json_string();
    if line.len() + 1 > max_bytes {
        let id = response.get("id").cloned().unwrap_or(JsonValue::Null);
        let fallback = transport_error_json(
            id,
            "RESPONSE_TOO_LARGE",
            "Attached response exceeds the maximum response line size",
            false,
            None,
            false,
        );
        line = fallback.to_json_string();
        if line.len() + 1 > max_bytes {
            let minimal = transport_error_json(
                JsonValue::Null,
                "RESPONSE_TOO_LARGE",
                "Attached response too large",
                false,
                None,
                true,
            );
            line = minimal.to_json_string();
        }
    }
    line.push('\n');
    let mut stream = writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    stream.write_all(line.as_bytes())?;
    stream.flush()
}

enum LineRead {
    Line(Vec<u8>),
    Closed,
    TooLong,
}

fn read_request_line(reader: &mut BufReader<TcpStream>, runtime: &HostRuntime) -> LineRead {
    let mut line: Vec<u8> = Vec::new();
    let mut idle_since = Instant::now();
    loop {
        if runtime.stop.load(Ordering::SeqCst) || runtime.pool.is_closed() {
            return LineRead::Closed;
        }
        let before = line.len();
        let remaining = (MAX_REQUEST_LINE_BYTES + 1).saturating_sub(line.len());
        let result = {
            let mut limited = (&mut *reader).take(remaining as u64);
            limited.read_until(b'\n', &mut line)
        };
        match result {
            Ok(0) => {
                if line.is_empty() {
                    return LineRead::Closed;
                }
                return if line.len() > MAX_REQUEST_LINE_BYTES {
                    LineRead::TooLong
                } else {
                    LineRead::Line(line)
                };
            }
            Ok(_) => {
                return if line.len() > MAX_REQUEST_LINE_BYTES {
                    LineRead::TooLong
                } else {
                    LineRead::Line(line)
                };
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {
                if line.len() > before {
                    idle_since = Instant::now();
                }
                if line.len() > MAX_REQUEST_LINE_BYTES {
                    return LineRead::TooLong;
                }
            }
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if line.len() > before {
                    idle_since = Instant::now();
                }
                if line.len() > MAX_REQUEST_LINE_BYTES {
                    return LineRead::TooLong;
                }
                if idle_since.elapsed() >= runtime.config.idle_timeout {
                    return LineRead::Closed;
                }
            }
            Err(_) => return LineRead::Closed,
        }
    }
}

fn handle_connection(stream: TcpStream, runtime: Arc<HostRuntime>) -> std::io::Result<()> {
    let read_timeout = runtime
        .config
        .idle_timeout
        .min(READ_POLL_INTERVAL)
        .max(Duration::from_millis(1));
    let _ = stream.set_read_timeout(Some(read_timeout));
    let _ = stream.set_write_timeout(Some(runtime.config.write_timeout));
    let _ = stream.set_nodelay(true);
    let writer = Arc::new(Mutex::new(stream.try_clone()?));
    let Some(_lease) = runtime.registry.register(&stream) else {
        let response = transport_error_json(
            JsonValue::Null,
            "SERVER_BUSY",
            "Attached AppHost connection limit reached",
            true,
            Some(BUSY_RETRY_AFTER_MS),
            true,
        );
        let _ = write_transport_response(&writer, &response, runtime.config.max_response_line_bytes);
        return Ok(());
    };
    let connection_in_flight = Arc::new(AtomicUsize::new(0));
    let mut reader = BufReader::new(stream);
    let max_line = runtime.config.max_response_line_bytes;
    loop {
        let line = match read_request_line(&mut reader, &runtime) {
            LineRead::Line(line) => line,
            LineRead::Closed => break,
            LineRead::TooLong => {
                let response = transport_error_json(
                    JsonValue::Null,
                    "LINE_TOO_LONG",
                    "Attached request exceeds the maximum line size",
                    false,
                    None,
                    true,
                );
                let _ = write_transport_response(&writer, &response, max_line);
                break;
            }
        };
        let text = match std::str::from_utf8(&line) {
            Ok(text) => text.trim(),
            Err(_) => {
                let response = transport_error_json(
                    JsonValue::Null,
                    "INVALID_REQUEST",
                    "Attached request must be UTF-8",
                    false,
                    None,
                    true,
                );
                let _ = write_transport_response(&writer, &response, max_line);
                break;
            }
        };
        let request = match JsonValue::parse(text) {
            Ok(value) if value.as_object().is_some() => value,
            _ => {
                let response = transport_error_json(
                    JsonValue::Null,
                    "INVALID_REQUEST",
                    "Attached request must be a JSON object",
                    false,
                    None,
                    true,
                );
                let _ = write_transport_response(&writer, &response, max_line);
                break;
            }
        };
        let id = request.get("id").cloned().unwrap_or(JsonValue::Null);
        let supplied = request.get("token").and_then(JsonValue::as_str).unwrap_or("");
        // Pre-auth the cheap token comparison on the reader thread so failed
        // auth never consumes worker/queue capacity.
        let Some(capability) = authorize_capability(&runtime.capabilities, supplied) else {
            let response = transport_error_json(
                id,
                "UNAUTHORIZED",
                "Attached AppHost token is required",
                false,
                None,
                true,
            );
            let _ = write_transport_response(&writer, &response, max_line);
            break;
        };
        let capability = capability.clone();
        if let Err(retry_after_ms) = runtime.rate_limiter.try_acquire(
            runtime.config.rate_limit_requests,
            runtime.config.rate_limit_window,
        ) {
            let response = transport_error_json(
                id,
                "RATE_LIMITED",
                "Attached AppHost request rate limit exceeded",
                true,
                Some(retry_after_ms),
                false,
            );
            let _ = write_transport_response(&writer, &response, max_line);
            continue;
        }
        let Some(permit) = try_acquire_in_flight(
            &runtime.pool.global_in_flight,
            &connection_in_flight,
            runtime.config.max_in_flight_requests,
            runtime.config.max_in_flight_per_connection,
        ) else {
            let response = transport_error_json(
                id,
                "SERVER_BUSY",
                "Attached AppHost is busy: in-flight request limit reached",
                true,
                Some(BUSY_RETRY_AFTER_MS),
                false,
            );
            let _ = write_transport_response(&writer, &response, max_line);
            continue;
        };
        let wait = queue_wait_for_request(&request, runtime.config.max_queue_wait);
        let deadline = Instant::now() + wait;
        let job = Job {
            id,
            capability,
            request,
            writer: Arc::clone(&writer),
            deadline,
            _permit: permit,
        };
        if !runtime.pool.submit(job) {
            break;
        }
    }
    Ok(())
}

fn authorize_capability<'a>(
    capabilities: &'a BTreeMap<String, AttachedCapability>,
    supplied: &str,
) -> Option<&'a AttachedCapability> {
    let mut matched: Option<&AttachedCapability> = None;
    for (token, capability) in capabilities {
        if constant_time_eq(supplied.as_bytes(), token.as_bytes()) {
            matched = Some(capability);
        }
    }
    matched
}

fn parse_principal(
    value: &JsonValue,
    capability: &AttachedCapability,
) -> Result<Principal, (&'static str, String)> {
    if value.as_object().is_none() {
        return Err(("INVALID_ARGUMENT", "options.principal must be an object".into()));
    }
    if let Some(raw_id) = value.get("id").filter(|value| !value.is_null()) {
        let Some(id) = raw_id.as_str().map(str::trim) else {
            return Err(("INVALID_ARGUMENT", "principal.id must be a string".into()));
        };
        if id.is_empty() || id.len() > 128 {
            return Err((
                "INVALID_ARGUMENT",
                "principal.id must be 1..=128 characters".into(),
            ));
        }
    }
    let kind = value.get("kind").and_then(JsonValue::as_str).unwrap_or("");
    if kind != "mcp" {
        return Err((
            "PERMISSION_DENIED",
            "Attached AppHost accepts MCP principals only".into(),
        ));
    }
    if let Some(raw_name) = value.get("display_name").filter(|value| !value.is_null()) {
        let Some(name) = raw_name.as_str() else {
            return Err((
                "INVALID_ARGUMENT",
                "principal.display_name must be a string".into(),
            ));
        };
        if name.len() > 128 {
            return Err((
                "INVALID_ARGUMENT",
                "principal.display_name must be at most 128 characters".into(),
            ));
        }
    }
    // The capability token is authoritative for scopes and identity. A client
    // may narrow its grants but can never expand beyond the token's profile.
    let mut scopes = capability.scopes.clone();
    if let Some(list) = value.get("scopes").filter(|v| !v.is_null()) {
        let Some(items) = list.as_array() else {
            return Err(("INVALID_ARGUMENT", "principal.scopes must be an array".into()));
        };
        let mut requested = BTreeSet::new();
        for item in items {
            let Some(scope_name) = item.as_str() else {
                return Err((
                    "INVALID_ARGUMENT",
                    "principal.scopes items must be strings".into(),
                ));
            };
            if !capability.scopes.contains(scope_name) {
                return Err((
                    "PERMISSION_DENIED",
                    format!(
                        "Attached capability '{}' does not grant scope {scope_name}",
                        capability.profile
                    ),
                ));
            }
            requested.insert(scope_name.to_string());
        }
        scopes = requested;
    }
    Ok(Principal {
        id: format!("mcp_{}", capability.profile),
        kind: PrincipalKind::Mcp,
        display_name: Some(format!("pixora-mcp (attached profile: {})", capability.profile)),
        scopes,
    })
}

fn decode_options(
    value: Option<&JsonValue>,
    capability: &AttachedCapability,
) -> Result<CallOptions, (&'static str, String)> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Err(("INVALID_ARGUMENT", "options.principal is required".into()));
    };
    if value.as_object().is_none() {
        return Err(("INVALID_ARGUMENT", "options must be an object".into()));
    }
    let principal_value = value.get("principal").cloned().unwrap_or(JsonValue::Null);
    let principal = parse_principal(&principal_value, capability)?;
    let mut options = CallOptions::new(principal);
    if let Some(raw) = value.get("transaction_id").filter(|v| !v.is_null()) {
        let Some(text) = raw.as_str() else {
            return Err(("INVALID_ARGUMENT", "transaction_id must be a string".into()));
        };
        let tx = TransactionId::parse(text)
            .map_err(|_| ("INVALID_ARGUMENT", "invalid transaction_id".to_string()))?;
        options.transaction_id = Some(tx);
    }
    if let Some(raw) = value.get("expected_revision").filter(|v| !v.is_null()) {
        let Some(revision) = raw.as_i64() else {
            return Err(("INVALID_ARGUMENT", "expected_revision must be an integer".into()));
        };
        if revision < 0 {
            return Err(("INVALID_ARGUMENT", "expected_revision must be >= 0".into()));
        }
        options.expected_revision = Some(revision as u64);
    }
    if let Some(raw) = value.get("idempotency_key").filter(|v| !v.is_null()) {
        let Some(key) = raw.as_str().filter(|key| !key.is_empty() && key.len() <= 128) else {
            return Err((
                "INVALID_ARGUMENT",
                "idempotency_key must be 1..=128 characters".into(),
            ));
        };
        options.idempotency_key = Some(key.to_string());
    }
    if let Some(raw) = value.get("context_id").filter(|v| !v.is_null()) {
        let Some(text) = raw.as_str() else {
            return Err(("INVALID_ARGUMENT", "context_id must be a string".into()));
        };
        let context_id =
            ContextId::parse(text).map_err(|_| ("INVALID_ARGUMENT", "invalid context_id".to_string()))?;
        options.context_id = Some(context_id);
    }
    if let Some(raw) = value.get("timeout_ms").filter(|v| !v.is_null()) {
        let Some(timeout) = raw.as_i64().filter(|timeout| *timeout >= 0) else {
            return Err(("INVALID_ARGUMENT", "timeout_ms must be >= 0".into()));
        };
        options.timeout_ms = Some(timeout as u64);
    }
    if let Some(origin) = value.get("origin").filter(|v| !v.is_null()) {
        if origin.as_object().is_none() {
            return Err(("INVALID_ARGUMENT", "origin must be an object".into()));
        }
        let field = |key: &str| -> Result<Option<String>, (&'static str, String)> {
            match origin.get(key) {
                None | Some(JsonValue::Null) => Ok(None),
                Some(JsonValue::String(text)) => Ok(Some(text.clone())),
                Some(_) => Err(("INVALID_ARGUMENT", format!("origin.{key} must be a string"))),
            }
        };
        options.origin = OriginMeta {
            agent: field("agent")?,
            task_id: field("task_id")?,
            correlation_id: field("correlation_id")?,
        };
    }
    Ok(options)
}

fn valid_audit_text(value: &str, max_chars: usize) -> bool {
    !value.is_empty() && value.chars().count() <= max_chars && value.chars().all(|ch| !ch.is_control())
}

fn decode_audit_event(value: Option<&JsonValue>) -> Result<AuditEvent, (&'static str, String)> {
    const ALLOWED: [&str; 12] = [
        "category",
        "operation",
        "request_id",
        "outcome",
        "origin",
        "args_digest",
        "error_code",
        "decision",
        "duration_ms",
        "document_id",
        "transaction_id",
        "task_id",
    ];
    let Some(raw) = value.filter(|value| !value.is_null()) else {
        return Err(("INVALID_ARGUMENT", "audit action requires an event object".into()));
    };
    let Some(obj) = raw.as_object() else {
        return Err(("INVALID_ARGUMENT", "audit event must be an object".into()));
    };
    for key in obj.keys() {
        if !ALLOWED.contains(&key.as_str()) {
            return Err(("INVALID_ARGUMENT", format!("Unknown audit event field {key:?}")));
        }
    }
    let required_text = |key: &str, max_chars: usize| -> Result<String, (&'static str, String)> {
        let Some(text) = obj.get(key).and_then(JsonValue::as_str) else {
            return Err((
                "INVALID_ARGUMENT",
                format!("event.{key} must be a non-empty string"),
            ));
        };
        if !valid_audit_text(text, max_chars) {
            return Err((
                "INVALID_ARGUMENT",
                format!("event.{key} must be 1..={max_chars} characters without control characters"),
            ));
        }
        Ok(text.to_string())
    };
    let optional_text = |key: &str, max_chars: usize| -> Result<Option<String>, (&'static str, String)> {
        match obj.get(key) {
            None | Some(JsonValue::Null) => Ok(None),
            Some(JsonValue::String(text)) if valid_audit_text(text, max_chars) => Ok(Some(text.clone())),
            Some(_) => Err((
                "INVALID_ARGUMENT",
                format!("event.{key} must be a non-empty string up to {max_chars} characters"),
            )),
        }
    };
    let category = required_text("category", 32)?;
    if !matches!(category.as_str(), "authorization" | "confirmation" | "policy") {
        return Err((
            "INVALID_ARGUMENT",
            "event.category must be authorization, confirmation or policy".into(),
        ));
    }
    let operation = required_text("operation", 128)?;
    let request_id = required_text("request_id", 128)?;
    let outcome = required_text("outcome", 16)?;
    if !matches!(outcome.as_str(), "ok" | "denied" | "error") {
        return Err((
            "INVALID_ARGUMENT",
            "event.outcome must be ok, denied or error".into(),
        ));
    }
    let error_code = optional_text("error_code", 64)?;
    if let Some(code) = &error_code {
        if !code
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
        {
            return Err((
                "INVALID_ARGUMENT",
                "event.error_code must contain only uppercase letters, digits and underscores".into(),
            ));
        }
    }
    let decision = optional_text("decision", 64)?;
    if let Some(decision_value) = &decision {
        if !decision_value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
        {
            return Err((
                "INVALID_ARGUMENT",
                "event.decision contains unsupported characters".into(),
            ));
        }
    }
    let args_digest = optional_text("args_digest", 128)?;
    if let Some(digest) = &args_digest {
        if digest.len() != 64
            || !digest
                .chars()
                .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase())
        {
            return Err((
                "INVALID_ARGUMENT",
                "event.args_digest must be a 64-character lowercase hex SHA-256 digest".into(),
            ));
        }
    }
    let duration_ms = match obj.get("duration_ms") {
        None | Some(JsonValue::Null) => 0,
        Some(value) => {
            let Some(ms) = value.as_i64().filter(|ms| (0..=3_600_000).contains(ms)) else {
                return Err((
                    "INVALID_ARGUMENT",
                    "event.duration_ms must be an integer in 0..=3600000".into(),
                ));
            };
            ms as u64
        }
    };
    let mut origin = OriginMeta::default();
    if let Some(raw_origin) = obj.get("origin").filter(|value| !value.is_null()) {
        let Some(origin_obj) = raw_origin.as_object() else {
            return Err(("INVALID_ARGUMENT", "event.origin must be an object".into()));
        };
        for key in origin_obj.keys() {
            if !matches!(key.as_str(), "agent" | "task_id" | "correlation_id") {
                return Err(("INVALID_ARGUMENT", format!("Unknown audit origin field {key:?}")));
            }
        }
        let origin_field = |key: &str| -> Result<Option<String>, (&'static str, String)> {
            match origin_obj.get(key) {
                None | Some(JsonValue::Null) => Ok(None),
                Some(JsonValue::String(text)) if valid_audit_text(text, 256) => Ok(Some(text.clone())),
                Some(_) => Err((
                    "INVALID_ARGUMENT",
                    format!("event.origin.{key} must be a non-empty string up to 256 characters"),
                )),
            }
        };
        origin = OriginMeta {
            agent: origin_field("agent")?,
            task_id: origin_field("task_id")?,
            correlation_id: origin_field("correlation_id")?,
        };
    }
    Ok(AuditEvent {
        category,
        operation,
        request_id,
        origin,
        args_digest,
        outcome,
        error_code,
        decision,
        duration_ms,
        document_id: optional_text("document_id", 128)?,
        transaction_id: optional_text("transaction_id", 128)?,
        task_id: optional_text("task_id", 128)?,
    })
}

fn handle_authorized_request(
    desktop: &Mutex<DesktopApp>,
    capability: &AttachedCapability,
    request: &JsonValue,
) -> (JsonValue, bool) {
    let id = request.get("id").cloned().unwrap_or(JsonValue::Null);
    let action = request.get("action").and_then(JsonValue::as_str).unwrap_or("");
    match action {
        "now" => {
            let now = {
                let guard = desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.app().now_ms()
            };
            (transport_ok(id, JsonValue::Null, now), false)
        }
        "audit" => {
            let event = match decode_audit_event(request.get("event")) {
                Ok(event) => event,
                Err((code, message)) => return (transport_error(id, code, &message), false),
            };
            let principal = capability_principal(capability);
            let now = {
                let mut guard = desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.app_mut().record_audit_event(&principal, &event);
                guard.app().now_ms()
            };
            (
                transport_ok(id, JsonValue::object([("recorded", true.into())]), now),
                false,
            )
        }
        "execute" => {
            let operation = match request.get("operation").and_then(JsonValue::as_str) {
                Some(operation) if !operation.is_empty() && operation.len() <= 128 => operation.to_string(),
                _ => {
                    return (
                        transport_error(id, "INVALID_ARGUMENT", "execute requires a non-empty 'operation'"),
                        false,
                    )
                }
            };
            let params = request
                .get("params")
                .cloned()
                .unwrap_or_else(JsonValue::empty_object);
            if params.as_object().is_none() {
                return (
                    transport_error(id, "INVALID_ARGUMENT", "params must be an object"),
                    false,
                );
            }
            let options = match decode_options(request.get("options"), capability) {
                Ok(options) => options,
                Err((code, message)) => {
                    return (transport_error(id, code, &message), code == "PERMISSION_DENIED")
                }
            };
            if is_two_phase_operation(&operation) {
                // Phase A: capture immutable snapshots under the DesktopApp lock.
                let prepared = {
                    let mut guard = desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    guard.app_mut().prepare_operation(&operation, params, &options)
                };
                // Phase B: pure computation with the DesktopApp lock released.
                let outcome = prepared.run();
                // Phase C: short finalization (artifact/envelope/audit).
                let (envelope, now) = {
                    let mut guard = desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    let envelope = guard.app_mut().finish_operation(prepared, outcome);
                    (envelope, guard.app().now_ms())
                };
                return (transport_ok(id, envelope, now), false);
            }
            let mut guard = desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let envelope = guard.app_mut().execute(&operation, params, &options);
            let now = guard.app().now_ms();
            (transport_ok(id, envelope, now), false)
        }
        _ => (
            transport_error(
                id,
                "INVALID_ARGUMENT",
                "action must be 'execute', 'now' or 'audit'",
            ),
            false,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_config_normalization_clamps_limits() {
        let config = AttachedHostConfig {
            max_connections: 0,
            worker_threads: 0,
            max_in_flight_requests: 0,
            max_in_flight_per_connection: 0,
            idle_timeout: Duration::ZERO,
            write_timeout: Duration::ZERO,
            max_queue_wait: Duration::ZERO,
            max_response_line_bytes: 0,
            rate_limit_requests: 0,
            rate_limit_window: Duration::ZERO,
        }
        .normalized();
        assert_eq!(config.max_connections, 1);
        assert_eq!(config.worker_threads, 1);
        assert_eq!(config.max_in_flight_requests, 1);
        assert_eq!(config.max_in_flight_per_connection, 1);
        assert_eq!(config.idle_timeout, Duration::from_millis(1));
        assert_eq!(config.write_timeout, Duration::from_millis(1));
        assert_eq!(config.max_queue_wait, Duration::from_millis(1));
        assert_eq!(config.max_response_line_bytes, MIN_RESPONSE_LINE_BYTES);
        assert_eq!(config.rate_limit_requests, 1);
        assert_eq!(config.rate_limit_window, Duration::from_millis(1));

        let config = AttachedHostConfig {
            max_connections: 100,
            worker_threads: 999,
            max_in_flight_requests: 4,
            max_in_flight_per_connection: 99,
            ..AttachedHostConfig::default()
        }
        .normalized();
        assert_eq!(config.max_connections, 100);
        assert_eq!(config.worker_threads, 64);
        assert_eq!(config.max_in_flight_requests, 4);
        assert_eq!(config.max_in_flight_per_connection, 4);
    }

    #[test]
    fn queue_wait_uses_explicit_timeout_or_default() {
        let request = JsonValue::object([("options", JsonValue::object([("timeout_ms", 75i64.into())]))]);
        assert_eq!(
            queue_wait_for_request(&request, Duration::from_secs(30)),
            Duration::from_millis(75)
        );
        let huge = JsonValue::object([(
            "options",
            JsonValue::object([("timeout_ms", 9_999_999i64.into())]),
        )]);
        assert_eq!(
            queue_wait_for_request(&huge, Duration::from_secs(30)),
            Duration::from_millis(MAX_EXPLICIT_QUEUE_WAIT_MS)
        );
        assert_eq!(
            queue_wait_for_request(&JsonValue::empty_object(), Duration::from_secs(30)),
            Duration::from_secs(30)
        );
    }
}
