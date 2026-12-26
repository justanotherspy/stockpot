//! The server: both halves behind one listener, over one data directory.

use std::{
    fs, io,
    io::Write as _,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use axum::{
    Router,
    http::{HeaderName, HeaderValue},
    serve::ListenerExt,
};
use color_eyre::eyre::{Result, WrapErr, bail};
use tokio::sync::{Notify, watch};

use crate::{
    dropbox::{self, Ingest, consumer, queue::Queue, ratelimit::RateLimiter, slack::Slack},
    listener::{FIRST_PATIENCE, MAX_CONNECTIONS, PATIENCE, Patient},
    paths::create_private_dir,
    state::{
        self, AppState,
        auth::Tokens,
        engine::SystemClock,
        store::{FileStore, Store},
    },
};

/// Open connections get this long to finish after a stop signal.
const DRAIN: Duration = Duration::from_secs(10);
/// The first backoff after a failed delivery, in seconds.
const BACKOFF: u64 = 10;

/// What to serve and how.
#[derive(Debug)]
pub struct Config {
    /// The address to listen on; port 0 picks a free one.
    pub listen: SocketAddr,
    /// Where queue and state live.
    pub data_dir: PathBuf,
    /// Dead Drop, unless turned off.
    pub dead_drop: Option<DropConfig>,
    /// garlic's accepted tokens, unless turned off.
    pub garlic: Option<Tokens>,
}

/// Dead Drop's settings.
#[derive(Debug)]
pub struct DropConfig {
    /// Where to deliver; `None` only queues.
    pub slack: Option<Slack>,
    /// The global hourly ceiling; 0 is none.
    pub ceiling: u64,
    /// The one origin a browser may post from.
    pub allowed_origin: HeaderValue,
    /// The header a trusted proxy puts the client's address in.
    pub trust_proxy: Option<HeaderName>,
}

/// One log line on stderr. A closed stderr is not a reason to stop. Callers
/// never pass a message, an address or a token.
pub fn log(line: &str) {
    let _ = writeln!(io::stderr(), "stockpot serve: {line}");
}

/// Serve `config` until SIGINT or SIGTERM, then finish open requests and the
/// delivery in progress.
///
/// # Errors
/// When the data directory is unusable or in use, or the address cannot be
/// bound.
pub async fn serve(config: Config) -> Result<()> {
    let data_dir = &config.data_dir;
    create_private_dir(data_dir)
        .wrap_err_with(|| format!("cannot create the data directory {}", data_dir.display()))?;
    let _lock = lock(data_dir)?;

    let mut app = Router::new();
    let (stop, stopped) = watch::channel(false);
    let mut delivery = None;
    if let Some(drop) = config.dead_drop {
        let queue = Arc::new(Queue::open(data_dir).wrap_err("cannot open the drop queue")?);
        let wake = Arc::new(Notify::new());
        if let Some(slack) = drop.slack {
            let post = move |payload: &dropbox::schema::Payload| slack.post(payload);
            let run = consumer::run(Arc::clone(&queue), Arc::clone(&wake), post, BACKOFF, stopped);
            delivery = Some(tokio::spawn(run));
        } else {
            log(
                "SLACK_BOT_TOKEN and SLACK_CHANNEL_ID are not both set: drops are queued, not delivered",
            );
        }
        app = app.merge(dropbox::router(Arc::new(Ingest {
            queue,
            wake,
            limiter: RateLimiter::new(drop.ceiling),
            allowed_origin: drop.allowed_origin,
            trust_proxy: drop.trust_proxy,
        })));
    }
    if let Some(tokens) = config.garlic {
        if tokens.is_empty() {
            log("GARLIC_AUTH_TOKENS is not set: garlic's shared state answers 401 to everyone");
        }
        let store = FileStore::open(&data_dir.join("garlic"))
            .wrap_err("cannot open garlic's state directory")?;
        app = app.merge(state::build_router(AppState {
            store: Arc::new(Store::Files(store)),
            tokens: Arc::new(tokens),
            clock: Arc::new(SystemClock),
        }));
    }

    let listener = tokio::net::TcpListener::bind(config.listen)
        .await
        .wrap_err_with(|| format!("cannot listen on {}", config.listen))?;
    log(&format!("listening on http://{}", listener.local_addr()?));
    // `tap_io` for its connect info: axum has none for a listener of our own.
    let listener = Patient::new(listener, FIRST_PATIENCE, PATIENCE, MAX_CONNECTIONS).tap_io(|_| {});

    let mut stopping = stop.subscribe();
    let server = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async move {
            signal().await;
            log("stopping");
            let _ = stop.send(true);
        });
    let served = tokio::select! {
        served = async { server.await } => served,
        () = async {
            let _ = stopping.wait_for(|stop| *stop).await;
            tokio::time::sleep(DRAIN).await;
        } => Ok(()),
    };
    if let Some(delivery) = delivery {
        let _ = delivery.await;
    }
    served.wrap_err("the server failed")
}

/// Two servers on one data directory would deliver everything twice. The lock
/// goes with the process, however it ends.
fn lock(data_dir: &Path) -> Result<fs::File> {
    let path = data_dir.join("lock");
    let file = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .wrap_err_with(|| format!("cannot open {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => {
            bail!("another stockpot serve is using {}", data_dir.display())
        }
        Err(fs::TryLockError::Error(e)) if e.kind() == io::ErrorKind::Unsupported => Ok(file),
        Err(fs::TryLockError::Error(e)) => {
            Err(e).wrap_err_with(|| format!("cannot lock {}", path.display()))
        }
    }
}

/// Resolves on SIGINT, or SIGTERM where there is one.
async fn signal() {
    let interrupt = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                terminate.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = interrupt => {}
        () = terminate => {}
    }
}
