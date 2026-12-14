//! The server binary. The configuration comes from the environment (`config::Config`).

use goa2_server::config::Config;
use goa2_server::registry::Registry;
use std::process::ExitCode;

fn main() -> ExitCode {
    let config = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("goa2-server: invalid configuration: {e}");
            return ExitCode::from(2);
        }
    };
    if let Err(e) = config.check_dirs() {
        eprintln!("goa2-server: {e}");
        return ExitCode::from(2);
    }
    goa2_server::logging::set_level(config.log_level);
    // `GOA2_HYBRID_VALUE_MODEL` the server reads (B11b). The compact model and the search with
    // `search.artifact` it does not port (intentional difference): the `ismcts` plays with the
    // material leaf.
    let learned = goa2_server::config::learned_search_env_set();
    if !learned.is_empty() {
        goa2_server::logging::emit(
            goa2_server::logging::Level::Warning,
            &format!(
                "{} set, but this server does not play the search with that learned model \
                 (`ismcts` uses the material leaf, and `search.artifact` is refused with 400)",
                learned.join(", ")
            ),
        );
    }
    // `GOA2_WORKER_THREADS`: on the Raspberry Pi, 2.
    let workers = std::env::var("GOA2_WORKER_THREADS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0);
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.enable_all();
    if let Some(n) = workers {
        builder.worker_threads(n);
    }
    let runtime = match builder.build() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("goa2-server: could not start the runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    runtime.block_on(async move {
        let registry = match Registry::new(config.clone()) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("goa2-server: {e}");
                return ExitCode::FAILURE;
            }
        };
        let listener = match tokio::net::TcpListener::bind(config.bind).await {
            Ok(l) => l,
            Err(e) => {
                eprintln!("goa2-server: could not open {}: {e}", config.bind);
                return ExitCode::FAILURE;
            }
        };
        if let Some(spec) = &config.hybrid_model {
            let ceiling = match config.hybrid_ceiling {
                Some((records, edges)) => format!("{records} records and {edges} edges"),
                None => "the network's own".to_string(),
            };
            goa2_server::live::info(&format!("hybrid leaf on ({spec}); input cap: {ceiling}"));
        }
        goa2_server::live::info(&format!("listening on {}", config.bind));
        // The disk cleanup (idle games, unopened ones, expired replays).
        registry.spawn_sweeper(goa2_server::registry::SWEEP_EVERY);
        let shutdown = async {
            let _ = tokio::signal::ctrl_c().await;
        };
        // With the address of whoever connected: the creation limit is per IP.
        let service = goa2_server::app(registry)
            .into_make_service_with_connect_info::<std::net::SocketAddr>();
        match axum::serve(listener, service)
            .with_graceful_shutdown(shutdown)
            .await
        {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("goa2-server: server error: {e}");
                ExitCode::FAILURE
            }
        }
    })
}
