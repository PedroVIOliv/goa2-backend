//! O binário do servidor. A configuração vem do ambiente (`config::Config`).

use goa2_server::config::Config;
use goa2_server::registry::Registry;
use std::process::ExitCode;

fn main() -> ExitCode {
    let config = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("goa2-server: configuração inválida: {e}");
            return ExitCode::from(2);
        }
    };
    if let Err(e) = config.check_dirs() {
        eprintln!("goa2-server: {e}");
        return ExitCode::from(2);
    }
    goa2_server::logging::set_level(config.log_level);
    // `GOA2_HYBRID_VALUE_MODEL` o servidor lê (B11b). O modelo compacto e a busca com
    // `search.artifact` ele não porta (diferença de propósito): o `ismcts` joga com a folha de
    // material.
    let learned = goa2_server::config::learned_search_env_set();
    if !learned.is_empty() {
        goa2_server::logging::emit(
            goa2_server::logging::Level::Warning,
            &format!(
                "{} definida(s), mas este servidor não joga a busca com esse modelo aprendido \
                 (o `ismcts` usa a folha de material, e `search.artifact` é recusado com 400)",
                learned.join(", ")
            ),
        );
    }
    // `GOA2_WORKER_THREADS`: no Raspberry Pi, 2.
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
            eprintln!("goa2-server: não consegui iniciar o runtime: {e}");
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
                eprintln!("goa2-server: não consegui abrir {}: {e}", config.bind);
                return ExitCode::FAILURE;
            }
        };
        if let Some(spec) = &config.hybrid_model {
            let ceiling = match config.hybrid_ceiling {
                Some((records, edges)) => format!("{records} registros e {edges} arestas"),
                None => "o da própria rede".to_string(),
            };
            goa2_server::live::info(&format!(
                "folha hybrid ligada ({spec}); teto de entrada: {ceiling}"
            ));
        }
        goa2_server::live::info(&format!("ouvindo em {}", config.bind));
        // A limpeza do disco (partidas paradas, não abertas, replays vencidos).
        registry.spawn_sweeper(goa2_server::registry::SWEEP_EVERY);
        let shutdown = async {
            let _ = tokio::signal::ctrl_c().await;
        };
        // Com o endereço de quem conectou: o limite de criação é por IP.
        let service = goa2_server::app(registry)
            .into_make_service_with_connect_info::<std::net::SocketAddr>();
        match axum::serve(listener, service)
            .with_graceful_shutdown(shutdown)
            .await
        {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("goa2-server: erro no servidor: {e}");
                ExitCode::FAILURE
            }
        }
    })
}
