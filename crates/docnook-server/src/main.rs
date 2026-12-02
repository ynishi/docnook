//! The `docnook-server` command: configuration, places, tokens, then serve. Its use
//! is read in the crate doc of `docnook_server`.

use std::process::ExitCode;
use std::sync::Arc;

use docnook_server::budget::Budget;
use docnook_server::config::{Config, StoreConfig};
use docnook_server::http::{self, AppState};
use docnook_server::places;
use docnook_server::tokens::{TokenTable, Tokens, digest_of};
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::LevelFilter;

/// Why the server did not run to the end. The message of each variant does not repeat
/// its source; [`explain`] writes the whole chain, so that the reason a place gave
/// (the `why` of [`places::ConnectError`]) reaches the operator.
#[derive(Debug, Error)]
enum Failure {
    #[error("the configuration is wrong")]
    Config(#[from] docnook_server::config::ConfigError),
    #[error("the token table `{path}` cannot be read")]
    TokensFile {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("the token table is wrong")]
    Tokens(#[from] docnook_server::tokens::TokensError),
    #[error("a place cannot be used")]
    Place(#[from] places::ConnectError),
    #[error("the server could not listen on `{bind}`")]
    Listen {
        bind: std::net::SocketAddr,
        #[source]
        source: std::io::Error,
    },
    #[error("the server failed")]
    Serve(#[source] std::io::Error),
    #[error("standard input or output failed")]
    Io(#[from] std::io::Error),
    #[error("RUST_LOG is set and is not a log filter")]
    LogFilter(#[from] tracing_subscriber::filter::ParseError),
    #[error("RUST_LOG is set and is not text")]
    LogNotText,
}

/// The failure and each of its sources, joined by `: `. No error on this chain
/// prints a secret, a token or a digest (see the `Errors` of each module).
fn explain(failure: &Failure) -> String {
    let mut text = failure.to_string();
    let mut source = std::error::Error::source(failure);
    while let Some(next) = source {
        text.push_str(": ");
        text.push_str(&next.to_string());
        source = next.source();
    }
    text
}

/// Waits for `SIGTERM` or Ctrl-C.
async fn shutdown_signal() {
    let ctrl_c = async {
        if tokio::signal::ctrl_c().await.is_err() {
            // No signal handler could be installed: this way of stopping is not there.
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}

/// Reads a token from standard input and writes its digest: the line for a token
/// table.
async fn token_digest() -> Result<(), Failure> {
    let mut token = Vec::new();
    tokio::io::stdin().read_to_end(&mut token).await?;
    let digest = digest_of(token.trim_ascii());
    let mut out = tokio::io::stdout();
    out.write_all(digest.as_bytes()).await?;
    out.write_all(b"\n").await?;
    out.flush().await?;
    Ok(())
}

async fn serve() -> Result<(), Failure> {
    // `std::env::vars` panics on a variable that is not UTF-8, which any variable of
    // the process may be; such a value is read lossily, and one of ours then fails its
    // own rule and is named by the error.
    let config = Config::from_vars(std::env::vars_os().map(|(name, value)| {
        (
            name.to_string_lossy().into_owned(),
            value.to_string_lossy().into_owned(),
        )
    }))?;
    if config.store == StoreConfig::Memory {
        tracing::warn!(
            "the store is memory: nothing outlives this process; it is for tests and for trying the server out"
        );
    }
    let text = tokio::fs::read_to_string(&config.tokens)
        .await
        .map_err(|source| Failure::TokensFile {
            path: config.tokens.display().to_string(),
            source,
        })?;
    let table = TokenTable::parse(&text)?;

    let budget = Arc::new(Budget::new(
        config.limits.memory_budget,
        config.limits.budget_wait,
    ));
    let mut libraries = Vec::new();
    for space in table.spaces() {
        libraries.push(places::connect(&config.store, &space, &budget).await?);
    }
    let tokens = Tokens::build(table, libraries)?;

    let state = AppState::new(
        tokens,
        budget,
        config.limits.body_limit,
        config.limits.send_timeout,
    );
    let router = http::router(
        state,
        config.limits.request_timeout,
        config.limits.verify_timeout,
    );
    let listener = tokio::net::TcpListener::bind(config.bind)
        .await
        .map_err(|source| Failure::Listen {
            bind: config.bind,
            source,
        })?;
    tracing::info!(bind = %config.bind, "listening");
    http::serve(
        listener,
        router,
        shutdown_signal(),
        config.limits.shutdown_grace,
        config.limits.send_timeout,
    )
    .await
    .map_err(Failure::Serve)?;
    tracing::info!("stopped");
    Ok(())
}

/// The log filter: `RUST_LOG` when it is set (an empty one is not), `info` when it is
/// not. A `RUST_LOG` that is set and is not a filter is a failure, and not the default:
/// an operator who asked for something and is given something else is not told.
fn log_filter() -> Result<EnvFilter, Failure> {
    let builder = EnvFilter::builder().with_default_directive(LevelFilter::INFO.into());
    match std::env::var_os(EnvFilter::DEFAULT_ENV) {
        None => Ok(builder.parse("")?),
        Some(value) => {
            let text = value.to_str().ok_or(Failure::LogNotText)?;
            Ok(builder.parse(text)?)
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match log_filter() {
        Ok(filter) => tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(std::io::stderr)
            .init(),
        Err(failure) => {
            tracing_subscriber::fmt()
                .with_max_level(LevelFilter::INFO)
                .with_writer(std::io::stderr)
                .init();
            tracing::error!("{}", explain(&failure));
            return ExitCode::FAILURE;
        }
    }
    // `args_os`, so that an argument that is not UTF-8 is exit code 2 and not a panic.
    let mut args = std::env::args_os().skip(1);
    let result = match (
        args.next().as_deref().map(std::ffi::OsStr::to_str),
        args.next(),
    ) {
        (None, _) => serve().await,
        (Some(Some("token-digest")), None) => token_digest().await,
        _ => {
            tracing::error!("usage: docnook-server [token-digest]");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            tracing::error!("{}", explain(&failure));
            ExitCode::FAILURE
        }
    }
}
