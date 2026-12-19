//! The Kubernetes objects of a Registry, built as JSON close to the YAML they
//! read as, and typed on the way out.

use std::collections::BTreeMap;

use k8s_openapi::ByteString;
use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::api::batch::v1::CronJob;
use k8s_openapi::api::core::v1::{
    ConfigMap, PersistentVolumeClaim, Secret, Service, ServiceAccount,
};
use k8s_openapi::api::rbac::v1::{ClusterRoleBinding, Role, RoleBinding};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::OwnerReference;
use kube::{Resource, ResourceExt};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::crd::{ClientAuth, Engine, MaintenanceJob, Registry, WorkerPool};
use crate::render::{self, Claim, DATA_DIR, PORT, SCANNER_PORT};

pub const MANAGER: &str = "angos-operator";
pub const REGISTRY_LABEL: &str = "angos.dev/registry";
/// The label angos' `configmap-selector:` matches, valued with the Registry name.
pub const CONFIG_LABEL: &str = "angos.dev/config";
pub const CLAIMS_ANNOTATION: &str = "angos.dev/claims";
const RESTART_ANNOTATION: &str = "angos.dev/restart-hash";
const DEFAULT_IMAGE: &str = "ghcr.io/project-angos/angos:1.14.0";
const UID: i64 = 65532;

/// Selects what the operator made for one Registry.
pub fn selector(registry: &str) -> String {
    format!("{REGISTRY_LABEL}={registry},app.kubernetes.io/managed-by={MANAGER}")
}

fn labels(registry: &str, component: &str) -> Value {
    json!({
        "app.kubernetes.io/name": "angos",
        "app.kubernetes.io/instance": registry,
        "app.kubernetes.io/component": component,
        "app.kubernetes.io/managed-by": MANAGER,
        REGISTRY_LABEL: registry,
    })
}

fn owner(registry: &Registry) -> OwnerReference {
    registry
        .controller_owner_ref(&())
        .expect("a Registry read from the API has a name and uid")
}

fn meta(registry: &Registry, name: &str, component: &str) -> Value {
    json!({
        "name": name,
        "namespace": registry.namespace(),
        "labels": labels(&registry.name_any(), component),
        "ownerReferences": [owner(registry)],
    })
}

fn typed<T: DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value)
        .unwrap_or_else(|e| panic!("a built object does not match its type: {e}"))
}

fn image(registry: &Registry) -> &str {
    registry.spec.image.as_deref().unwrap_or(DEFAULT_IMAGE)
}

fn fs_storage(registry: &Registry) -> bool {
    registry
        .spec
        .storage
        .as_ref()
        .is_some_and(|storage| storage.fs.is_some())
}

pub fn data_claim(registry: &Registry) -> String {
    format!("{}-data", registry.name_any())
}

pub fn scanner_name(registry: &str) -> String {
    format!("{registry}-scanner")
}

pub fn scanner_config_name(registry: &str) -> String {
    format!("{registry}-scanner-config")
}

pub fn worker_name(registry: &str, pool: &WorkerPool) -> String {
    format!("{registry}-worker-{}", pool.name)
}

/// The container running angos with the merged configuration of every
/// ConfigMap labelled for this Registry.
fn angos(registry: &Registry, name: &str, args: &[&str], resources: Option<&Value>) -> Value {
    let mut all = vec![
        "-c".to_string(),
        format!("configmap-selector:{CONFIG_LABEL}={}", registry.name_any()),
    ];
    all.extend(args.iter().map(ToString::to_string));
    let mut container = json!({
        "name": name,
        "image": image(registry),
        "args": all,
        "env": [{ "name": "RUST_LOG", "value": registry.spec.log_level.as_deref().unwrap_or("info") }],
        "securityContext": container_security(),
    });
    if let Some(policy) = &registry.spec.image_pull_policy {
        container["imagePullPolicy"] = json!(policy);
    }
    if let Some(resources) = resources {
        container["resources"] = resources.clone();
    }
    if fs_storage(registry) {
        container["volumeMounts"] = json!([{ "name": "data", "mountPath": DATA_DIR }]);
    }
    container
}

fn container_security() -> Value {
    json!({ "allowPrivilegeEscalation": false, "readOnlyRootFilesystem": true, "capabilities": { "drop": ["ALL"] } })
}

/// A pod template with the Registry's scheduling settings. A pod other than
/// a server pod that mounts a filesystem store runs beside a server pod, so
/// a ReadWriteOnce volume serves both.
fn pod(
    registry: &Registry,
    component: &str,
    account: &str,
    containers: Value,
    mut volumes: Vec<Value>,
    restart: Option<&str>,
) -> Value {
    let settings = registry.spec.pod.clone().unwrap_or_default();
    let mut labels = labels(&registry.name_any(), component);
    for (key, value) in &settings.labels {
        labels[key] = json!(value);
    }
    let mut annotations = json!(settings.annotations);
    if let Some(restart) = restart {
        annotations[RESTART_ANNOTATION] = json!(restart);
    }
    let shares_volume = fs_storage(registry) && component != "server" && component != "scanner";
    if fs_storage(registry) && component != "scanner" {
        volumes.push(json!({ "name": "data", "persistentVolumeClaim": { "claimName": data_claim(registry) } }));
    }
    let mut spec = json!({
        "serviceAccountName": account,
        "securityContext": {
            "runAsNonRoot": true, "runAsUser": UID, "runAsGroup": UID, "fsGroup": UID,
            "seccompProfile": { "type": "RuntimeDefault" },
        },
        "containers": containers,
        "volumes": volumes,
        "nodeSelector": settings.node_selector,
        "tolerations": settings.tolerations,
        "imagePullSecrets": settings.image_pull_secrets.iter().map(|name| json!({ "name": name })).collect::<Vec<_>>(),
    });
    if let Some(class) = &settings.priority_class_name {
        spec["priorityClassName"] = json!(class);
    }
    match settings.affinity {
        Some(affinity) => spec["affinity"] = json!(affinity),
        None if shares_volume => {
            spec["affinity"] = json!({ "podAffinity": { "requiredDuringSchedulingIgnoredDuringExecution": [{
                "labelSelector": { "matchLabels": {
                    "app.kubernetes.io/component": "server",
                    REGISTRY_LABEL: registry.name_any(),
                } },
                "topologyKey": "kubernetes.io/hostname",
            }] } });
        }
        None => {}
    }
    json!({ "metadata": { "labels": labels, "annotations": annotations }, "spec": spec })
}

fn selector_labels(registry: &Registry, component: &str) -> Value {
    json!({ "app.kubernetes.io/component": component, REGISTRY_LABEL: registry.name_any() })
}

pub fn server(registry: &Registry, restart: &str) -> Deployment {
    let name = registry.name_any();
    let tls = registry.spec.tls.as_ref();
    let probe = |path: &str| match tls.and_then(|tls| tls.client_auth) {
        // The kubelet presents no client certificate.
        Some(ClientAuth::Required) => {
            json!({ "tcpSocket": { "port": "http" }, "periodSeconds": 5 })
        }
        _ => {
            json!({ "httpGet": { "path": path, "port": "http", "scheme": if tls.is_some() { "HTTPS" } else { "HTTP" } }, "periodSeconds": 5 })
        }
    };
    let resources = registry
        .spec
        .resources
        .as_ref()
        .map(|resources| json!(resources));
    let mut container = angos(registry, "angos", &["server"], resources.as_ref());
    container["ports"] = json!([{ "name": "http", "containerPort": PORT }]);
    container["livenessProbe"] = probe("/healthz");
    container["readinessProbe"] = probe("/readyz");
    // A filesystem store is usually ReadWriteOnce: a surge pod on another
    // node could never attach it.
    let strategy = if fs_storage(registry) {
        "Recreate"
    } else {
        "RollingUpdate"
    };
    typed(json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": meta(registry, &name, "server"),
        "spec": {
            "replicas": registry.spec.replicas.unwrap_or(1),
            "strategy": { "type": strategy },
            "selector": { "matchLabels": selector_labels(registry, "server") },
            "template": pod(registry, "server", &name, json!([container]), vec![], Some(restart)),
        },
    }))
}

pub fn service(registry: &Registry) -> Service {
    let name = registry.name_any();
    let settings = registry.spec.service.clone().unwrap_or_default();
    let mut port = json!({ "name": "http", "port": PORT, "targetPort": "http" });
    if let Some(node_port) = settings.node_port {
        port["nodePort"] = json!(node_port);
    }
    let mut metadata = meta(registry, &name, "server");
    metadata["annotations"] = json!(settings.annotations);
    typed(json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": metadata,
        "spec": {
            "type": settings.type_.as_deref().unwrap_or("ClusterIP"),
            "selector": selector_labels(registry, "server"),
            "ports": [port],
        },
    }))
}

pub fn data(registry: &Registry) -> Option<PersistentVolumeClaim> {
    let fs = registry.spec.storage.as_ref()?.fs.as_ref()?;
    let modes = if fs.access_modes.is_empty() {
        vec!["ReadWriteOnce".to_string()]
    } else {
        fs.access_modes.clone()
    };
    let mut metadata = meta(registry, &data_claim(registry), "server");
    // Kept when the Registry goes, as a StatefulSet keeps its volumes.
    metadata.as_object_mut()?.remove("ownerReferences");
    let mut spec =
        json!({ "accessModes": modes, "resources": { "requests": { "storage": fs.size } } });
    if let Some(class) = &fs.storage_class_name {
        spec["storageClassName"] = json!(class);
    }
    Some(typed(
        json!({ "apiVersion": "v1", "kind": "PersistentVolumeClaim", "metadata": metadata, "spec": spec }),
    ))
}

pub fn worker(registry: &Registry, pool: &WorkerPool, restart: &str) -> Deployment {
    let name = worker_name(&registry.name_any(), pool);
    let mut args = vec!["worker".to_string()];
    for queue in &pool.queues {
        args.extend(["--queue".to_string(), queue.as_str().to_string()]);
    }
    if let Some(interval) = &pool.poll_interval {
        args.extend(["--poll-interval".to_string(), interval.clone()]);
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let resources = pool.resources.as_ref().map(|resources| json!(resources));
    let container = angos(registry, "worker", &args, resources.as_ref());
    let component = format!("worker-{}", pool.name);
    let mut spec = json!({
        "selector": { "matchLabels": selector_labels(registry, &component) },
        "template": pod(registry, &component, &registry.name_any(), json!([container]), vec![], Some(restart)),
    });
    // Under autoscaling, KEDA owns the replica count.
    if pool.autoscaling.is_none() {
        spec["replicas"] = json!(pool.replicas.unwrap_or(1));
    }
    typed(
        json!({ "apiVersion": "apps/v1", "kind": "Deployment", "metadata": meta(registry, &name, &component), "spec": spec }),
    )
}

/// A KEDA ScaledObject on the pending-jobs gauge of the pool's queues.
pub fn scaled_object(registry: &Registry, pool: &WorkerPool) -> Option<Value> {
    let scaling = pool.autoscaling.as_ref()?;
    let name = worker_name(&registry.name_any(), pool);
    let queues = if pool.queues.is_empty() {
        ".*".to_string()
    } else {
        pool.queues
            .iter()
            .map(|queue| queue.as_str())
            .collect::<Vec<_>>()
            .join("|")
    };
    let query = scaling.query.clone().unwrap_or_else(|| {
        format!(
            "sum(angos_job_queue_pending{{namespace=\"{}\",queue=~\"{queues}\"}})",
            registry.namespace().unwrap_or_default()
        )
    });
    Some(json!({
        "apiVersion": "keda.sh/v1alpha1",
        "kind": "ScaledObject",
        "metadata": meta(registry, &name, &format!("worker-{}", pool.name)),
        "spec": {
            "scaleTargetRef": { "name": name },
            "minReplicaCount": scaling.min_replicas.unwrap_or(0),
            "maxReplicaCount": scaling.max_replicas,
            "triggers": [{ "type": "prometheus", "metadata": {
                "serverAddress": scaling.prometheus_address,
                "query": query,
                "threshold": scaling.threshold.unwrap_or(10).to_string(),
            } }],
        },
    }))
}

pub fn scanner(registry: &Registry) -> Option<(Deployment, Service, ConfigMap)> {
    let scanner = registry.spec.scanner.as_ref()?;
    let registry_name = registry.name_any();
    let name = scanner_name(&registry_name);
    let config = scanner_config_name(&registry_name);
    let image = scanner
        .image
        .clone()
        .unwrap_or_else(|| match scanner.engine {
            Engine::Grype => "anchore/grype:latest".to_string(),
            Engine::Trivy => "aquasec/trivy:latest".to_string(),
        });
    let mut container = json!({
        "name": "scanner",
        "image": self::image(registry),
        "args": ["-c", format!("configmap:{config}/config.toml"), "scanner", scanner.engine.as_str()],
        "env": [
            { "name": "RUST_LOG", "value": registry.spec.log_level.as_deref().unwrap_or("info") },
            // Both the grype image (/grype) and the trivy one (/usr/local/bin/trivy).
            { "name": "PATH", "value": "/opt/scanner:/opt/scanner/usr/local/bin" },
            { "name": "XDG_CACHE_HOME", "value": "/tmp" },
        ],
        "ports": [{ "name": "scan", "containerPort": SCANNER_PORT }],
        "readinessProbe": { "tcpSocket": { "port": "scan" }, "periodSeconds": 10 },
        "securityContext": container_security(),
        "volumeMounts": [
            { "name": "scanner", "mountPath": "/opt/scanner", "readOnly": true },
            { "name": "tmp", "mountPath": "/tmp" },
        ],
    });
    if let Some(resources) = &scanner.resources {
        container["resources"] = json!(resources);
    }
    let volumes = vec![
        json!({ "name": "scanner", "image": { "reference": image } }),
        // The scanner database, about 2 GB for grype.
        json!({ "name": "tmp", "emptyDir": {} }),
    ];
    let deployment = typed(json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": meta(registry, &name, "scanner"),
        "spec": {
            "replicas": scanner.replicas.unwrap_or(1),
            "selector": { "matchLabels": selector_labels(registry, "scanner") },
            "template": pod(registry, "scanner", &name, json!([container]), volumes, None),
        },
    }));
    let service = typed(json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": meta(registry, &name, "scanner"),
        "spec": {
            "selector": selector_labels(registry, "scanner"),
            "ports": [{ "name": "scan", "port": SCANNER_PORT, "targetPort": "scan" }],
        },
    }));
    let doc = render::scanner_doc(
        &registry_name,
        &registry.namespace().unwrap_or_default(),
        &registry.spec,
    )
    .ok()?;
    let config = typed(json!({
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "metadata": meta(registry, &config, "scanner"),
        "data": { "config.toml": render::to_toml(&doc).ok()? },
    }));
    Some((deployment, service, config))
}

/// The scheduled maintenance runs: name suffix, angos command, and schedule.
pub fn maintenance(registry: &Registry) -> Vec<(&'static str, Vec<&'static str>, &MaintenanceJob)> {
    let Some(maintenance) = &registry.spec.maintenance else {
        return Vec::new();
    };
    [
        ("prune", vec!["prune"], &maintenance.prune),
        ("scrub", vec!["scrub"], &maintenance.scrub),
        (
            "reconcile-replication",
            vec!["reconcile", "replication"],
            &maintenance.reconcile_replication,
        ),
        (
            "reconcile-scan",
            vec!["reconcile", "scan"],
            &maintenance.reconcile_scan,
        ),
        (
            "reconcile-index",
            vec!["reconcile", "index"],
            &maintenance.reconcile_index,
        ),
    ]
    .into_iter()
    .filter_map(|(name, command, job)| Some((name, command, job.as_ref()?)))
    .collect()
}

pub fn cron_job(
    registry: &Registry,
    job: &str,
    command: &[&str],
    spec: &MaintenanceJob,
) -> CronJob {
    let name = format!("{}-{job}", registry.name_any());
    let mut args: Vec<&str> = command.to_vec();
    args.extend(spec.args.iter().map(String::as_str));
    let resources = registry
        .spec
        .resources
        .as_ref()
        .map(|resources| json!(resources));
    let container = angos(registry, job, &args, resources.as_ref());
    let mut template = pod(
        registry,
        job,
        &registry.name_any(),
        json!([container]),
        vec![],
        None,
    );
    template["spec"]["restartPolicy"] = json!("OnFailure");
    typed(json!({
        "apiVersion": "batch/v1",
        "kind": "CronJob",
        "metadata": meta(registry, &name, job),
        "spec": {
            "schedule": spec.schedule,
            "suspend": spec.suspend.unwrap_or(false),
            "concurrencyPolicy": "Forbid",
            "successfulJobsHistoryLimit": 1,
            "failedJobsHistoryLimit": 3,
            "startingDeadlineSeconds": 600,
            "jobTemplate": { "spec": { "backoffLimit": 1, "template": template } },
        },
    }))
}

pub fn service_account(registry: &Registry, name: &str, component: &str) -> ServiceAccount {
    typed(
        json!({ "apiVersion": "v1", "kind": "ServiceAccount", "metadata": meta(registry, name, component) }),
    )
}

/// Read on every ConfigMap of the namespace, which a selector needs, and on
/// exactly the Secrets the configuration references.
pub fn registry_role(registry: &Registry, secrets: &[String]) -> Role {
    let mut rules = vec![
        json!({ "apiGroups": [""], "resources": ["configmaps"], "verbs": ["get", "list", "watch"] }),
    ];
    // No resourceNames would mean every Secret.
    if !secrets.is_empty() {
        rules.push(json!({ "apiGroups": [""], "resources": ["secrets"], "resourceNames": secrets, "verbs": ["get", "list", "watch"] }));
    }
    let name = registry.name_any();
    typed(
        json!({ "apiVersion": "rbac.authorization.k8s.io/v1", "kind": "Role", "metadata": meta(registry, &name, "server"), "rules": rules }),
    )
}

pub fn scanner_role(registry: &Registry) -> Role {
    let name = scanner_name(&registry.name_any());
    typed(json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "Role",
        "metadata": meta(registry, &name, "scanner"),
        "rules": [
            { "apiGroups": [""], "resources": ["configmaps"], "resourceNames": [scanner_config_name(&registry.name_any())], "verbs": ["get", "list", "watch"] },
            { "apiGroups": [""], "resources": ["secrets"], "resourceNames": [render::scanner_secret(&registry.name_any())], "verbs": ["get", "list", "watch"] },
        ],
    }))
}

pub fn role_binding(registry: &Registry, name: &str, component: &str) -> RoleBinding {
    typed(json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "RoleBinding",
        "metadata": meta(registry, name, component),
        "roleRef": { "apiGroup": "rbac.authorization.k8s.io", "kind": "Role", "name": name },
        "subjects": [{ "kind": "ServiceAccount", "name": name, "namespace": registry.namespace() }],
    }))
}

pub fn discovery_binding_name(registry: &Registry) -> String {
    format!(
        "angos-issuer-discovery-{}-{}",
        registry.namespace().unwrap_or_default(),
        registry.name_any()
    )
}

/// Lets the registry read the cluster's issuer discovery and JWKS with its
/// own token. Cluster-scoped, so removed by the Registry's finalizer.
pub fn discovery_binding(registry: &Registry) -> ClusterRoleBinding {
    let mut metadata = meta(registry, &discovery_binding_name(registry), "server");
    if let Some(meta) = metadata.as_object_mut() {
        meta.remove("ownerReferences");
        meta.remove("namespace");
    }
    typed(json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "ClusterRoleBinding",
        "metadata": metadata,
        "roleRef": { "apiGroup": "rbac.authorization.k8s.io", "kind": "ClusterRole", "name": "system:service-account-issuer-discovery" },
        "subjects": [{ "kind": "ServiceAccount", "name": registry.name_any(), "namespace": registry.namespace() }],
    }))
}

pub fn secret(
    registry: &Registry,
    name: &str,
    component: &str,
    data: BTreeMap<String, String>,
) -> Secret {
    let data: BTreeMap<_, _> = data
        .into_iter()
        .map(|(key, value)| (key, ByteString(value.into_bytes())))
        .collect();
    let mut secret: Secret = typed(
        json!({ "apiVersion": "v1", "kind": "Secret", "metadata": meta(registry, name, component), "type": "Opaque" }),
    );
    secret.data = Some(data);
    secret
}

/// One document of the configuration, found by angos through its label.
/// `owner` is the resource it renders, whose deletion removes it.
pub fn snippet(
    registry: &Registry,
    name: &str,
    owner: OwnerReference,
    toml: String,
    claims: &[Claim],
) -> ConfigMap {
    let mut metadata = meta(registry, name, "config");
    metadata["labels"][CONFIG_LABEL] = json!(registry.name_any());
    metadata["annotations"] = json!({ CLAIMS_ANNOTATION: serde_json::to_string(claims).expect("claims serialize to JSON") });
    metadata["ownerReferences"] = json!([owner]);
    typed(
        json!({ "apiVersion": "v1", "kind": "ConfigMap", "metadata": metadata, "data": { "config.toml": toml } }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crd::{Autoscaling, FsStorage, Maintenance, RegistrySpec, Scanner, Storage, Tls};

    fn registry(spec: RegistrySpec) -> Registry {
        let mut registry = Registry::new("reg", spec);
        registry.metadata.namespace = Some("ns".into());
        registry.metadata.uid = Some("uid".into());
        registry
    }

    /// Every builder yields an object of its type, for the full feature set.
    #[test]
    fn every_object_builds() {
        let registry = registry(RegistrySpec {
            storage: Some(Storage {
                fs: Some(FsStorage {
                    size: "1Gi".into(),
                    ..Default::default()
                }),
                s3: None,
            }),
            tls: Some(Tls {
                secret_name: "tls".into(),
                client_auth: Some(ClientAuth::Required),
                ..Default::default()
            }),
            hostnames: vec!["cr.example.com".into()],
            workers: vec![WorkerPool {
                name: "jobs".into(),
                autoscaling: Some(Autoscaling {
                    max_replicas: 3,
                    prometheus_address: "http://prom".into(),
                    ..Default::default()
                }),
                ..Default::default()
            }],
            scanner: Some(Scanner::default()),
            maintenance: Some(Maintenance {
                scrub: Some(MaintenanceJob {
                    schedule: "0 * * * *".into(),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        });
        let server = server(&registry, "h");
        let pod = server.spec.unwrap().template.spec.unwrap();
        assert!(
            pod.containers[0]
                .readiness_probe
                .as_ref()
                .unwrap()
                .tcp_socket
                .is_some(),
            "mTLS required needs a TCP probe"
        );
        assert!(
            pod.affinity.is_none(),
            "a server pod does not follow itself"
        );
        let pool = &registry.spec.workers[0];
        let worker = worker(&registry, pool, "h").spec.unwrap();
        assert!(worker.replicas.is_none(), "KEDA owns the replicas");
        assert!(
            worker.template.spec.unwrap().affinity.is_some(),
            "a worker joins the server's volume"
        );
        assert!(scaled_object(&registry, pool).is_some());
        assert!(scanner(&registry).is_some());
        assert!(data(&registry).unwrap().metadata.owner_references.is_none());
        for (job, command, spec) in maintenance(&registry) {
            cron_job(&registry, job, &command, spec);
        }
        service(&registry);
        registry_role(&registry, &["a".into()]);
        scanner_role(&registry);
        role_binding(&registry, "reg", "server");
        assert!(discovery_binding(&registry).metadata.namespace.is_none());
    }
}
