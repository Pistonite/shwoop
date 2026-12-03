use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use actix_files::Files as FilesService;
use actix_web::middleware::Logger;
use actix_web::web::{self, Data as WebData};
use actix_web::{App, HttpServer};
use cu::pre::*;

use crate::server::SessionMgr;
use crate::server::handler::{self, ServerState};
use crate::server::inject::InjectHotReloadMiddleware;

pub fn start(
    port: u16,
    raw: bool,
    local_only: bool,
    sessions: Arc<SessionMgr>,
    serve_path: PathBuf,
) -> cu::Result<JoinHandle<cu::Result<()>>> {
    cu::debug!("starting http server on port {port}");
    let (send, recv) = oneshot::channel();
    let handle = thread::spawn(move || {
        let signal = Arc::new(Mutex::new(Some(send)));
        let result = {
            let signal = signal.clone();
            actix_web::rt::System::new().block_on(async move {
                run_server(port, raw, local_only, sessions, serve_path, signal).await
            })
        };
        let mut signal = match signal.lock() {
            Err(s) => {
                // the actix runtime panicked. recovering is safe because the actix runtime
                // never touches signal
                s.into_inner()
            }
            Ok(s) => s,
        };
        // if failed to start, send the signal
        if let Some(send) = signal.take() {
            let _ = send.send(false);
        }
        result
    });
    cu::debug!("waiting for http server to start...");
    let Ok(start_ok) = recv.recv() else {
        cu::bail!("server thread did not respond");
    };
    cu::debug!("http server started successfully: {start_ok}");
    if !start_ok {
        let result = match handle.join() {
            Err(e) => {
                let info = cu::best_effort_panic_info(&e);
                cu::bail!("server thread panicked: {info}");
            }
            Ok(x) => x,
        };
        match result {
            Ok(_) => {
                cu::bail!("unexpected: http server started successfully but sent an error signal");
            }
            Err(e) => {
                return Err(e);
            }
        }
    }

    Ok(handle)
}

async fn run_server(
    port: u16,
    raw: bool,
    local_only: bool,
    sessions: Arc<SessionMgr>,
    serve_path: PathBuf,
    start_signal: Arc<Mutex<Option<oneshot::Sender<bool>>>>,
) -> cu::Result<()> {
    let is_file = serve_path.is_file();
    let num_cpus = thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1);
    // don't need that many workers - use 25% of threads and at most 4
    // 4 threads -> 1 worker
    // 8 threads -> 2 workers
    // 16 threads -> 4 workers
    let num_workers = (num_cpus / 4 + 1).min(4);
    let state = WebData::new(ServerState {
        sessions,
        path: serve_path,
    });

    // skip formatting so it's not too vertical
    #[rustfmt::skip]
    let server = HttpServer::new(move || {
        let state = state.clone();

        App::new().app_data(state.clone())

            // websocket route
            .route("/",
                web::get().guard(handler::websocket_guard()).to(handler::websocket))

            // hot-reload client JS
            .route(handler::js_source_path(), web::get().to(handler::js_source))
            .route(handler::js_sourcemap_path(), web::get().to(handler::js_sourcemap))

            // main file server
            .configure(move |cfg| {
                if is_file {
                    cfg.route("/",
                        web::get().to(handler::single_file)
                            .wrap(InjectHotReloadMiddleware { raw, path: state.path.clone() }),
                    );
                } else {
                    cfg.service(
                        web::scope("")
                            .service(
                                FilesService::new("/", &state.path)
                                    // .show_files_listing()
                                    .index_file("index.html")
                                    .redirect_to_slash_directory()
                                    .prefer_utf8(true),
                            )
                            .wrap(InjectHotReloadMiddleware{raw, path: state.path.clone()})
                    );
                }
            })
            .wrap(Logger::new("%s - %r").log_level(log::Level::Debug))
    })
    .workers(num_workers)
    .bind((if local_only { "127.0.0.1" } else { "0.0.0.0" }, port));

    let server = cu::check!(server, "failed to bind to port")?;

    // send the start signal now the server is going to run
    {
        let mut start_signal = start_signal
            .lock()
            .expect("failed to lock server start signal");
        let start_signal = cu::check!(start_signal.take(), "unexpected: start signal not found")?;
        if start_signal.send(true).is_err() {
            cu::bail!("already shutting down");
        }
    }

    server.run().await?;
    Ok(())
}
