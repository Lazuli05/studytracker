#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod classifier;
mod models;
mod ocr_cv;
mod server;
mod storage;
mod tracker;
mod win_inspect;

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::server::{build_router, spawn_tab_watchdog, ServerApp};
use crate::storage::Storage;
use crate::tracker::{spawn_tracker_thread, SharedState};
use crate::win_inspect::{enable_dpi_awareness, open_url_in_browser};

struct CliArgs {
    port: u16,
    no_open: bool,
    no_auto_shutdown: bool,
    db_path: Option<PathBuf>,
}

fn parse_args() -> CliArgs {
    let mut args = CliArgs {
        port: 18420,
        no_open: false,
        no_auto_shutdown: false,
        db_path: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--no-open" => args.no_open = true,
            "--no-auto-shutdown" => args.no_auto_shutdown = true,
            "--port" => {
                if let Some(p) = it.next().and_then(|v| v.parse::<u16>().ok()) {
                    args.port = p;
                }
            }
            "--db" => {
                if let Some(p) = it.next() {
                    args.db_path = Some(PathBuf::from(p));
                }
            }
            _ => {}
        }
    }
    args
}

fn default_db_path() -> PathBuf {
    // Store cleanly beside the executable (or in ./data when running via cargo run)
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            // If running from target/debug or target/release, prefer workspace web-tracker/data
            let dir_str = dir.to_string_lossy().to_lowercase();
            if dir_str.contains("\\target\\debug") || dir_str.contains("\\target\\release") {
                if let Some(proj) = dir.parent().and_then(|p| p.parent()) {
                    return proj.join("data").join("studypulse.db");
                }
            }
            return dir.join("data").join("studypulse.db");
        }
    }
    PathBuf::from("data").join("studypulse.db")
}

fn is_existing_instance_running(port: u16) -> bool {
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(180)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
    let req = format!(
        "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        port
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 512];
    let n = stream.read(&mut buf).unwrap_or(0);
    let body = String::from_utf8_lossy(&buf[..n]);
    body.contains("\"status\":\"ok\"")
}

#[tokio::main]
async fn main() {
    enable_dpi_awareness();
    let args = parse_args();

    // If StudyPulse is already running on the preferred port, just open the tab and exit!
    if is_existing_instance_running(args.port) {
        if !args.no_open {
            open_url_in_browser(&format!("http://127.0.0.1:{}/", args.port));
        }
        return;
    }

    let db_path = args.db_path.unwrap_or_else(default_db_path);

    let storage = match Storage::open(&db_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[StudyPulse] Failed to open SQLite DB at {:?}: {}", db_path, e);
            std::process::exit(1);
        }
    };

    // Bind strictly to localhost (try requested port first, fall back to ephemeral port)
    let preferred: SocketAddr = ([127, 0, 0, 1], args.port).into();
    let listener = match TcpListener::bind(preferred).await {
        Ok(l) => l,
        Err(_) => TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .expect("failed to bind local HTTP port"),
    };
    let actual_port = listener.local_addr().unwrap().port();
    let url = format!("http://127.0.0.1:{}/", actual_port);

    let shared = SharedState::new(storage, actual_port, args.no_auto_shutdown);
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

    let app = Arc::new(ServerApp {
        shared: shared.clone(),
        shutdown_tx: shutdown_tx.clone(),
    });

    // Launch background tracker OS thread (Win32 + UIA + Windows.Media.Ocr + CV)
    let tracker_handle = spawn_tracker_thread(shared.clone());

    // Launch 5-second tab-close watchdog
    spawn_tab_watchdog(app.clone());

    let router = build_router(app.clone());

    println!("[StudyPulse] Local study tracker running at {}", url);
    println!("[StudyPulse] Database: {}", db_path.display());
    if !args.no_auto_shutdown {
        println!("[StudyPulse] Auto-shutdown active: closing the web tab for >5s exits cleanly.");
    }

    if !args.no_open {
        open_url_in_browser(&url);
    }

    let shutdown_shared = shared.clone();
    let server = axum::serve(listener, router).with_graceful_shutdown(async move {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                shutdown_shared.shutdown_flag.store(true, Ordering::Relaxed);
            }
            _ = async {
                while !*shutdown_rx.borrow() {
                    if shutdown_rx.changed().await.is_err() {
                        break;
                    }
                }
            } => {}
        }
    });

    if let Err(e) = server.await {
        eprintln!("[StudyPulse] Server error: {}", e);
    }

    shared.shutdown_flag.store(true, Ordering::Relaxed);
    let _ = tracker_handle.join();
    println!("[StudyPulse] Shutdown complete.");
}
