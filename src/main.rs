// kube-derive takes one `printcolumn(...)` per column, which clippy reads as
// the same attribute repeated.
#[allow(clippy::duplicated_attributes)]
mod crd;

use kube::CustomResourceExt;

/// `angos-operator crds` prints the CustomResourceDefinitions.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    match std::env::args().nth(1).as_deref() {
        Some("crds") => {
            for crd in [
                crd::Registry::crd(),
                crd::Repository::crd(),
                crd::Identity::crd(),
                crd::CredentialProvider::crd(),
            ] {
                println!("---\n{}", serde_json::to_string_pretty(&crd)?);
            }
            Ok(())
        }
        _ => Err("usage: angos-operator crds".into()),
    }
}
