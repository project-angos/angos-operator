mod credential_provider;
mod credentials;
// kube-derive takes one `printcolumn(...)` per column, which clippy reads as
// the same attribute repeated.
#[allow(clippy::duplicated_attributes)]
mod crd;
mod leader;
mod metrics;
mod registry;
mod render;
mod workloads;

use std::sync::Arc;

use kube::api::Api;
use kube::{Client, CustomResourceExt};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::EnvFilter;

/// `angos-operator crds` prints the CustomResourceDefinitions; `install` is
/// the credential provider's install Job; with no argument it serves metrics,
/// and runs the controllers once it leads, until SIGTERM.
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    match std::env::args().nth(1).as_deref() {
        Some("install") => return credential_provider::install().await,
        Some("crds") => {
            for crd in [
                crd::Registry::crd(),
                crd::Repository::crd(),
                crd::Identity::crd(),
                crd::RepositoryBinding::crd(),
                crd::CredentialProvider::crd(),
            ] {
                println!("---\n{}", serde_json::to_string_pretty(&crd)?);
            }
            return Ok(());
        }
        _ => {}
    }

    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .json()
        .init();

    let client = Client::try_default().await?;
    // The install Jobs of CredentialProviders run in the operator's namespace.
    let namespace = std::env::var("POD_NAMESPACE").unwrap_or_else(|_| "angos-system".to_string());
    let identity = std::env::var("POD_NAME").map_err(|_| "POD_NAME is not set")?;
    tokio::spawn(metrics::serve(TcpListener::bind(("0.0.0.0", 8080)).await?));
    let mut terminate = signal(SignalKind::terminate())?;
    tokio::select! {
        () = leader::acquire(Api::namespaced(client.clone(), &namespace), identity) => {}
        _ = terminate.recv() => return Ok(()),
    }
    let context = Arc::new(registry::Context {
        client: client.clone(),
    });
    tokio::join!(
        registry::run(context),
        credential_provider::run(Arc::new(credential_provider::Context { client, namespace })),
    );
    Ok(())
}
