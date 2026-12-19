mod credentials;
// kube-derive takes one `printcolumn(...)` per column, which clippy reads as
// the same attribute repeated.
#[allow(clippy::duplicated_attributes)]
mod crd;
mod registry;
mod render;
mod workloads;

use std::sync::Arc;

use kube::{Client, CustomResourceExt};
use tracing_subscriber::EnvFilter;

/// `angos-operator crds` prints the CustomResourceDefinitions; with no
/// argument it runs the controller until SIGTERM.
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if let Some("crds") = std::env::args().nth(1).as_deref() {
        for crd in [
            crd::Registry::crd(),
            crd::Repository::crd(),
            crd::Identity::crd(),
            crd::CredentialProvider::crd(),
        ] {
            println!("---\n{}", serde_json::to_string_pretty(&crd)?);
        }
        return Ok(());
    }

    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .json()
        .init();

    let client = Client::try_default().await?;
    registry::run(Arc::new(registry::Context { client })).await;
    Ok(())
}
