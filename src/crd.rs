//! The `angos.dev/v1alpha1` API. Field names are camelCase here and rendered
//! to the snake_case keys of the angos configuration reference; anything this
//! API does not type is written in `Registry.spec.config` with angos' own keys.

use std::collections::BTreeMap;

use k8s_openapi::api::core::v1::{Affinity, ResourceRequirements, Toleration};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{Condition, LabelSelector};
use kube::{CustomResource, KubeSchema};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// An angos registry: its server Deployment and Service, and, as configured,
/// its storage volume, job workers, scanner service and maintenance CronJobs.
/// The configuration is rendered into ConfigMaps labelled
/// `angos.dev/config=<name>`, which angos merges with `configmap-selector:`
/// and reloads in place.
#[derive(CustomResource, Clone, Debug, Default, Deserialize, Serialize, KubeSchema)]
#[kube(
    group = "angos.dev",
    version = "v1alpha1",
    kind = "Registry",
    namespaced,
    status = "RegistryStatus",
    shortname = "areg",
    category = "angos",
    printcolumn(
        name = "Ready",
        type_ = "string",
        json_path = ".status.conditions[?(@.type==\"Ready\")].status"
    ),
    printcolumn(
        name = "Replicas",
        type_ = "integer",
        json_path = ".status.readyReplicas"
    ),
    printcolumn(name = "Endpoint", type_ = "string", json_path = ".status.endpoint"),
    printcolumn(
        name = "Age",
        type_ = "date",
        json_path = ".metadata.creationTimestamp"
    )
)]
#[x_kube(
    validation = Rule::new("!has(self.scanner) || !has(self.tls) || !has(self.tls.clientAuth) || self.tls.clientAuth != 'required'")
        .message("the scanner cannot present a client certificate; tls.clientAuth required excludes a scanner"),
    validation = Rule::new("!has(self.scanner) || !has(self.tls) || has(self.scanner.registryUrl) || has(self.hostnames) && size(self.hostnames) > 0")
        .message("under TLS the scanner pulls by host name; set hostnames or scanner.registryUrl")
)]
#[serde(rename_all = "camelCase")]
pub struct RegistrySpec {
    /// The angos image, 1.14.0 or later. Defaults to ghcr.io/project-angos/angos:1.14.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_pull_policy: Option<String>,
    /// Server replicas. Defaults to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replicas: Option<i32>,
    /// Public host names of the registry, with a port where not 443. Written
    /// into the pull secrets of generated identities, used as the scanner's
    /// pull address under TLS, and matched by a CredentialProvider.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hostnames: Vec<String>,
    /// RUST_LOG of every angos process. Defaults to info.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<ResourceRequirements>,
    /// Scheduling and metadata applied to every pod of this registry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pod: Option<PodSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<ServiceSettings>,
    /// Blob storage. Omit it to write `blob_store` in `config` instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage: Option<Storage>,
    /// TLS terminated by angos itself, from a kubernetes.io/tls Secret that
    /// reloads in place when it is renewed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls: Option<Tls>,
    /// Enables `[auth.token_service]`, with a generated signing key unless one is given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_service: Option<TokenService>,
    /// Trusts this cluster's service-account tokens as `[auth.oidc.<providerName>]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubernetes_oidc: Option<KubernetesOidc>,
    /// `angos worker` pools. Any pool enables `[global.job_queue]`, so the
    /// server stops draining the queues itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workers: Vec<WorkerPool>,
    /// A managed `angos scanner` service wired to `[global.scan]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scanner: Option<Scanner>,
    /// Scheduled `prune`, `scrub` and `reconcile` runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintenance: Option<Maintenance>,
    /// Any further angos configuration, with angos' own snake_case keys, such
    /// as `global`, `ui`, `auth.oidc`, `event_webhook` or `repository`. A
    /// string value may be `{from_secret: NAME, key: KEY}`; the operator grants
    /// the registry read on exactly the Secrets referenced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "free_form")]
    pub config: Option<Value>,
}

fn free_form(_: &mut SchemaGenerator) -> Schema {
    json_schema!({ "type": "object", "x-kubernetes-preserve-unknown-fields": true })
}

/// Restricts the `default` of a scan or index policy to `values`.
fn defaults(values: [&'static str; 2]) -> impl FnMut(&mut Schema) {
    move |schema| {
        schema
            .pointer_mut("/properties/default")
            .expect("a policy has a default")["enum"] = json!(values);
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PodSettings {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub annotations: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub node_selector: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tolerations: Vec<Toleration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affinity: Option<Affinity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority_class_name: Option<String>,
    /// Secrets to pull the angos and scanner images with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub image_pull_secrets: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServiceSettings {
    /// ClusterIP (default), NodePort or LoadBalancer.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub type_: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub annotations: BTreeMap<String, String>,
    /// Node port of a NodePort or LoadBalancer Service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_port: Option<i32>,
}

/// Exactly one of `fs` and `s3`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, KubeSchema)]
#[x_kube(validation = Rule::new("has(self.fs) != has(self.s3)").message("set exactly one of fs and s3"))]
#[serde(rename_all = "camelCase")]
pub struct Storage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fs: Option<FsStorage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s3: Option<S3Storage>,
}

/// A PersistentVolumeClaim mounted at /var/lib/angos. It is not deleted with
/// the Registry. Workers and maintenance jobs are scheduled beside a server
/// pod so they can share a ReadWriteOnce volume; more than one server replica
/// needs ReadWriteMany.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FsStorage {
    /// Requested size, such as 50Gi.
    pub size: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_class_name: Option<String>,
    /// Defaults to [ReadWriteOnce].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub access_modes: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct S3Storage {
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_prefix: Option<String>,
    /// Secret holding the keys `access-key-id` and `secret-key`. A rotated
    /// value applies without a restart.
    pub credentials_secret: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, KubeSchema)]
#[x_kube(validation = Rule::new("!has(self.clientAuth) || self.clientAuth != 'required' || has(self.clientCa)")
    .message("clientAuth required needs clientCa"))]
#[serde(rename_all = "camelCase")]
pub struct Tls {
    /// A kubernetes.io/tls Secret, such as one cert-manager renews.
    pub secret_name: String,
    /// CA bundle that client certificates are validated against, enabling mTLS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_ca: Option<KeyRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_auth: Option<ClientAuth>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ClientAuth {
    Optional,
    Required,
}

/// A key of a Secret or of a ConfigMap; set exactly one of the two names.
#[derive(Clone, Debug, Default, Deserialize, Serialize, KubeSchema)]
#[x_kube(validation = Rule::new("has(self.secret) != has(self.configMap)")
    .message("set exactly one of secret and configMap"))]
#[serde(rename_all = "camelCase")]
pub struct KeyRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_map: Option<String>,
    pub key: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecretKeyRef {
    pub name: String,
    pub key: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TokenService {
    /// Absolute token URL advertised to clients, ending in /token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_secs: Option<u64>,
    /// Base64 HMAC key of at least 32 bytes. Generated when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_key: Option<SecretKeyRef>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct KubernetesOidc {
    /// The `[auth.oidc.<name>]` section, and the username a credential
    /// provider presents. Defaults to kube.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
    /// Audience the tokens must carry. Defaults to angos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<String>,
    /// The `iss` of this cluster's tokens. Discovered from the API server when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer: Option<String>,
    /// Defaults to `<issuer>/openid/v1/jwks` for an in-cluster issuer, and to
    /// discovery otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jwks_uri: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkerPool {
    /// Suffix of the pool's Deployment, `<registry>-worker-<name>`.
    pub name: String,
    /// Queues this pool drains; all of them when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queues: Vec<Queue>,
    /// Defaults to 1. Ignored under autoscaling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replicas: Option<i32>,
    /// `--poll-interval`, such as 1s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll_interval: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<ResourceRequirements>,
    /// A KEDA ScaledObject on the `angos_job_queue_pending` gauge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autoscaling: Option<Autoscaling>,
}

#[derive(
    Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(rename_all = "lowercase")]
pub enum Queue {
    Cache,
    Replication,
    Scan,
    Index,
}

impl Queue {
    pub fn as_str(self) -> &'static str {
        match self {
            Queue::Cache => "cache",
            Queue::Replication => "replication",
            Queue::Scan => "scan",
            Queue::Index => "index",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Autoscaling {
    /// Defaults to 0: the pool scales to zero while its queues are empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_replicas: Option<i32>,
    pub max_replicas: i32,
    /// Prometheus that scrapes the registry's /metrics.
    pub prometheus_address: String,
    /// Pending jobs per replica. Defaults to 10.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold: Option<u32>,
    /// Replaces the default `sum(angos_job_queue_pending{namespace=..., queue=~...})`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Scanner {
    pub engine: Engine,
    /// Image holding the scanner binary, mounted read-only as an image volume
    /// (Kubernetes 1.35 or later). Defaults to anchore/grype:latest or aquasec/trivy:latest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replicas: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1))]
    pub max_concurrent_scans: Option<u32>,
    /// Where the scanner pulls images from. Defaults to the Service over
    /// plain HTTP, or to the first host name under TLS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<ResourceRequirements>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    #[default]
    Grype,
    Trivy,
}

impl Engine {
    pub fn as_str(self) -> &'static str {
        match self {
            Engine::Grype => "grype",
            Engine::Trivy => "trivy",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Maintenance {
    /// `angos prune`. It clears every namespace no repository owns unless
    /// `global.prune_orphan_namespaces` is true, which the operator defaults to false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prune: Option<MaintenanceJob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scrub: Option<MaintenanceJob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconcile_replication: Option<MaintenanceJob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconcile_scan: Option<MaintenanceJob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconcile_index: Option<MaintenanceJob>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MaintenanceJob {
    /// Cron schedule, such as "45 * * * *".
    pub schedule: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspend: Option<bool>,
    /// Arguments appended to the command, such as ["-u", "24h"] or ["--dry-run"].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegistryStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_generation: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready_replicas: Option<i32>,
    /// In-cluster URL of the registry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Repositories and identities currently rendered into the configuration.
    #[serde(default)]
    pub repositories: u32,
    #[serde(default)]
    pub identities: u32,
}

/// A `[repository."<name>"]` section of a Registry in the same namespace.
/// A repository whose name overlaps another one's, or which fails
/// validation, keeps its previously rendered configuration and reports why.
#[derive(CustomResource, Clone, Debug, Default, Deserialize, Serialize, KubeSchema)]
#[kube(
    group = "angos.dev",
    version = "v1alpha1",
    kind = "Repository",
    namespaced,
    status = "ChildStatus",
    shortname = "arepo",
    category = "angos",
    printcolumn(name = "Registry", type_ = "string", json_path = ".spec.registry"),
    printcolumn(name = "Name", type_ = "string", json_path = ".status.renderedName"),
    printcolumn(
        name = "Ready",
        type_ = "string",
        json_path = ".status.conditions[?(@.type==\"Ready\")].status"
    ),
    printcolumn(
        name = "Reason",
        type_ = "string",
        json_path = ".status.conditions[?(@.type==\"Ready\")].reason"
    ),
    printcolumn(
        name = "Age",
        type_ = "date",
        json_path = ".metadata.creationTimestamp"
    )
)]
#[serde(rename_all = "camelCase")]
pub struct RepositorySpec {
    /// Name of the Registry in this namespace.
    pub registry: String,
    /// The repository key, a namespace prefix such as team/app. Defaults to
    /// metadata.name. Must not overlap another repository's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[x_kube(validation = Rule::new("self != '' && !self.startsWith('/') && !self.endsWith('/')")
        .message("must not be empty, nor start or end with /"))]
    pub name: Option<String>,
    /// Registry namespace a pull-through repository mirrors, such as
    /// docker.io, as clients name it in `?ns=`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_namespace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub immutable_tags: Option<bool>,
    /// Regex patterns of tags that stay mutable.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub immutable_tags_exclusions: Vec<String>,
    /// Pull-through upstreams, tried in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub upstreams: Vec<Endpoint>,
    /// Registries this repository's changes replicate to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub downstreams: Vec<Downstream>,
    /// default allow or deny; CEL rules decide the opposite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_policy: Option<AccessPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention_policy: Option<RetentionPolicy>,
    /// default scan or skip. Requires a scanner or `global.scan`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = defaults(["scan", "skip"]))]
    pub scan: Option<Policy>,
    /// default index or skip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = defaults(["index", "skip"]))]
    pub index: Option<Policy>,
    /// An `auth.webhook` name of the Registry's config; empty disables the global one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorization_webhook: Option<String>,
    /// `event_webhook` names of the Registry's config, replacing the global list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub event_webhooks: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Endpoint {
    pub url: String,
    /// Secret holding the keys `username` and `password`, such as a
    /// kubernetes.io/basic-auth Secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credentials_secret: Option<String>,
    /// CA bundle trusted for this endpoint, beside the system roots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca: Option<KeyRef>,
    /// kubernetes.io/tls Secret presented as a client certificate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_certificate_secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_redirect: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect_timeout_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_timeout_secs: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Downstream {
    /// Identifier in logs and the `downstream` metric label.
    pub name: String,
    #[serde(flatten)]
    pub endpoint: Endpoint,
    /// event+reconcile (default), event-only or reconcile-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("enum" = ["event+reconcile", "event-only", "reconcile-only"]))]
    pub mode: Option<String>,
    /// Regex patterns; only matching namespaces replicate.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub namespace_filter: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1))]
    pub max_concurrent_pushes: Option<u32>,
    /// Delete downstream-only tags on reconcile. Unsafe for active-active peers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prune: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, KubeSchema)]
#[x_kube(validation = Rule::new("has(self.default) || has(self.rules) && size(self.rules) > 0")
    .message("set default or rules"))]
#[serde(rename_all = "camelCase")]
pub struct Policy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, KubeSchema)]
#[x_kube(validation = Rule::new("!has(self.default) || self.default != 'allow' || !has(self.bindingNamespaceSelector) && (!has(self.serviceAccounts) || size(self.serviceAccounts) == 0)")
    .message("serviceAccounts and bindingNamespaceSelector need a deny default: under allow, a matching rule denies"))]
#[serde(rename_all = "camelCase")]
pub struct AccessPolicy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("enum" = ["allow", "deny"]))]
    pub default: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
    /// Service accounts of this cluster that may pull, with the token a
    /// CredentialProvider presents. Needs the Registry's kubernetesOidc and
    /// a deny default.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub service_accounts: Vec<ServiceAccountRef>,
    /// Namespaces whose RepositoryBindings may grant pulls to their own
    /// service accounts. None when omitted; `{}` selects every namespace.
    /// Needs the same as serviceAccounts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_namespace_selector: Option<LabelSelector>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServiceAccountRef {
    pub namespace: String,
    /// Every service account of the namespace when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RetentionPolicy {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
}

/// Status of a Repository or Identity, written by its Registry's reconciler.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChildStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_generation: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    /// The repository key or username live in the configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rendered_name: Option<String>,
    /// Identity only: the Secret holding its username, password and
    /// .dockerconfigjson, usable as an imagePullSecret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_name: Option<String>,
}

/// Asks a Repository, in any namespace, to let service accounts of this
/// namespace pull. It takes effect once the Repository's
/// `accessPolicy.bindingNamespaceSelector` selects this namespace; the
/// Registry's reconcile reports here whether it did.
#[derive(CustomResource, Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[kube(
    group = "angos.dev",
    version = "v1alpha1",
    kind = "RepositoryBinding",
    namespaced,
    status = "ChildStatus",
    shortname = "arb",
    category = "angos",
    printcolumn(
        name = "Registry",
        type_ = "string",
        json_path = ".spec.registryRef.name"
    ),
    printcolumn(name = "Repository", type_ = "string", json_path = ".spec.repository"),
    printcolumn(
        name = "Ready",
        type_ = "string",
        json_path = ".status.conditions[?(@.type==\"Ready\")].status"
    ),
    printcolumn(
        name = "Reason",
        type_ = "string",
        json_path = ".status.conditions[?(@.type==\"Ready\")].reason"
    ),
    printcolumn(
        name = "Age",
        type_ = "date",
        json_path = ".metadata.creationTimestamp"
    )
)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryBindingSpec {
    /// The Registry whose Repository to ask, in any namespace.
    pub registry_ref: RegistryRef,
    /// The repository key, as image references name it, such as team/app.
    pub repository: String,
    /// Service accounts of this namespace; every one of them when empty.
    /// Bounded, since they land in the Registry's configuration.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(
        length(max = 32),
        inner(
            length(min = 1, max = 253),
            pattern(r"^[a-z0-9]([-a-z0-9.]*[a-z0-9])?$")
        )
    )]
    pub service_accounts: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct RegistryRef {
    pub namespace: String,
    pub name: String,
}

/// A password identity, `[auth.identity.<metadata.name>]`, of a Registry in
/// the same namespace. Without `passwordSecret` the operator generates a
/// password into the kubernetes.io/dockerconfigjson Secret `<name>-credentials`;
/// either way it hashes it with Argon2id for angos.
#[derive(CustomResource, Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[kube(
    group = "angos.dev",
    version = "v1alpha1",
    kind = "Identity",
    namespaced,
    status = "ChildStatus",
    shortname = "aid",
    category = "angos",
    printcolumn(name = "Registry", type_ = "string", json_path = ".spec.registry"),
    printcolumn(
        name = "Username",
        type_ = "string",
        json_path = ".status.renderedName"
    ),
    printcolumn(name = "Secret", type_ = "string", json_path = ".status.secretName"),
    printcolumn(
        name = "Ready",
        type_ = "string",
        json_path = ".status.conditions[?(@.type==\"Ready\")].status"
    ),
    printcolumn(
        name = "Age",
        type_ = "date",
        json_path = ".metadata.creationTimestamp"
    )
)]
#[serde(rename_all = "camelCase")]
pub struct IdentitySpec {
    pub registry: String,
    /// Defaults to metadata.name. Unique across the registry's identities and
    /// OIDC provider names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// The plain password, hashed by the operator; checked for rotation at
    /// each resync. Omit it to have one generated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_secret: Option<SecretKeyRef>,
}

/// Installs the angos kubelet credential provider on nodes, so pods pull
/// from the matched registries with their own service-account token instead
/// of an imagePullSecret. Every Registry whose `kubernetesOidc` uses this
/// provider name and audience has its host names matched.
#[derive(CustomResource, Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[kube(
    group = "angos.dev",
    version = "v1alpha1",
    kind = "CredentialProvider",
    status = "CredentialProviderStatus",
    shortname = "acp",
    category = "angos",
    printcolumn(name = "Version", type_ = "string", json_path = ".spec.version"),
    printcolumn(
        name = "Ready",
        type_ = "string",
        json_path = ".status.conditions[?(@.type==\"Ready\")].status"
    ),
    printcolumn(
        name = "Age",
        type_ = "date",
        json_path = ".metadata.creationTimestamp"
    )
)]
#[serde(rename_all = "camelCase")]
pub struct CredentialProviderSpec {
    /// Release of angos-kubelet-credential-provider to install, such as v1.0.0.
    pub version: String,
    /// SHA-256 of the release asset per architecture; a node whose
    /// architecture has none refuses to install.
    #[serde(default)]
    pub checksums: Checksums,
    /// Where `<version>/angos-credential-provider-linux-<arch>` is downloaded
    /// from. Defaults to the GitHub releases of
    /// project-angos/angos-kubelet-credential-provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Defaults to kube.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
    /// Defaults to angos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<String>,
    /// Hosts served beside the Registries' host names, such as docker.io for
    /// a containerd mirror pointing at angos.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_registries: Vec<String>,
    /// --image-credential-provider-bin-dir of the kubelet. Defaults to
    /// /var/lib/kubelet/credential-providers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bin_dir: Option<String>,
    /// Host path of --image-credential-provider-config. When set, the
    /// installer writes the CredentialProviderConfig there; otherwise node
    /// bootstrap copies it from the ConfigMap named in the status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_path: Option<String>,
    /// The operator image, whose `install` command does the work. Defaults
    /// to the operator's own release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installer_image: Option<String>,
    /// The nodes to install on.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub node_selector: BTreeMap<String, String>,
    /// The taints the install Jobs tolerate: a node with any other is
    /// skipped. Defaults to tolerating every taint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerations: Option<Vec<Toleration>>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Checksums {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amd64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arm64: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CredentialProviderStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_generation: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    /// Hosts the provider hands tokens to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub registries: Vec<String>,
    /// namespace/name of the ConfigMap holding credential-provider-config.yaml.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_map: Option<String>,
    /// The install key each node was last brought to: a digest of what was
    /// installed and of the boot it was installed in.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub installed: BTreeMap<String, String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use cel::{Context, Program};
    use k8s_openapi::apiextensions_apiserver::pkg::apis::apiextensions::v1::CustomResourceDefinition;

    /// How many of the rules at `pointer` under a CRD's `spec` schema `value`
    /// breaks, evaluated as the API server would.
    fn broken(crd: CustomResourceDefinition, pointer: &str, value: Value) -> usize {
        let crd = serde_json::to_value(crd).unwrap();
        let spec = &crd["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]["spec"];
        let rules = spec
            .pointer(&format!("{pointer}/x-kubernetes-validations"))
            .and_then(Value::as_array)
            .unwrap();
        let mut context = Context::default();
        context.add_variable("self", value).unwrap();
        rules
            .iter()
            .filter(|rule| {
                let program = Program::compile(rule["rule"].as_str().unwrap()).unwrap();
                program.execute(&context).unwrap() == false.into()
            })
            .count()
    }

    #[test]
    fn schema_rules_refuse_what_the_reconcile_refuses() {
        use kube::CustomResourceExt;

        let registry = |pointer: &str, value| broken(Registry::crd(), pointer, value);
        let repository = |pointer: &str, value| broken(Repository::crd(), pointer, value);
        let scanner = json!({ "engine": "grype" });
        assert_eq!(registry("/properties/storage", json!({})), 1);
        assert_eq!(
            registry("/properties/storage", json!({ "fs": {}, "s3": {} })),
            1
        );
        assert_eq!(
            registry("/properties/tls/properties/clientCa", json!({ "key": "k" })),
            1
        );
        assert_eq!(
            registry("/properties/tls", json!({ "clientAuth": "required" })),
            1
        );
        let mtls =
            json!({ "hostnames": [], "tls": { "clientAuth": "required" }, "scanner": scanner });
        assert_eq!(registry("", mtls), 2);
        let named = json!({ "hostnames": ["h"], "tls": {}, "scanner": scanner });
        assert_eq!(registry("", named), 0);

        assert_eq!(repository("/properties/name", json!("team/")), 1);
        let selector = json!({ "default": "allow", "bindingNamespaceSelector": {} });
        assert_eq!(repository("/properties/accessPolicy", selector), 1);
        let none = json!({ "default": "allow", "serviceAccounts": [] });
        assert_eq!(repository("/properties/accessPolicy", none), 0);
        assert_eq!(repository("/properties/scan", json!({ "rules": [] })), 1);
    }
}
