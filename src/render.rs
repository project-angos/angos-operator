//! Pure rendering of the angos configuration: every resource becomes one TOML
//! document, which angos merges from the ConfigMaps a `configmap-selector:`
//! matches. Documents are built as JSON trees with angos' own keys, so that
//! `Registry.spec.config` merges into them by the same rules angos uses
//! between sources: tables merge, scalars and arrays are replaced.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};

use cel::Program;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::crd::{
    AccessPolicy, ClientAuth, Endpoint, KeyRef, Policy, RegistrySpec, RepositorySpec,
    ServiceAccountRef,
};

pub const PORT: i32 = 8000;
pub const SCANNER_PORT: i32 = 8766;
pub const DATA_DIR: &str = "/var/lib/angos";
pub const SCANNER_USER: &str = "angos-scanner";
pub const DEFAULT_PROVIDER: &str = "kube";
pub const DEFAULT_AUDIENCE: &str = "angos";
const SERVICE_ACCOUNT_DIR: &str = "/var/run/secrets/kubernetes.io/serviceaccount";

// Names of the objects the operator derives from a Registry.

pub fn generated_secret(registry: &str) -> String {
    format!("{registry}-generated")
}

pub fn scanner_secret(registry: &str) -> String {
    format!("{registry}-scanner")
}

pub fn service_url(registry: &str, namespace: &str, tls: bool) -> String {
    let scheme = if tls { "https" } else { "http" };
    format!("{scheme}://{registry}.{namespace}.svc:{PORT}")
}

/// Key of an identity's Argon2 hash in the generated Secret.
pub fn hash_key(identity: &str) -> String {
    format!("identity-{identity}")
}

pub fn secret_ref(name: &str, key: &str) -> Value {
    json!({ "from_secret": name, "key": key })
}

fn key_ref(reference: &KeyRef) -> Result<Value, String> {
    match (&reference.secret, &reference.config_map) {
        (Some(name), None) => Ok(secret_ref(name, &reference.key)),
        (None, Some(name)) => Ok(json!({ "from_configmap": name, "key": reference.key })),
        _ => Err(format!(
            "key {} names neither or both of secret and configMap",
            reference.key
        )),
    }
}

/// Merges `overlay` into `base` as angos merges two sources.
pub fn merge(base: &mut Value, overlay: Value) {
    match (base, overlay) {
        (Value::Object(base), Value::Object(overlay)) => {
            for (key, value) in overlay {
                match base.get_mut(&key) {
                    Some(existing) => merge(existing, value),
                    None => {
                        base.insert(key, value);
                    }
                }
            }
        }
        (base, overlay) => *base = overlay,
    }
}

fn set(doc: &mut Value, path: &[&str], value: Value) {
    let mut tree = value;
    for key in path.iter().rev() {
        tree = json!({ *key: tree });
    }
    merge(doc, tree);
}

fn insert<T: Serialize>(table: &mut Map<String, Value>, key: &str, value: Option<T>) {
    if let Some(value) = value {
        table.insert(key.to_string(), json!(value));
    }
}

/// The Registry's own document: operator defaults, then `spec.config`, then
/// what the operator owns, which `spec.config` cannot override.
pub fn registry_doc(
    name: &str,
    spec: &RegistrySpec,
    issuer: Option<&str>,
) -> Result<Value, String> {
    // A deleted Repository must not take its images with it at the next
    // prune: clearing orphan namespaces is opt-in under the operator.
    let mut doc = json!({ "global": { "prune_orphan_namespaces": false } });
    match &spec.config {
        None => {}
        Some(config @ Value::Object(_)) => merge(&mut doc, config.clone()),
        Some(_) => return Err("spec.config must be a table".to_string()),
    }

    set(&mut doc, &["server", "bind_address"], json!("0.0.0.0"));
    set(&mut doc, &["server", "port"], json!(PORT));

    if let Some(storage) = &spec.storage {
        let blob_store = match (&storage.fs, &storage.s3) {
            (Some(_), None) => json!({ "fs": { "root_dir": DATA_DIR } }),
            (None, Some(s3)) => {
                let mut table = Map::new();
                table.insert("endpoint".into(), json!(s3.endpoint));
                table.insert("bucket".into(), json!(s3.bucket));
                table.insert("region".into(), json!(s3.region));
                insert(&mut table, "key_prefix", s3.key_prefix.as_ref());
                table.insert(
                    "access_key_id".into(),
                    secret_ref(&s3.credentials_secret, "access-key-id"),
                );
                table.insert(
                    "secret_key".into(),
                    secret_ref(&s3.credentials_secret, "secret-key"),
                );
                json!({ "s3": table })
            }
            _ => return Err("spec.storage sets exactly one of fs and s3".to_string()),
        };
        // Replaced whole: merging could leave both backends set.
        doc["blob_store"] = blob_store;
    }

    if let Some(tls) = &spec.tls {
        let mut table = Map::new();
        table.insert(
            "server_certificate_bundle".into(),
            secret_ref(&tls.secret_name, "tls.crt"),
        );
        table.insert(
            "server_private_key".into(),
            secret_ref(&tls.secret_name, "tls.key"),
        );
        if let Some(ca) = &tls.client_ca {
            table.insert("client_ca_bundle".into(), key_ref(ca)?);
        }
        insert(&mut table, "client_auth", tls.client_auth);
        if tls.client_auth == Some(ClientAuth::Required) && tls.client_ca.is_none() {
            return Err("tls.clientAuth required needs tls.clientCa".to_string());
        }
        doc["server"]["tls"] = Value::Object(table);
    }

    if let Some(token) = &spec.token_service {
        let key = match &token.signing_key {
            Some(key) => secret_ref(&key.name, &key.key),
            None => secret_ref(&generated_secret(name), "token-signing-key"),
        };
        let mut table = Map::new();
        table.insert("secret_key".into(), key);
        insert(&mut table, "realm", token.realm.as_ref());
        insert(&mut table, "ttl_secs", token.ttl_secs);
        set(&mut doc, &["auth", "token_service"], Value::Object(table));
    }

    if let Some(oidc) = &spec.kubernetes_oidc {
        let issuer =
            oidc.issuer.as_deref().or(issuer).ok_or(
                "the cluster's service-account issuer is unknown; set kubernetesOidc.issuer",
            )?;
        let mut table = Map::new();
        table.insert("issuer".into(), json!(issuer));
        table.insert(
            "server_ca_bundle".into(),
            json!(format!("{SERVICE_ACCOUNT_DIR}/ca.crt")),
        );
        table.insert(
            "required_audience".into(),
            json!(oidc.audience.as_deref().unwrap_or(DEFAULT_AUDIENCE)),
        );
        // Discovery is authenticated on most clusters, so angos presents its
        // own token, but only to an issuer that is this cluster's API server.
        if in_cluster(issuer) {
            table.insert(
                "bearer_token_file".into(),
                json!(format!("{SERVICE_ACCOUNT_DIR}/token")),
            );
            let jwks = oidc
                .jwks_uri
                .clone()
                .unwrap_or(format!("{}/openid/v1/jwks", issuer.trim_end_matches('/')));
            table.insert("jwks_uri".into(), json!(jwks));
        } else {
            insert(&mut table, "jwks_uri", oidc.jwks_uri.as_ref());
        }
        let provider = oidc.provider_name.as_deref().unwrap_or(DEFAULT_PROVIDER);
        set(&mut doc, &["auth", "oidc", provider], Value::Object(table));
    }

    if spec.workers.is_empty() {
        if doc.pointer("/global/job_queue").is_some() {
            return Err("global.job_queue stops the server draining its queues; add spec.workers to drain them".to_string());
        }
    } else {
        set(&mut doc, &["global", "job_queue"], json!({}));
    }

    if spec.scanner.is_some() {
        let secret = scanner_secret(name);
        let url = format!("http://{}:{SCANNER_PORT}", scanner_host(name));
        set(
            &mut doc,
            &["global", "scan"],
            json!({ "url": url, "token": secret_ref(&secret, "token") }),
        );
        set(
            &mut doc,
            &["auth", "identity", SCANNER_USER],
            json!({ "username": SCANNER_USER, "password": secret_ref(&generated_secret(name), "scanner-password-hash") }),
        );
        if spec.tls.as_ref().and_then(|tls| tls.client_auth) == Some(ClientAuth::Required) {
            return Err("the scanner cannot present a client certificate; tls.clientAuth required excludes a scanner".to_string());
        }
    }
    Ok(doc)
}

fn scanner_host(registry: &str) -> String {
    format!("{registry}-scanner")
}

fn in_cluster(issuer: &str) -> bool {
    let host = issuer
        .trim_start_matches("https://")
        .split(['/', ':'])
        .next()
        .unwrap_or_default();
    host == "kubernetes.default.svc" || host.starts_with("kubernetes.default.svc.")
}

/// The managed scanner's `[scanner]` document.
pub fn scanner_doc(registry: &str, namespace: &str, spec: &RegistrySpec) -> Result<Value, String> {
    let scanner = spec.scanner.as_ref().ok_or("no scanner")?;
    let url = match (&scanner.registry_url, &spec.tls) {
        (Some(url), _) => url.clone(),
        (None, None) => service_url(registry, namespace, /* tls= */ false),
        (None, Some(_)) => format!(
            "https://{}",
            spec.hostnames.first().ok_or(
                "under TLS the scanner pulls by host name; set hostnames or scanner.registryUrl"
            )?
        ),
    };
    let secret = scanner_secret(registry);
    let mut table = json!({
        "port": SCANNER_PORT,
        "token": secret_ref(&secret, "token"),
        "registry": { "url": url, "username": SCANNER_USER, "password": secret_ref(&secret, "password") },
    });
    if let Some(scans) = scanner.max_concurrent_scans {
        table["max_concurrent_scans"] = json!(scans);
    }
    Ok(json!({ "scanner": table }))
}

/// Lets the managed scanner pull, under each access policy that denies by
/// default: angos requires the global and the repository policy to agree.
/// `global` is set for the Registry's document, whose global policy denies
/// everything when absent.
pub fn grant_scanner(doc: &mut Value, global: bool) {
    let rule = |actions: &str| {
        format!("identity.username == '{SCANNER_USER}' && request.action in [{actions}]")
    };
    let reads = "'get-manifest', 'get-blob'";
    let Some(doc) = doc.as_object_mut() else {
        return;
    };
    if global {
        let global = doc.entry("global").or_insert_with(|| json!({}));
        add_rule(
            global,
            &rule(&format!("'get-api-version', 'get-token', {reads}")),
            /* create= */ true,
        );
    }
    if let Some(Value::Object(repositories)) = doc.get_mut("repository") {
        for repository in repositories.values_mut() {
            add_rule(repository, &rule(reads), /* create= */ false);
        }
    }
}

fn add_rule(owner: &mut Value, rule: &str, create: bool) {
    let Some(owner) = owner.as_object_mut() else {
        return;
    };
    if !create && !owner.contains_key("access_policy") {
        return;
    }
    let policy = owner.entry("access_policy").or_insert_with(|| json!({}));
    if policy.get("default").and_then(Value::as_str) == Some("allow") {
        return;
    }
    let rules = policy
        .as_object_mut()
        .map(|policy| policy.entry("rules").or_insert_with(|| json!([])));
    if let Some(Value::Array(rules)) = rules {
        rules.push(json!(rule));
    }
}

/// `oidc_provider` is the Registry's kubernetesOidc provider name, if any;
/// `bound` are the service accounts of the RepositoryBindings it accepts.
pub fn repository_doc(
    key: &str,
    spec: &RepositorySpec,
    oidc_provider: Option<&str>,
    bound: &[ServiceAccountRef],
) -> Result<Value, String> {
    let mut table = Map::new();
    insert(&mut table, "namespace", spec.upstream_namespace.as_ref());
    insert(&mut table, "immutable_tags", spec.immutable_tags);
    if !spec.immutable_tags_exclusions.is_empty() {
        table.insert(
            "immutable_tags_exclusions".into(),
            json!(spec.immutable_tags_exclusions),
        );
    }
    if !spec.upstreams.is_empty() {
        let upstreams = spec
            .upstreams
            .iter()
            .map(endpoint)
            .collect::<Result<Vec<_>, _>>()?;
        table.insert("upstream".into(), json!(upstreams));
    }
    if !spec.downstreams.is_empty() {
        let mut downstreams = Vec::new();
        for downstream in &spec.downstreams {
            let mut entry = endpoint(&downstream.endpoint)?;
            entry.insert("name".into(), json!(downstream.name));
            insert(&mut entry, "mode", downstream.mode.as_ref());
            if !downstream.namespace_filter.is_empty() {
                entry.insert(
                    "namespace_filter".into(),
                    json!(downstream.namespace_filter),
                );
            }
            insert(
                &mut entry,
                "max_concurrent_pushes",
                downstream.max_concurrent_pushes,
            );
            insert(&mut entry, "prune", downstream.prune);
            downstreams.push(entry);
        }
        table.insert("downstream".into(), json!(downstreams));
    }
    if let Some(access) = &spec.access_policy {
        table.insert(
            "access_policy".into(),
            access_policy(access, oidc_provider, bound)?,
        );
    }
    if let Some(retention) = &spec.retention_policy {
        table.insert(
            "retention_policy".into(),
            json!({ "rules": retention.rules }),
        );
    }
    insert(&mut table, "scan", spec.scan.as_ref().map(policy));
    insert(&mut table, "index", spec.index.as_ref().map(policy));
    insert(
        &mut table,
        "authorization_webhook",
        spec.authorization_webhook.as_ref(),
    );
    if !spec.event_webhooks.is_empty() {
        table.insert("event_webhooks".into(), json!(spec.event_webhooks));
    }
    Ok(json!({ "repository": { key: table } }))
}

/// The service accounts' rules go first: a rule that fails to evaluate ends
/// evaluation with a deny, and theirs never fail. Whether the policy is
/// valid depends on the Repository alone, never on `bound`, so that no
/// binding can get it refused.
fn access_policy(
    access: &AccessPolicy,
    oidc_provider: Option<&str>,
    bound: &[ServiceAccountRef],
) -> Result<Value, String> {
    let mut rules = Vec::new();
    if !access.service_accounts.is_empty() || access.binding_namespace_selector.is_some() {
        let provider = oidc_provider.ok_or(
            "accessPolicy.serviceAccounts and bindingNamespaceSelector need the Registry's kubernetesOidc",
        )?;
        if access.default.as_deref() == Some("allow") {
            return Err(
                "accessPolicy.serviceAccounts and bindingNamespaceSelector need a deny default: under allow, a matching rule denies"
                    .to_string(),
            );
        }
        rules = pull_rules(provider, access.service_accounts.iter().chain(bound));
    }
    rules.extend(access.rules.iter().cloned());
    Ok(policy(&Policy {
        default: access.default.clone(),
        rules,
    }))
}

/// One rule per namespace, however many entries and bindings name it.
fn pull_rules<'a>(
    provider: &str,
    accounts: impl Iterator<Item = &'a ServiceAccountRef>,
) -> Vec<String> {
    // By namespace, its `sub`s, or None for every service account in it.
    let mut namespaces: BTreeMap<&str, Option<BTreeSet<String>>> = BTreeMap::new();
    for account in accounts {
        let subjects = namespaces
            .entry(&account.namespace)
            .or_insert_with(|| Some(BTreeSet::new()));
        match (&account.name, subjects) {
            (None, subjects) => *subjects = None,
            (Some(name), Some(subjects)) => {
                subjects.insert(format!(
                    "system:serviceaccount:{}:{name}",
                    account.namespace
                ));
            }
            (Some(_), None) => {}
        }
    }
    // JSON strings and arrays are CEL literals, so no value can inject CEL.
    namespaces
        .into_iter()
        .map(|(namespace, subjects)| {
            let subject = match subjects {
                Some(subjects) => format!(" in {}", json!(subjects)),
                None => format!(
                    ".startsWith({})",
                    Value::from(format!("system:serviceaccount:{namespace}:"))
                ),
            };
            format!(
                r#"identity.oidc != null && identity.oidc.provider_name == {} && identity.oidc.claims["sub"]{subject} && request.action in ["get-manifest", "get-blob"]"#,
                Value::from(provider)
            )
        })
        .collect()
}

fn policy(policy: &Policy) -> Value {
    let mut table = Map::new();
    insert(&mut table, "default", policy.default.as_ref());
    if !policy.rules.is_empty() {
        table.insert("rules".into(), json!(policy.rules));
    }
    Value::Object(table)
}

fn endpoint(endpoint: &Endpoint) -> Result<Map<String, Value>, String> {
    let mut table = Map::new();
    table.insert("url".into(), json!(endpoint.url));
    insert(&mut table, "max_redirect", endpoint.max_redirect);
    insert(
        &mut table,
        "connect_timeout_secs",
        endpoint.connect_timeout_secs,
    );
    insert(&mut table, "read_timeout_secs", endpoint.read_timeout_secs);
    if let Some(secret) = &endpoint.credentials_secret {
        table.insert("username".into(), secret_ref(secret, "username"));
        table.insert("password".into(), secret_ref(secret, "password"));
    }
    if let Some(ca) = &endpoint.ca {
        table.insert("server_ca_bundle".into(), key_ref(ca)?);
    }
    if let Some(secret) = &endpoint.client_certificate_secret {
        table.insert("client_certificate".into(), secret_ref(secret, "tls.crt"));
        table.insert("client_private_key".into(), secret_ref(secret, "tls.key"));
    }
    Ok(table)
}

pub fn identity_doc(table: &str, username: &str, password: Value) -> Value {
    json!({ "auth": { "identity": { table: { "username": username, "password": password } } } })
}

/// Every Secret a `from_secret` reference in `doc` names.
pub fn secret_refs(doc: &Value, found: &mut BTreeSet<String>) {
    match doc {
        Value::Object(table) => {
            if let (Some(Value::String(name)), Some(_), 2) =
                (table.get("from_secret"), table.get("key"), table.len())
            {
                found.insert(name.clone());
            }
            for value in table.values() {
                secret_refs(value, found);
            }
        }
        Value::Array(items) => {
            for value in items {
                secret_refs(value, found);
            }
        }
        _ => {}
    }
}

pub fn to_toml(doc: &Value) -> Result<String, String> {
    toml::to_string(doc).map_err(|e| format!("not representable as TOML: {e}"))
}

/// What a Repository document may refer to in the Registry's document.
#[derive(Default)]
pub struct Known {
    pub event_webhooks: BTreeSet<String>,
    pub authorization_webhooks: BTreeSet<String>,
    pub scan: bool,
    pub update_pull_time: bool,
}

impl Known {
    pub fn new(registry: &Value) -> Self {
        let keys = |pointer| {
            registry
                .pointer(pointer)
                .and_then(Value::as_object)
                .map(|table| table.keys().cloned().collect())
                .unwrap_or_default()
        };
        Self {
            event_webhooks: keys("/event_webhook"),
            authorization_webhooks: keys("/auth/webhook"),
            scan: registry.pointer("/global/scan").is_some(),
            update_pull_time: registry
                .pointer("/global/update_pull_time")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }
}

/// Catches what would make angos refuse the merged configuration, and so
/// keep every other resource's change from applying too.
pub fn validate(doc: &Value, known: &Known) -> Vec<String> {
    let mut errors = Vec::new();
    let mut scopes: Vec<(String, &Value)> = Vec::new();
    if let Some(global) = doc.get("global") {
        scopes.push(("global".to_string(), global));
    }
    if let Some(Value::Object(repositories)) = doc.get("repository") {
        for (key, repository) in repositories {
            scopes.push((format!("repository.\"{key}\""), repository));
            if key.is_empty() || key.starts_with('/') || key.ends_with('/') {
                errors.push(format!(
                    "repository name \"{key}\" is not a namespace prefix"
                ));
            }
            for (index, downstream) in array(repository, "downstream").iter().enumerate() {
                for pattern in strings(downstream, "namespace_filter") {
                    check_regex(
                        &mut errors,
                        &format!("repository.\"{key}\".downstream[{index}].namespace_filter"),
                        pattern,
                    );
                }
                let mode = downstream.get("mode").and_then(Value::as_str);
                if !matches!(
                    mode,
                    None | Some("event+reconcile" | "event-only" | "reconcile-only")
                ) {
                    errors.push(format!("repository.\"{key}\".downstream[{index}].mode must be event+reconcile, event-only or reconcile-only"));
                }
            }
            if repository.get("scan").is_some() && !known.scan {
                errors.push(format!(
                    "repository.\"{key}\".scan needs a scanner or global.scan"
                ));
            }
            for name in strings(repository, "event_webhooks") {
                if !known.event_webhooks.contains(name) {
                    errors.push(format!(
                        "repository.\"{key}\".event_webhooks names no event_webhook \"{name}\""
                    ));
                }
            }
            if let Some(name) = repository
                .get("authorization_webhook")
                .and_then(Value::as_str)
                && !name.is_empty()
                && !known.authorization_webhooks.contains(name)
            {
                errors.push(format!(
                    "repository.\"{key}\".authorization_webhook names no auth.webhook \"{name}\""
                ));
            }
        }
    }
    for (path, scope) in scopes {
        for (table, defaults) in [
            ("access_policy", &["allow", "deny"][..]),
            ("retention_policy", &[][..]),
            ("scan", &["scan", "skip"][..]),
            ("index", &["index", "skip"][..]),
        ] {
            let Some(policy) = scope.get(table) else {
                continue;
            };
            if let Some(default) = policy.get("default").and_then(Value::as_str)
                && !defaults.contains(&default)
            {
                errors.push(format!(
                    "{path}.{table}.default must be one of {}",
                    defaults.join(", ")
                ));
            }
            let rules = strings(policy, "rules");
            for (index, rule) in rules.iter().enumerate() {
                if let Err(error) = compile(rule) {
                    errors.push(format!("{path}.{table}.rules[{index}] is not CEL: {error}"));
                }
            }
            // As angos checks image policies; global.scan also holds the
            // scanner's address, and alone skips.
            if matches!(table, "scan" | "index") {
                if policy.get("default").is_none()
                    && rules.is_empty()
                    && !(path == "global" && table == "scan")
                {
                    errors.push(format!("{path}.{table} sets neither default nor rules"));
                }
                if !known.update_pull_time
                    && rules
                        .iter()
                        .any(|rule| rule.contains("last_pulled_at") || rule.contains("top_pulled"))
                {
                    errors.push(format!("{path}.{table}.rules read pull times, which global.update_pull_time = false never records"));
                }
            }
        }
        for pattern in strings(scope, "immutable_tags_exclusions") {
            check_regex(
                &mut errors,
                &format!("{path}.immutable_tags_exclusions"),
                pattern,
            );
        }
    }
    if let Some(Value::Object(webhooks)) = doc.get("event_webhook") {
        for (name, webhook) in webhooks {
            for pattern in strings(webhook, "repository_filter") {
                check_regex(
                    &mut errors,
                    &format!("event_webhook.{name}.repository_filter"),
                    pattern,
                );
            }
        }
    }
    if let Some(global) = doc.get("global") {
        for name in strings(global, "event_webhooks") {
            if !known.event_webhooks.contains(name) {
                errors.push(format!(
                    "global.event_webhooks names no event_webhook \"{name}\""
                ));
            }
        }
    }
    if let Err(error) = to_toml(doc) {
        errors.push(error);
    }
    errors
}

/// Parses a rule as angos does.
fn compile(rule: &str) -> Result<(), String> {
    if rule.trim().is_empty() {
        return Err("empty".to_string());
    }
    Program::compile(rule).map(drop).map_err(|e| e.to_string())
}

fn array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn strings<'a>(value: &'a Value, key: &str) -> Vec<&'a str> {
    array(value, key).iter().filter_map(Value::as_str).collect()
}

fn check_regex(errors: &mut Vec<String>, path: &str, pattern: &str) {
    if let Err(error) = Regex::new(pattern) {
        errors.push(format!("{path}: {error}"));
    }
}

/// A name a document takes in the merged configuration, which no other
/// document may take as well.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Claim {
    Repository(String),
    Mirror(String),
    Username(String),
    IdentityTable(String),
}

impl Claim {
    fn conflicts(&self, other: &Claim) -> bool {
        match (self, other) {
            (Claim::Repository(a), Claim::Repository(b)) => {
                a == b || a.starts_with(&format!("{b}/")) || b.starts_with(&format!("{a}/"))
            }
            (Claim::Mirror(a), Claim::Mirror(b))
            | (Claim::Username(a), Claim::Username(b))
            | (Claim::IdentityTable(a), Claim::IdentityTable(b)) => a == b,
            _ => false,
        }
    }
}

impl Display for Claim {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Claim::Repository(name) => write!(f, "repository \"{name}\""),
            Claim::Mirror(name) => write!(f, "mirrored namespace \"{name}\""),
            Claim::Username(name) => write!(f, "username \"{name}\""),
            Claim::IdentityTable(name) => write!(f, "auth.identity.{name}"),
        }
    }
}

pub fn claims(doc: &Value) -> Vec<Claim> {
    let mut claims = Vec::new();
    if let Some(Value::Object(repositories)) = doc.get("repository") {
        for (key, repository) in repositories {
            claims.push(Claim::Repository(key.clone()));
            if let Some(namespace) = repository.get("namespace").and_then(Value::as_str) {
                claims.push(Claim::Mirror(namespace.to_string()));
            }
        }
    }
    if let Some(Value::Object(identities)) = doc.pointer("/auth/identity") {
        for (table, identity) in identities {
            claims.push(Claim::IdentityTable(table.clone()));
            if let Some(username) = identity.get("username").and_then(Value::as_str) {
                claims.push(Claim::Username(username.to_string()));
            }
        }
    }
    // A Basic credential naming a provider is read as its token.
    if let Some(Value::Object(providers)) = doc.pointer("/auth/oidc") {
        claims.extend(providers.keys().map(|name| Claim::Username(name.clone())));
    }
    claims
}

/// Decides which documents may change. `live` holds the claims of every
/// document in the configuration now; each proposal, in priority order, is
/// accepted only if its new claims conflict with no other document's current
/// ones, so the configuration stays consistent after every step. A refused
/// document keeps its live version, if any. Returns the refusals.
pub fn arbitrate(
    live: &BTreeMap<String, Vec<Claim>>,
    proposals: &[(String, Vec<Claim>)],
) -> BTreeMap<String, String> {
    let mut current = live.clone();
    let mut refused = BTreeMap::new();
    for (id, claims) in proposals {
        let conflict =
            current
                .iter()
                .filter(|(other, _)| *other != id)
                .find_map(|(other, theirs)| {
                    claims.iter().find_map(|mine| {
                        theirs
                            .iter()
                            .find(|theirs| mine.conflicts(theirs))
                            .map(|theirs| format!("{mine} conflicts with {theirs} of {other}"))
                    })
                });
        match conflict {
            Some(reason) => {
                refused.insert(id.clone(), reason);
            }
            None => {
                current.insert(id.clone(), claims.clone());
            }
        }
    }
    refused
}

/// Settings angos reads only at startup, hashed into a pod template so a
/// change to one of them, and only that, rolls the pods.
pub fn restart_hash(doc: &Value, worker: bool) -> String {
    let backend = |pointer| {
        doc.pointer(pointer)
            .and_then(Value::as_object)
            .and_then(|table| table.keys().next().cloned())
    };
    let mut inputs = json!({
        "tls": doc.pointer("/server/tls").is_some(),
        "blob_store": backend("/blob_store"),
        "metadata_store": backend("/metadata_store"),
        "job_queue": doc.pointer("/global/job_queue").is_some(),
        "sampling_rate": doc.pointer("/observability/tracing/sampling_rate"),
    });
    if worker {
        for key in [
            "max_concurrent_cache_jobs",
            "max_concurrent_replication_jobs",
            "max_concurrent_scan_jobs",
            "max_concurrent_index_jobs",
        ] {
            inputs[key] = doc
                .pointer(&format!("/global/{key}"))
                .cloned()
                .unwrap_or(Value::Null);
        }
    }
    digest(inputs.to_string().as_bytes())
}

pub fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;

    use super::*;
    use crate::crd::{Downstream, S3Storage, Scanner, Storage, Tls, WorkerPool};

    fn s3() -> Storage {
        Storage {
            s3: Some(S3Storage {
                endpoint: "http://s3".into(),
                bucket: "b".into(),
                region: "r".into(),
                key_prefix: None,
                credentials_secret: "s3".into(),
            }),
            fs: None,
        }
    }

    #[test]
    fn spec_config_cannot_override_what_the_operator_owns() {
        let spec = RegistrySpec {
            storage: Some(s3()),
            config: Some(json!({
                "server": { "port": 9999 },
                "blob_store": { "fs": { "root_dir": "/x" } },
                "global": { "prune_orphan_namespaces": true, "update_pull_time": true },
            })),
            ..Default::default()
        };
        let doc = registry_doc("r", &spec, None).unwrap();
        assert_eq!(doc["server"]["port"], json!(PORT));
        assert!(
            doc["blob_store"].get("fs").is_none(),
            "both backends set: {doc}"
        );
        assert_eq!(
            doc["global"]["prune_orphan_namespaces"],
            json!(true),
            "a default spec.config may override"
        );
        assert_eq!(doc["global"]["update_pull_time"], json!(true));
    }

    #[test]
    fn every_secret_reference_is_collected_for_the_role() {
        let spec = RegistrySpec {
            storage: Some(s3()),
            tls: Some(Tls {
                secret_name: "tls".into(),
                ..Default::default()
            }),
            token_service: Some(Default::default()),
            config: Some(
                json!({ "cache": { "redis": { "url": { "from_secret": "redis", "key": "url" }, "key_prefix": "a" } } }),
            ),
            ..Default::default()
        };
        let mut found = BTreeSet::new();
        secret_refs(&registry_doc("r", &spec, None).unwrap(), &mut found);
        assert_eq!(
            found,
            BTreeSet::from([
                "r-generated".into(),
                "redis".into(),
                "s3".into(),
                "tls".into()
            ])
        );
    }

    #[test]
    fn a_job_queue_without_workers_is_refused() {
        let spec = RegistrySpec {
            config: Some(json!({ "global": { "job_queue": {} } })),
            ..Default::default()
        };
        assert!(registry_doc("r", &spec, None).is_err());
        let spec = RegistrySpec {
            workers: vec![WorkerPool::default()],
            ..spec
        };
        let doc = registry_doc("r", &spec, None).unwrap();
        assert!(
            to_toml(&doc).unwrap().contains("[global.job_queue]"),
            "{}",
            to_toml(&doc).unwrap()
        );
    }

    #[test]
    fn the_scanner_is_granted_reads_only_where_policies_deny() {
        let spec = RegistrySpec {
            scanner: Some(Scanner::default()),
            config: Some(json!({ "repository": {
                "open": { "access_policy": { "default": "allow" } },
                "closed": { "access_policy": { "rules": ["false"] } },
                "bare": {},
            } })),
            ..Default::default()
        };
        let mut doc = registry_doc("r", &spec, None).unwrap();
        grant_scanner(&mut doc, /* global= */ true);
        assert_eq!(
            doc["global"]["access_policy"]["rules"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(
            doc["repository"]["open"]["access_policy"]
                .get("rules")
                .is_none()
        );
        assert_eq!(
            doc["repository"]["closed"]["access_policy"]["rules"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(doc["repository"]["bare"].get("access_policy").is_none());
        assert!(validate(&doc, &Known::new(&doc)).is_empty());
    }

    #[test]
    fn a_repository_renders_with_quoted_keys_and_references() {
        let spec = RepositorySpec {
            upstream_namespace: Some("docker.io".into()),
            upstreams: vec![Endpoint {
                url: "https://registry-1.docker.io".into(),
                credentials_secret: Some("hub".into()),
                ..Default::default()
            }],
            downstreams: vec![Downstream {
                name: "eu".into(),
                endpoint: Endpoint {
                    url: "https://eu".into(),
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        };
        let doc = repository_doc("team/app", &spec, None, &[]).unwrap();
        let toml = to_toml(&doc).unwrap();
        let parsed: toml::Table = toml.parse().unwrap();
        assert_eq!(
            parsed["repository"]["team/app"]["upstream"][0]["password"]["from_secret"].as_str(),
            Some("hub")
        );
        assert_eq!(
            parsed["repository"]["team/app"]["downstream"][0]["name"].as_str(),
            Some("eu")
        );
        assert_eq!(
            claims(&doc),
            vec![
                Claim::Repository("team/app".into()),
                Claim::Mirror("docker.io".into())
            ]
        );
    }

    #[test]
    fn pulls_render_one_rule_per_namespace_ahead_of_the_others() {
        let account = |namespace: &str, name: Option<&str>| ServiceAccountRef {
            namespace: namespace.into(),
            name: name.map(Into::into),
        };
        let spec = |default: Option<&str>, accounts: Vec<ServiceAccountRef>| RepositorySpec {
            access_policy: Some(AccessPolicy {
                default: default.map(Into::into),
                rules: vec!["identity.username == 'ci'".into()],
                service_accounts: accounts,
                binding_namespace_selector: Some(LabelSelector::default()),
            }),
            ..Default::default()
        };
        let owned = vec![account("apps", Some("puller")), account("o'k", None)];
        let bound = [
            account("apps", Some("worker")),
            account("apps", Some("puller")),
            account("o'k", Some("x")),
            account("team-a", None),
        ];
        let doc =
            repository_doc("team/app", &spec(None, owned.clone()), Some("kube"), &bound).unwrap();
        assert!(validate(&doc, &Known::new(&doc)).is_empty());
        let rules = doc["repository"]["team/app"]["access_policy"]["rules"]
            .as_array()
            .unwrap();
        let pull = |subject: &str| {
            format!(
                r#"identity.oidc != null && identity.oidc.provider_name == "kube" && identity.oidc.claims["sub"]{subject} && request.action in ["get-manifest", "get-blob"]"#
            )
        };
        assert_eq!(
            *rules,
            vec![
                json!(pull(
                    r#" in ["system:serviceaccount:apps:puller","system:serviceaccount:apps:worker"]"#
                )),
                json!(pull(r#".startsWith("system:serviceaccount:o'k:")"#)),
                json!(pull(r#".startsWith("system:serviceaccount:team-a:")"#)),
                json!("identity.username == 'ci'"),
            ]
        );

        let error = repository_doc("team/app", &spec(None, Vec::new()), None, &[]).unwrap_err();
        assert!(error.contains("kubernetesOidc"), "{error}");
        let error =
            repository_doc("team/app", &spec(Some("allow"), owned), Some("kube"), &[]).unwrap_err();
        assert!(error.contains("deny default"), "{error}");
    }

    #[test]
    fn validation_catches_what_angos_would_refuse() {
        let doc = json!({
            "global": { "access_policy": { "default": "maybe", "rules": ["identity.username =="] } },
            "repository": { "a": {
                "immutable_tags_exclusions": ["("],
                "event_webhooks": ["missing"],
                "scan": { "default": "scan" },
            } },
        });
        let errors = validate(&doc, &Known::default());
        assert_eq!(errors.len(), 5, "{errors:#?}");
        assert!(
            errors
                .iter()
                .any(|error| error.starts_with("global.access_policy.rules[0] is not CEL")),
            "{errors:#?}"
        );
    }

    /// Each of these makes angos 1.14 refuse the merged configuration.
    #[test]
    fn validation_catches_image_policies_angos_would_refuse() {
        let known = Known {
            scan: true,
            ..Known::default()
        };
        let refused = |repository: Value| {
            let errors = validate(&json!({ "repository": { "r": repository } }), &known);
            assert_eq!(errors.len(), 1, "{repository}: {errors:#?}");
        };
        refused(json!({ "scan": {} }));
        refused(json!({ "index": {} }));
        refused(json!({ "scan": { "default": "skip", "rules": ["image.last_pulled_at > 0"] } }));
        let pull_times = Known {
            update_pull_time: true,
            ..known
        };
        let doc = json!({
            "global": { "scan": { "url": "http://s" } },
            "repository": { "r": { "index": { "rules": ["top_pulled(5)"] } } },
        });
        assert!(validate(&doc, &pull_times).is_empty());
        let mtls = RegistrySpec {
            tls: Some(Tls {
                secret_name: "tls".into(),
                client_auth: Some(ClientAuth::Required),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(registry_doc("r", &mtls, None).is_err());
    }

    #[test]
    fn arbitration_keeps_the_configuration_consistent() {
        let repo = |name: &str| vec![Claim::Repository(name.into())];
        let live = BTreeMap::from([
            ("old".to_string(), repo("team")),
            ("other".to_string(), repo("other")),
        ]);
        // `other` moving under `team` is refused, so its live version stays,
        // and `new` may not take `team/x` while `team` is live.
        let refused = arbitrate(
            &live,
            &[
                ("other".into(), repo("team/x")),
                ("new".into(), repo("team/x")),
                ("fresh".into(), repo("fresh")),
            ],
        );
        assert_eq!(refused.keys().collect::<Vec<_>>(), ["new", "other"]);
        // Once `old` is gone, the overlap is free to take.
        let live = BTreeMap::from([("other".to_string(), repo("other"))]);
        assert!(arbitrate(&live, &[("other".into(), repo("team/x"))]).is_empty());
        assert!(!Claim::Repository("team".into()).conflicts(&Claim::Repository("teams".into())));
    }

    #[test]
    fn only_startup_settings_change_the_restart_hash() {
        let doc = json!({ "global": { "update_pull_time": true }, "blob_store": { "s3": {} } });
        let mut changed = doc.clone();
        changed["global"]["update_pull_time"] = json!(false);
        assert_eq!(restart_hash(&doc, false), restart_hash(&changed, false));
        changed["blob_store"] = json!({ "fs": {} });
        assert_ne!(restart_hash(&doc, false), restart_hash(&changed, false));
        let mut workers = doc.clone();
        workers["global"]["max_concurrent_cache_jobs"] = json!(8);
        assert_eq!(restart_hash(&doc, false), restart_hash(&workers, false));
        assert_ne!(restart_hash(&doc, true), restart_hash(&workers, true));
    }

    #[test]
    fn only_an_in_cluster_issuer_gets_the_service_account_token() {
        assert!(in_cluster("https://kubernetes.default.svc.cluster.local"));
        assert!(in_cluster("https://kubernetes.default.svc:443"));
        assert!(!in_cluster(
            "https://oidc.eks.eu-west-1.amazonaws.com/id/ABC"
        ));
        assert!(!in_cluster("https://kubernetes.default.svcevil.example"));
    }
}
