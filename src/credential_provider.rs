//! Installs the angos kubelet credential provider on nodes, with one Job per
//! node rather than the DaemonSet of angos-kubelet-credential-provider, so
//! nothing stays running on them, and renders the kubelet's
//! CredentialProviderConfig from the Registries it serves.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::Permissions;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use futures::future;
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::rt::TokioExecutor;
use k8s_openapi::api::batch::v1::Job;
use k8s_openapi::api::core::v1::{ConfigMap, Node, Taint, Toleration};
use k8s_openapi::api::rbac::v1::{ClusterRole, ClusterRoleBinding};
use kube::api::{Api, ListParams};
use kube::runtime::controller::{Action, Controller};
use kube::runtime::reflector::ObjectRef;
use kube::runtime::{PredicateConfig, WatchStreamExt, watcher};
use kube::{Client, Resource, ResourceExt};
use serde_json::json;
use tracing::warn;

use crate::crd::{CredentialProvider, CredentialProviderStatus, Registry};
use crate::metrics;
use crate::registry::{self, Error};
use crate::render::{self, DEFAULT_AUDIENCE, DEFAULT_PROVIDER};
use crate::workloads::MANAGER;

const BINARY: &str = "angos-credential-provider";
const DEFAULT_BASE_URL: &str =
    "https://github.com/project-angos/angos-kubelet-credential-provider/releases/download";
const DEFAULT_BIN_DIR: &str = "/var/lib/kubelet/credential-providers";
const MOUNT: &str = "/etc/angos-installer";
const HOST: &str = "/host";
/// On an install Job: the node it installs on, and the install key it brings
/// that node to.
const NODE_ANNOTATION: &str = "angos.dev/node";
const KEY_ANNOTATION: &str = "angos.dev/install-key";
const DEFAULT_INSTALLER: &str = concat!(
    "ghcr.io/project-angos/angos-operator:",
    env!("CARGO_PKG_VERSION")
);

/// `angos-operator install`, an install Job's container: installs the
/// binary, and the kubelet configuration when CONFIG_PATH is set, then
/// restarts the kubelet only if either changed, since the kubelet reads both
/// once at startup. A download failing its checksum leaves the node as it
/// was. Of the node it needs only systemctl, and of its image nothing.
pub async fn install() -> Result<(), Box<dyn std::error::Error>> {
    let var = |name| std::env::var(name).unwrap_or_default();
    let (asset, expected) = match std::env::consts::ARCH {
        "x86_64" => ("angos-credential-provider-linux-amd64", var("SHA256_AMD64")),
        "aarch64" => ("angos-credential-provider-linux-arm64", var("SHA256_ARM64")),
        arch => return Err(format!("unsupported architecture {arch}").into()),
    };
    if expected.is_empty() {
        return Err(format!(
            "no checksum configured for {asset}; refusing to install an unverified binary"
        )
        .into());
    }

    // Host paths, each with its content and mode.
    let mut writes: Vec<(String, Vec<u8>, u32)> = Vec::new();
    let target = format!("{}/{BINARY}", var("BIN_DIR"));
    if !std::fs::read(format!("{HOST}{target}")).is_ok_and(|bytes| sha256(&bytes) == expected) {
        let url = format!("{}/{}/{asset}", var("BASE_URL"), var("VERSION"));
        let binary = download(url).await?;
        let actual = sha256(&binary);
        if actual != expected {
            return Err(format!("{asset} has sha256 {actual}, expected {expected}").into());
        }
        writes.push((target, binary, 0o755));
    }
    let config_path = var("CONFIG_PATH");
    if !config_path.is_empty() {
        let config = std::fs::read(var("CONFIG"))?;
        if std::fs::read(format!("{HOST}{config_path}")).ok().as_ref() != Some(&config) {
            writes.push((config_path, config, 0o644));
        }
    }

    if writes.is_empty() {
        println!("up to date; leaving the kubelet alone");
        return Ok(());
    }
    std::os::unix::fs::chroot(HOST)?;
    std::env::set_current_dir("/")?;
    // Before anything is written: files the kubelet was never restarted for
    // would read as up to date on every later run.
    let unit = systemctl(&["show", "--property=LoadState", "--value", "kubelet"])?;
    if unit != "loaded" {
        return Err(format!("no kubelet unit on this node: LoadState={unit}").into());
    }
    for (path, content, mode) in &writes {
        replace(path, content, *mode)?;
    }
    systemctl(&["restart", "kubelet"])?;
    let paths: Vec<&str> = writes.iter().map(|(path, ..)| path.as_str()).collect();
    println!(
        "installed {} and restarted the kubelet",
        paths.join(" and ")
    );
    Ok(())
}

/// The node's systemctl, run from inside its root, and what it printed.
fn systemctl(args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
    let output = Command::new("systemctl")
        .args(args)
        // A scratch image may run with no PATH at all.
        .env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        )
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "systemctl {}: {}: {}",
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// GitHub answers a release asset with a redirect to its storage.
async fn download(mut url: String) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    use http_body_util::BodyExt;
    let https = HttpsConnectorBuilder::new()
        .with_provider_and_platform_verifier(rustls::crypto::aws_lc_rs::default_provider())?
        .https_or_http()
        .enable_http1()
        .build();
    let client: hyper_util::client::legacy::Client<_, String> =
        hyper_util::client::legacy::Client::builder(TokioExecutor::new()).build(https);
    for _ in 0..10 {
        let response = client.get(url.parse()?).await?;
        let status = response.status();
        if status.is_redirection() {
            url = response
                .headers()
                .get(http::header::LOCATION)
                .ok_or(format!("{url}: {status} without a location"))?
                .to_str()?
                .to_string();
            continue;
        }
        if !status.is_success() {
            return Err(format!("{url}: {status}").into());
        }
        return Ok(response.into_body().collect().await?.to_bytes().to_vec());
    }
    Err(format!("{url}: too many redirects").into())
}

/// Beside the target, then renamed: a pull racing the write never runs half
/// a binary.
fn replace(path: &str, content: &[u8], mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(dir) = Path::new(path).parent() {
        std::fs::create_dir_all(dir)?;
    }
    let new = format!("{path}.new");
    std::fs::write(&new, content)?;
    std::fs::set_permissions(&new, Permissions::from_mode(mode))?;
    std::fs::rename(&new, path)
}

pub struct Context {
    pub client: Client,
    /// Where the install Jobs run: the operator's own namespace.
    pub namespace: String,
}

pub async fn run(context: Arc<Context>) {
    use futures::StreamExt;
    let client = context.client.clone();
    let managed =
        watcher::Config::default().labels(&format!("app.kubernetes.io/managed-by={MANAGER}"));
    // A node that joins, reboots, turns ready, or changes labels or taints
    // may need an install; its heartbeats never do.
    let nodes = watcher(Api::<Node>::all(client.clone()), watcher::Config::default())
        .default_backoff()
        .applied_objects()
        .predicate_filter(node_identity, PredicateConfig::default())
        .filter_map(|node| future::ready(node.ok().map(drop)));
    let controller = Controller::new(
        Api::<CredentialProvider>::all(client.clone()),
        watcher::Config::default(),
    )
    .owns(
        Api::<Job>::namespaced(client.clone(), &context.namespace),
        managed.clone(),
    )
    .owns(
        Api::<ConfigMap>::namespaced(client.clone(), &context.namespace),
        managed,
    )
    .reconcile_all_on(nodes);
    let providers = controller.store();
    // Any Registry may add or remove a host of any provider.
    controller
        .watches(
            Api::<Registry>::all(client),
            watcher::Config::default(),
            move |_| {
                providers
                    .state()
                    .iter()
                    .map(|provider| ObjectRef::from_obj(provider.as_ref()))
                    .collect::<Vec<_>>()
            },
        )
        .shutdown_on_signal()
        .run(
            |provider, context| {
                metrics::measure("credential_provider", reconcile(provider, context))
            },
            error_policy,
            context,
        )
        .for_each(|result| async move {
            if let Err(error) = result {
                warn!(%error, "credential provider reconcile failed");
            }
        })
        .await;
}

fn error_policy(provider: Arc<CredentialProvider>, error: &Error, _: Arc<Context>) -> Action {
    warn!(provider = %provider.name_any(), %error, "retrying");
    Action::requeue(Duration::from_secs(30))
}

async fn reconcile(
    provider: Arc<CredentialProvider>,
    context: Arc<Context>,
) -> Result<Action, Error> {
    let client = &context.client;
    let spec = &provider.spec;
    let name = format!("{BINARY}-{}", provider.name_any());
    let provider_name = spec.provider_name.as_deref().unwrap_or(DEFAULT_PROVIDER);
    let audience = spec.audience.as_deref().unwrap_or(DEFAULT_AUDIENCE);

    let mut hosts: BTreeSet<String> = spec
        .extra_registries
        .iter()
        .map(|host| host.to_lowercase())
        .collect();
    let registries = Api::<Registry>::all(client.clone())
        .list(&ListParams::default())
        .await?;
    for registry in registries {
        let Some(oidc) = &registry.spec.kubernetes_oidc else {
            continue;
        };
        if oidc.provider_name.as_deref().unwrap_or(DEFAULT_PROVIDER) == provider_name
            && oidc.audience.as_deref().unwrap_or(DEFAULT_AUDIENCE) == audience
        {
            hosts.extend(
                registry
                    .spec
                    .hostnames
                    .iter()
                    .map(|host| host.to_lowercase()),
            );
        }
    }
    let hosts: Vec<String> = hosts.into_iter().collect();

    let jobs: Api<Job> = Api::namespaced(client.clone(), &context.namespace);
    let config_maps: Api<ConfigMap> = Api::namespaced(client.clone(), &context.namespace);
    let selector = format!(
        "app.kubernetes.io/instance={},app.kubernetes.io/managed-by={MANAGER}",
        provider.name_any()
    );
    let previous = provider.status.clone().unwrap_or_default();
    let generation = provider.meta().generation;
    let api: Api<CredentialProvider> = Api::all(client.clone());

    // The kubelet refuses a provider matching no image.
    if hosts.is_empty() {
        for job in jobs.list(&ListParams::default().labels(&selector)).await? {
            registry::delete(&jobs, &job.name_any()).await?;
        }
        registry::delete(&config_maps, &name).await?;
        let status = CredentialProviderStatus {
            observed_generation: generation,
            conditions: vec![registry::condition(
                &previous.conditions,
                "Ready",
                false,
                "NoRegistries",
                format!(
                    "no Registry has hostnames and kubernetesOidc with provider {provider_name} and audience {audience}"
                ),
                generation,
            )],
            registries: Vec::new(),
            config_map: None,
            installed: BTreeMap::new(),
        };
        registry::patch_status(&api, provider.as_ref(), provider.status.as_ref(), status).await?;
        return Ok(Action::requeue(Duration::from_secs(300)));
    }

    let config = kubelet_config(provider_name, audience, &hosts);
    let owner = provider
        .controller_owner_ref(&())
        .expect("a reconciled object has a uid");
    let labels = json!({
        "app.kubernetes.io/name": BINARY,
        "app.kubernetes.io/instance": provider.name_any(),
        "app.kubernetes.io/managed-by": MANAGER,
    });
    let config_map: ConfigMap = serde_json::from_value(json!({
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "metadata": { "name": name, "namespace": context.namespace, "labels": labels, "ownerReferences": [owner] },
        "data": { "credential-provider-config.yaml": config },
    }))
    .map_err(|e| Error::Other(e.to_string()))?;
    registry::apply(&config_maps, &config_map).await?;

    // Kubelets may otherwise request tokens only for audiences their pods
    // already mount (ServiceAccountNodeAudienceRestriction).
    let audience_grant: ClusterRole = serde_json::from_value(json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "ClusterRole",
        "metadata": { "name": name, "labels": labels, "ownerReferences": [owner] },
        "rules": [{ "apiGroups": [""], "resources": [audience], "verbs": ["request-serviceaccounts-token-audience"] }],
    }))
    .map_err(|e| Error::Other(e.to_string()))?;
    let audience_binding: ClusterRoleBinding = serde_json::from_value(json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "ClusterRoleBinding",
        "metadata": { "name": name, "labels": labels, "ownerReferences": [owner] },
        "roleRef": { "apiGroup": "rbac.authorization.k8s.io", "kind": "ClusterRole", "name": name },
        "subjects": [{ "apiGroup": "rbac.authorization.k8s.io", "kind": "Group", "name": "system:nodes" }],
    }))
    .map_err(|e| Error::Other(e.to_string()))?;
    registry::apply(&Api::all(client.clone()), &audience_grant).await?;
    registry::apply(&Api::all(client.clone()), &audience_binding).await?;

    let env = BTreeMap::from([
        ("VERSION", spec.version.clone()),
        (
            "SHA256_AMD64",
            spec.checksums.amd64.clone().unwrap_or_default(),
        ),
        (
            "SHA256_ARM64",
            spec.checksums.arm64.clone().unwrap_or_default(),
        ),
        (
            "BASE_URL",
            spec.base_url
                .clone()
                .unwrap_or_else(|| DEFAULT_BASE_URL.to_string()),
        ),
        (
            "BIN_DIR",
            spec.bin_dir
                .clone()
                .unwrap_or_else(|| DEFAULT_BIN_DIR.to_string()),
        ),
        ("CONFIG_PATH", spec.config_path.clone().unwrap_or_default()),
        ("CONFIG", format!("{MOUNT}/credential-provider-config.yaml")),
    ]);
    let env: Vec<_> = env
        .into_iter()
        .map(|(name, value)| json!({ "name": name, "value": value }))
        .collect();
    let installer = spec.installer_image.as_deref().unwrap_or(DEFAULT_INSTALLER);
    let tolerations = spec.tolerations.clone().unwrap_or_else(|| {
        vec![Toleration {
            operator: Some("Exists".to_string()),
            ..Default::default()
        }]
    });
    // What an install leaves on a node. A node's key adds its boot, so a
    // reimaged node installs again, and a rebooted one costs a checksum.
    let install = render::digest(json!([config, env, installer]).to_string().as_bytes());
    let targets: BTreeMap<String, String> = Api::<Node>::all(client.clone())
        .list(&ListParams::default())
        .await?
        .into_iter()
        .filter(|node| {
            ready(node)
                && spec
                    .node_selector
                    .iter()
                    .all(|(key, value)| node.labels().get(key) == Some(value))
                && tolerated(
                    &tolerations,
                    node.spec
                        .as_ref()
                        .and_then(|spec| spec.taints.as_deref())
                        .unwrap_or_default(),
                )
        })
        .map(|node| {
            let key = render::digest(format!("{install}/{}", boot_id(&node)).as_bytes());
            (node.name_any(), key)
        })
        .collect();

    let mut installed: BTreeMap<String, String> = previous
        .installed
        .into_iter()
        .filter(|(node, _)| targets.contains_key(node))
        .collect();
    let mut active = 0;
    let mut kept = BTreeSet::new();
    let mut failures = Vec::new();
    for job in jobs.list(&ListParams::default().labels(&selector)).await? {
        let job_name = job.name_any();
        let node = job
            .annotations()
            .get(NODE_ANNOTATION)
            .cloned()
            .unwrap_or_default();
        let key = job
            .annotations()
            .get(KEY_ANNOTATION)
            .cloned()
            .unwrap_or_default();
        let wanted = targets.get(&node) == Some(&key);
        let job_status = job.status.unwrap_or_default();
        let succeeded = job_status.succeeded.unwrap_or_default() > 0;
        let failed = job_status
            .conditions
            .iter()
            .flatten()
            .any(|condition| condition.type_ == "Failed" && condition.status == "True");
        if !succeeded && !failed {
            // Never cut an install short, even a stale one: it may have
            // written its files and not yet restarted the kubelet.
            active += 1;
            kept.insert(job_name);
        } else if failed && wanted {
            // Kept for its logs; its TTL removes it, and the install is retried.
            failures.push(format!("{node} (Job {}/{job_name})", context.namespace));
            kept.insert(job_name);
        } else {
            if succeeded && wanted {
                installed.insert(node, key);
            }
            registry::delete(&jobs, &job_name).await?;
        }
    }
    let volumes = json!([
        { "name": "host", "hostPath": { "path": "/" } },
        { "name": "installer", "configMap": { "name": name } },
    ]);
    for (node, key) in &targets {
        let job_name = format!(
            "{BINARY}-{}",
            render::digest(format!("{}/{node}/{key}", provider.name_any()).as_bytes())
        );
        // One kubelet restart at a time.
        if installed.get(node) == Some(key) || kept.contains(&job_name) || active > 0 {
            continue;
        }
        let job: Job = serde_json::from_value(json!({
            "apiVersion": "batch/v1",
            "kind": "Job",
            "metadata": {
                "name": job_name, "namespace": context.namespace, "labels": labels, "ownerReferences": [owner],
                "annotations": { NODE_ANNOTATION: node, KEY_ANNOTATION: key },
            },
            "spec": {
                "backoffLimit": 3,
                // A node gone mid-install fails its Job rather than holding up every other.
                "activeDeadlineSeconds": 600,
                "ttlSecondsAfterFinished": 3600,
                "template": {
                    "metadata": { "labels": labels },
                    "spec": {
                        "restartPolicy": "Never",
                        "priorityClassName": "system-node-critical",
                        "automountServiceAccountToken": false,
                        // systemd refuses a caller whose PID it cannot see.
                        "hostPID": true,
                        "affinity": { "nodeAffinity": { "requiredDuringSchedulingIgnoredDuringExecution": {
                            "nodeSelectorTerms": [{ "matchFields": [{ "key": "metadata.name", "operator": "In", "values": [node] }] }],
                        } } },
                        "tolerations": tolerations,
                        "containers": [{
                            "name": "install",
                            "image": installer,
                            "args": ["install"],
                            "env": env,
                            // Writes into the kubelet's directories and restarts the host unit.
                            "securityContext": { "privileged": true, "runAsUser": 0, "runAsNonRoot": false },
                            "volumeMounts": [
                                { "name": "host", "mountPath": "/host" },
                                { "name": "installer", "mountPath": MOUNT, "readOnly": true },
                            ],
                        }],
                        "volumes": volumes,
                    },
                },
            },
        }))
        .map_err(|e| Error::Other(e.to_string()))?;
        registry::apply(&jobs, &job).await?;
        active += 1;
    }

    let current = targets
        .iter()
        .filter(|(node, key)| installed.get(*node) == Some(*key))
        .count();
    let (ready, reason) = match () {
        () if targets.is_empty() => (false, "NoNodes"),
        () if !failures.is_empty() => (false, "InstallFailed"),
        () if current == targets.len() => (true, "Installed"),
        () => (false, "Installing"),
    };
    let mut message = format!("installed on {current} of {} nodes", targets.len());
    if !failures.is_empty() {
        message.push_str(&format!("; failed on {}", failures.join(", ")));
    }
    let status = CredentialProviderStatus {
        observed_generation: generation,
        conditions: vec![registry::condition(
            &previous.conditions,
            "Ready",
            ready,
            reason,
            message,
            generation,
        )],
        registries: hosts,
        config_map: Some(format!("{}/{name}", context.namespace)),
        installed,
    };
    registry::patch_status(&api, provider.as_ref(), provider.status.as_ref(), status).await?;
    Ok(Action::requeue(Duration::from_secs(300)))
}

/// What decides whether a node needs an install.
fn node_identity(node: &Node) -> Option<u64> {
    let taints = node.spec.as_ref().and_then(|spec| spec.taints.as_ref());
    let identity = json!([boot_id(node), ready(node), node.labels(), taints]).to_string();
    let mut hasher = DefaultHasher::new();
    identity.hash(&mut hasher);
    Some(hasher.finish())
}

/// A node that is not ready would hold an install, and every one after it,
/// until it came back.
fn ready(node: &Node) -> bool {
    node.status
        .as_ref()
        .and_then(|status| status.conditions.as_ref())
        .into_iter()
        .flatten()
        .any(|condition| condition.type_ == "Ready" && condition.status == "True")
}

fn boot_id(node: &Node) -> &str {
    node.status
        .as_ref()
        .and_then(|status| status.node_info.as_ref())
        .map_or("", |info| info.boot_id.as_str())
}

/// Whether a pod with `tolerations` may run on a node with `taints`, as the
/// scheduler decides it: a node it may not run on is skipped, rather than
/// holding an install that never starts.
fn tolerated(tolerations: &[Toleration], taints: &[Taint]) -> bool {
    let matches = |toleration: &Toleration, taint: &Taint| {
        let effect = toleration.effect.as_deref().unwrap_or_default();
        let key = toleration.key.as_deref().unwrap_or_default();
        (effect.is_empty() || effect == taint.effect)
            && match toleration.operator.as_deref() {
                Some("Exists") => key.is_empty() || key == taint.key,
                _ => {
                    key == taint.key
                        && toleration.value.as_deref().unwrap_or_default()
                            == taint.value.as_deref().unwrap_or_default()
                }
            }
    };
    taints
        .iter()
        .filter(|taint| taint.effect != "PreferNoSchedule")
        .all(|taint| {
            tolerations
                .iter()
                .any(|toleration| matches(toleration, taint))
        })
}

/// The kubelet's CredentialProviderConfig: one entry, since the kubelet
/// requires unique provider names, handing the pod's token to these hosts only.
fn kubelet_config(provider: &str, audience: &str, hosts: &[String]) -> String {
    let quote = |value: &str| json!(value).to_string();
    let matches: Vec<String> = hosts.iter().map(|host| quote(host)).collect();
    let mut args = vec![quote("--provider"), quote(provider)];
    for host in hosts {
        args.extend([quote("--registry"), quote(host)]);
    }
    format!(
        "apiVersion: kubelet.config.k8s.io/v1
kind: CredentialProviderConfig
providers:
  - name: {BINARY}
    matchImages: [{}]
    defaultCacheDuration: \"0s\"
    apiVersion: credentialprovider.kubelet.k8s.io/v1
    args: [{}]
    tokenAttributes:
      serviceAccountTokenAudience: {}
      cacheType: Token
      requireServiceAccount: true
",
        matches.join(", "),
        args.join(", "),
        quote(audience),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_install_replaces_the_file_whole_with_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            sha256(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let dir = std::env::temp_dir().join(format!("angos-install-{}", std::process::id()));
        let path = dir.join("bin/angos-credential-provider");
        let path = path.to_str().unwrap();
        replace(path, b"old", 0o644).unwrap();
        replace(path, b"new", 0o755).unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"new");
        let mode = std::fs::metadata(path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert!(!std::path::Path::new(&format!("{path}.new")).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_node_is_skipped_unless_its_taints_are_tolerated() {
        let taint = |key: &str, effect: &str| Taint {
            key: key.into(),
            effect: effect.into(),
            ..Default::default()
        };
        let exists = |key: Option<&str>, effect: Option<&str>| Toleration {
            key: key.map(Into::into),
            operator: Some("Exists".into()),
            effect: effect.map(Into::into),
            ..Default::default()
        };
        let gpu = [taint("gpu", "NoSchedule")];
        // The default tolerates every taint.
        assert!(tolerated(&[exists(None, None)], &gpu));
        assert!(tolerated(&[], &[taint("gpu", "PreferNoSchedule")]));
        assert!(!tolerated(&[], &gpu));
        assert!(tolerated(&[exists(Some("gpu"), Some("NoSchedule"))], &gpu));
        assert!(!tolerated(&[exists(Some("gpu"), Some("NoExecute"))], &gpu));
        let equal = Toleration {
            key: Some("gpu".into()),
            value: Some("a100".into()),
            ..Default::default()
        };
        assert!(!tolerated(&[equal], &gpu), "the taint has no value");
    }

    #[test]
    fn the_kubelet_config_hands_the_token_to_the_listed_hosts_only() {
        let config = kubelet_config(
            "kube",
            "angos",
            &["cr.example.com".into(), "localhost:30500".into()],
        );
        assert!(
            config.contains(r#"matchImages: ["cr.example.com", "localhost:30500"]"#),
            "{config}"
        );
        assert!(config.contains(r#"args: ["--provider", "kube", "--registry", "cr.example.com", "--registry", "localhost:30500"]"#), "{config}");
        assert!(
            config.contains(r#"serviceAccountTokenAudience: "angos""#),
            "{config}"
        );
    }
}
