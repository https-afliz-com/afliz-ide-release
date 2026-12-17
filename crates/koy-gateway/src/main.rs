//! `koy-gateway` — the KOY gateway on its own (development, headless servers, the SDK's headless mode, CI).
//!
//!   koy-gateway                 serve (KOY_ENV, KOY_DATA_DIR, KOY_HOST, KOY_PORT, KOY_TOKEN, KOY_VERSION)
//!   koy-gateway --ready-json    also print one JSON line {"url","port","token"} when listening (for programs that start it)
//!   koy-gateway afliz …         the built-in afliz commands (what KOY's terminals run)
//!   koy-gateway --version       print the version (and --help this list) without starting anything

use koy_gateway::{start_server, Overrides};

const USAGE: &str = "koy-gateway                 serve (KOY_ENV, KOY_DATA_DIR, KOY_HOST, KOY_PORT, KOY_TOKEN, KOY_VERSION)
koy-gateway --ready-json    also print one JSON line {\"url\",\"port\",\"token\"} when listening
koy-gateway afliz …         the built-in afliz commands
koy-gateway --version       print the version";

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // answer and stop: serving on a question would start a gateway on the real data folder
    match args.first().map(String::as_str) {
        Some("--version" | "-V" | "version") => {
            println!("koy-gateway {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Some("--help" | "-h" | "help") => {
            println!("{USAGE}");
            return;
        }
        Some(a) if a.starts_with('-') && a != "--ready-json" => {
            eprintln!("koy-gateway: unknown option {a}\n\n{USAGE}");
            std::process::exit(2);
        }
        _ => {}
    }
    let invoked_as_afliz = std::env::args().next().is_some_and(|a| std::path::Path::new(&a).file_stem().is_some_and(|s| s.to_string_lossy().starts_with("afliz")));
    if invoked_as_afliz || args.first().map(String::as_str) == Some("afliz") {
        let rest = if invoked_as_afliz { args } else { args[1..].to_vec() };
        std::process::exit(koy_gateway::cli::afliz(rest).await);
    }
    let ready_json = args.iter().any(|a| a == "--ready-json");
    let s = match start_server(Overrides::default(), None).await {
        Ok(s) => s,
        Err(e) => {
            eprintln!("koy-gateway: {e}");
            std::process::exit(1);
        }
    };
    if ready_json {
        println!("{}", serde_json::json!({ "url": s.url, "port": s.port, "token": s.token }));
    } else {
        println!("KOY gateway listening on {}", s.url);
        println!("  Swagger UI : {}/api/v1/docs", s.url);
        println!("  OpenAPI    : {}/api/v1/openapi.json", s.url);
        if s.ctx.cfg.env != koy_gateway::KoyEnv::Production {
            println!("  Dev token  : {}", s.token);
        }
    }
    // Stop on Ctrl+C / SIGTERM, or when the program that started us closes our stdin (--ready-json).
    let stdin_closed = async {
        if !ready_json {
            return std::future::pending::<()>().await;
        }
        let _ = tokio::task::spawn_blocking(|| {
            let mut b = [0u8; 64];
            while let Ok(n) = std::io::Read::read(&mut std::io::stdin(), &mut b) {
                if n == 0 {
                    break;
                }
            }
        })
        .await;
    };
    #[cfg(unix)]
    let term = async {
        let mut s = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
        s.recv().await;
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term => {}
        _ = stdin_closed => {}
    }
    s.close().await;
}
