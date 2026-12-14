//! Minigolf challenge server: serves the game, replays and signs rounds,
//! gives challenge links a preview card, and runs live two-player games.
//! Nothing is written to disk; live games are held in memory while they're
//! played (see live.rs).
//!
//! Environment:
//! - `GOLF_TOKEN_KEY` (required): secret for signing tokens, at least 32
//!   bytes. Changing it makes every existing challenge link invalid.
//! - `PUBLIC_URL`: the game's address for share links and preview cards,
//!   e.g. `https://project-console.com/golf`. Default `http://localhost:PORT`.
//!   If it has a path, the proxy in front must strip it (see deploy/).
//! - `HOST`: address to listen on. Default 127.0.0.1 (this machine only, for
//!   use behind nginx); 0.0.0.0 to accept connections from anywhere.
//! - `PORT`: default 8080.
//! - `GOLF_DIST`: the built game from scripts/build-web.sh. Default `dist`.

mod app;
mod assets;
mod live;
mod page;
mod token;

use std::{
    env,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    process::exit,
    sync::Arc,
};

fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("golf-server: {msg}");
    exit(1);
}

#[tokio::main]
async fn main() {
    let key = env::var("GOLF_TOKEN_KEY").unwrap_or_else(|_| fail("GOLF_TOKEN_KEY is not set"));
    let signer = token::Signer::new(key.as_bytes()).unwrap_or_else(|e| fail(e));

    let port: u16 = match env::var("PORT") {
        Ok(p) => p.parse().unwrap_or_else(|_| fail("PORT is not a number")),
        Err(_) => 8080,
    };
    let public_url = env::var("PUBLIC_URL")
        .unwrap_or_else(|_| format!("http://localhost:{port}"))
        .trim_end_matches('/')
        .to_owned();
    let dist = PathBuf::from(env::var("GOLF_DIST").unwrap_or_else(|_| "dist".into()));
    let assets = assets::Assets::load(&dist).unwrap_or_else(|e| {
        fail(format!(
            "can't load the game from {}: {e} (run scripts/build-web.sh)",
            dist.display()
        ))
    });

    let state = Arc::new(app::AppState {
        signer,
        assets,
        public_url,
        live: live::Rooms::default(),
    });
    // Drop live games once idle.
    let sweeper = state.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(std::time::Duration::from_secs(60));
        loop {
            every.tick().await;
            sweeper.live.sweep();
        }
    });
    let host: IpAddr = match env::var("HOST") {
        Ok(h) => h
            .parse()
            .unwrap_or_else(|_| fail("HOST is not an IP address")),
        Err(_) => Ipv4Addr::LOCALHOST.into(),
    };
    let addr = SocketAddr::new(host, port);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| fail(format!("can't listen on {addr}: {e}")));
    eprintln!(
        "golf-server: listening on {addr}, public URL {}",
        state.public_url
    );

    axum::serve(listener, app::router(state))
        .with_graceful_shutdown(shutdown())
        .await
        .unwrap_or_else(|e| fail(e));
}

/// Stop on Ctrl-C, or on SIGTERM from the host when it redeploys.
async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = term => {},
    }
}
