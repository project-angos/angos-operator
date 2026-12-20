//! Prometheus metrics and the probes, served on port 8080 by every replica,
//! leader or not.

use std::convert::Infallible;
use std::sync::LazyLock;
use std::time::Duration;

use http::header::CONTENT_TYPE;
use http::{Request, Response, StatusCode};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use prometheus::{HistogramVec, IntCounterVec, IntGauge, TextEncoder};
use tokio::net::TcpListener;
use tracing::{debug, warn};

static RECONCILES: LazyLock<IntCounterVec> = LazyLock::new(|| {
    prometheus::register_int_counter_vec!(
        "angos_operator_reconciles_total",
        "Reconciles, by controller and result.",
        &["controller", "result"]
    )
    .expect("registered once")
});

static RECONCILE_DURATION: LazyLock<HistogramVec> = LazyLock::new(|| {
    prometheus::register_histogram_vec!(
        "angos_operator_reconcile_duration_seconds",
        "How long reconciles take, by controller.",
        &["controller"]
    )
    .expect("registered once")
});

pub static LEADER: LazyLock<IntGauge> = LazyLock::new(|| {
    prometheus::register_int_gauge!(
        "angos_operator_leader",
        "1 while this replica holds the leader Lease, 0 otherwise."
    )
    .expect("registered once")
});

/// Counts and times one reconcile of `controller`.
pub async fn measure<T, E>(
    controller: &'static str,
    reconcile: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    let timer = RECONCILE_DURATION
        .with_label_values(&[controller])
        .start_timer();
    let result = reconcile.await;
    timer.observe_duration();
    let outcome = if result.is_ok() { "success" } else { "error" };
    RECONCILES.with_label_values(&[controller, outcome]).inc();
    result
}

/// Answers `/metrics`, `/healthz` and `/readyz` on `listener`.
pub async fn serve(listener: TcpListener) {
    // A standby reports 0 rather than nothing.
    LazyLock::force(&LEADER);
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(error) => {
                warn!(%error, "accepting a metrics connection");
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
        };
        tokio::spawn(async move {
            let service = service_fn(|request: Request<Incoming>| async move {
                Ok::<_, Infallible>(respond(request.uri().path()))
            });
            if let Err(error) = http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await
            {
                debug!(%error, "metrics connection");
            }
        });
    }
}

fn respond(path: &str) -> Response<String> {
    match path {
        "/metrics" => Response::builder()
            .header(CONTENT_TYPE, prometheus::TEXT_FORMAT)
            .body(
                TextEncoder::new()
                    .encode_to_string(&prometheus::gather())
                    .expect("gather leaves out empty families"),
            ),
        // Neither depends on leading, or a standby would never be ready.
        "/healthz" | "/readyz" => Response::builder().body("ok\n".to_string()),
        _ => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(String::new()),
    }
    .expect("a valid response")
}
