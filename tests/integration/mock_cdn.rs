// SPDX-License-Identifier: MIT
//! Records every request it receives, standing in for any CDN's purge API.

use std::sync::{Arc, Mutex};

use actix_web::{App, HttpRequest, HttpResponse, HttpServer, web};

#[derive(Debug, Clone)]
pub struct Hit {
    pub method: String,
    pub path: String,
    pub query: String,
    pub auth: Option<String>,
    pub accesskey: Option<String>,
    pub body: String,
}

#[derive(Default)]
pub struct CdnState {
    pub hits: Mutex<Vec<Hit>>,
}

async fn record(req: HttpRequest, body: web::Bytes, st: web::Data<Arc<CdnState>>) -> HttpResponse {
    let h = |n: &str| {
        req.headers()
            .get(n)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    st.hits.lock().unwrap().push(Hit {
        method: req.method().to_string(),
        path: req.path().to_string(),
        query: req.query_string().to_string(),
        auth: h("authorization"),
        accesskey: h("accesskey"),
        body: String::from_utf8_lossy(&body).into_owned(),
    });
    HttpResponse::Ok().json(serde_json::json!({ "success": true }))
}

/// Start on its own thread; returns (base URL, state).
pub fn start() -> (String, Arc<CdnState>) {
    let state = Arc::new(CdnState::default());
    let (tx, rx) = std::sync::mpsc::channel();
    let st = state.clone();
    std::thread::spawn(move || {
        actix_web::rt::System::new().block_on(async move {
            let srv = HttpServer::new(move || {
                App::new()
                    .app_data(web::Data::new(st.clone()))
                    .default_service(web::to(record))
            })
            .workers(1)
            .bind("127.0.0.1:0")
            .unwrap();
            tx.send(format!("http://{}", srv.addrs()[0])).ok();
            let _ = srv.run().await;
        });
    });
    (rx.recv().unwrap(), state)
}
