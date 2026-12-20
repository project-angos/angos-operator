//! Reconciles a Registry together with its Repositories and Identities: one
//! pass renders every configuration document with a view of all of them, so
//! a conflicting or invalid resource is refused before angos would refuse the
//! whole merged configuration and stop applying everyone else's changes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::sync::Arc;
use std::time::Duration;

use http::Request;
use k8s_openapi::ByteString;
use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::api::batch::v1::CronJob;
use k8s_openapi::api::core::v1::{ConfigMap, Namespace, Secret, Service, ServiceAccount};
use k8s_openapi::api::rbac::v1::{ClusterRoleBinding, Role, RoleBinding};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{Condition, OwnerReference, Time};
use k8s_openapi::jiff::Timestamp;
use kube::api::{
    Api, ApiResource, DeleteParams, DynamicObject, GroupVersionKind, ListParams, Patch, PatchParams,
};
use kube::core::{PartialObjectMeta, Selector};
use kube::runtime::controller::{Action, Controller};
use kube::runtime::events::{self, EventType, Recorder};
use kube::runtime::finalizer::{Event, finalizer};
use kube::runtime::reflector::ObjectRef;
use kube::runtime::{PredicateConfig, predicates, reflector, watcher};
use kube::{Client, Resource, ResourceExt};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tracing::{info, warn};

use crate::crd::{
    ChildStatus, Identity, Registry, RegistryStatus, Repository, RepositoryBinding,
    ServiceAccountRef,
};
use crate::credentials;
use crate::metrics;
use crate::render::{self, Claim, Known};
use crate::workloads::{self, CLAIMS_ANNOTATION, MANAGER};

const FINALIZER: &str = "angos.dev/cleanup";
/// A backstop for what no watch reports, such as a new service-account issuer.
const RESYNC: Duration = Duration::from_secs(300);
/// Well under the 1 MiB a ConfigMap holds. RepositoryBindings of other
/// namespaces add to a Repository's document, so one too large is refused
/// alone rather than failing every write of its Registry.
const MAX_DOCUMENT: usize = 512 * 1024;

pub struct Context {
    pub client: Client,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Kube(#[from] kube::Error),
    #[error("{0}")]
    Other(String),
}

pub async fn run(context: Arc<Context>) {
    use futures::{StreamExt, future};
    use kube::runtime::WatchStreamExt;
    let client = context.client.clone();
    let managed =
        watcher::Config::default().labels(&format!("app.kubernetes.io/managed-by={MANAGER}"));
    let parent = |registry: &str, namespace: Option<String>| {
        Some(ObjectRef::<Registry>::new(registry).within(&namespace?))
    };
    // A namespace's labels decide whether Repositories accept its bindings.
    let namespaces = watcher(
        Api::<Namespace>::all(client.clone()),
        watcher::Config::default(),
    )
    .default_backoff()
    .applied_objects()
    .predicate_filter(predicates::labels, PredicateConfig::default())
    .filter_map(|namespace| future::ready(namespace.ok().map(drop)));
    let (identities, writer) = reflector::store();
    let identity_events = reflector(
        writer,
        watcher(
            Api::<Identity>::all(client.clone()),
            watcher::Config::default(),
        ),
    )
    .touched_objects();
    Controller::new(
        Api::<Registry>::all(client.clone()),
        watcher::Config::default(),
    )
    .owns(Api::<Deployment>::all(client.clone()), managed.clone())
    .owns(Api::<Service>::all(client.clone()), managed.clone())
    .owns(Api::<CronJob>::all(client.clone()), managed.clone())
    .owns(Api::<ConfigMap>::all(client.clone()), managed.clone())
    .owns(Api::<Secret>::all(client.clone()), managed.clone())
    .owns(Api::<Role>::all(client.clone()), managed)
    .watches(
        Api::<Repository>::all(client.clone()),
        watcher::Config::default(),
        move |repository| parent(&repository.spec.registry, repository.namespace()),
    )
    .watches_stream(identity_events, move |identity| {
        parent(&identity.spec.registry, identity.namespace())
    })
    // Metadata only: the watch never receives a Secret's data.
    .watches(
        Api::<PartialObjectMeta<Secret>>::all(client.clone()),
        watcher::Config::default(),
        move |secret| password_readers(&identities.state(), &secret),
    )
    .watches(
        Api::<RepositoryBinding>::all(client.clone()),
        watcher::Config::default(),
        |binding| {
            let registry = &binding.spec.registry_ref;
            Some(ObjectRef::<Registry>::new(&registry.name).within(&registry.namespace))
        },
    )
    .reconcile_all_on(namespaces)
    .shutdown_on_signal()
    .run(
        |registry, context| metrics::measure("registry", reconcile(registry, context)),
        error_policy,
        context,
    )
    .for_each(|result| async move {
        if let Err(error) = result {
            warn!(%error, "registry reconcile failed");
        }
    })
    .await;
}

fn error_policy(registry: Arc<Registry>, error: &Error, _: Arc<Context>) -> Action {
    warn!(registry = %registry.name_any(), %error, "retrying");
    Action::requeue(Duration::from_secs(30))
}

async fn reconcile(registry: Arc<Registry>, context: Arc<Context>) -> Result<Action, Error> {
    let api: Api<Registry> = Api::namespaced(
        context.client.clone(),
        &registry.namespace().unwrap_or_default(),
    );
    finalizer(&api, FINALIZER, registry, |event| async {
        match event {
            Event::Apply(registry) => apply_registry(&registry, &context.client).await,
            Event::Cleanup(registry) => {
                // The one cluster-scoped object, which no owner reference can collect.
                delete(
                    &Api::<ClusterRoleBinding>::all(context.client.clone()),
                    &workloads::discovery_binding_name(&registry),
                )
                .await?;
                let message = format!(
                    "Registry {}/{} is deleted",
                    registry.namespace().unwrap_or_default(),
                    registry.name_any()
                );
                for binding in bindings_of(&context.client, &registry).await? {
                    report_binding(
                        &context.client,
                        &binding,
                        /* ok= */ false,
                        "NotFound",
                        message.clone(),
                    )
                    .await?;
                }
                Ok(Action::await_change())
            }
        }
    })
    .await
    .map_err(|error| Error::Other(error.to_string()))
}

/// A Repository or Identity, rendered.
struct Child {
    snippet: String,
    owner: OwnerReference,
    order: (Option<Time>, String),
    /// The repository key or username, as it will appear in the configuration.
    rendered_name: String,
    secret_name: Option<String>,
    document: Result<(Value, Vec<Claim>), String>,
    status: StatusTarget,
}

enum StatusTarget {
    Repository(Box<Repository>),
    Identity(Box<Identity>),
}

/// An identity's password and the Secret holding it.
struct Password {
    value: String,
    /// Changes with the password: the resourceVersion of its Secret.
    version: String,
    secret: String,
}

async fn apply_registry(registry: &Registry, client: &Client) -> Result<Action, Error> {
    use kube::core::SelectorExt;
    let name = registry.name_any();
    let namespace = registry.namespace().unwrap_or_default();
    let spec = &registry.spec;
    let secrets: Api<Secret> = Api::namespaced(client.clone(), &namespace);
    let config_maps: Api<ConfigMap> = Api::namespaced(client.clone(), &namespace);
    let selector = workloads::selector(&name);

    // The Registry's own document comes first: a mistake there stops the
    // pass before anything is written.
    let issuer = match &spec.kubernetes_oidc {
        Some(oidc) if oidc.issuer.is_none() => discover_issuer(client).await,
        _ => None,
    };
    let mut registry_doc = match render::registry_doc(&name, spec, issuer.as_deref()) {
        Ok(doc) => doc,
        Err(error) => return refuse(registry, client, error).await,
    };
    if spec.scanner.is_some() {
        render::grant_scanner(&mut registry_doc, /* global= */ true);
        if let Err(error) = render::scanner_doc(&name, &namespace, spec) {
            return refuse(registry, client, error).await;
        }
    }
    let known = Known::new(&registry_doc);
    let errors = render::validate(&registry_doc, &known);
    if !errors.is_empty() {
        return refuse(registry, client, errors.join("; ")).await;
    }

    let generated_name = render::generated_secret(&name);
    let mut generated = read_secret(&secrets, &generated_name)
        .await?
        .map(|(data, _)| data)
        .unwrap_or_default();
    let hosts = pull_hosts(registry);
    let mut children = Vec::new();

    let identities: Api<Identity> = Api::namespaced(client.clone(), &namespace);
    let mut live_hashes = BTreeSet::new();
    for identity in identities.list(&ListParams::default()).await? {
        if identity.spec.registry != name {
            continue;
        }
        let table = identity.name_any();
        let username = identity
            .spec
            .username
            .clone()
            .unwrap_or_else(|| table.clone());
        let password = identity_password(&identity, &secrets, &hosts).await?;
        let document = match &password {
            Ok(password) => {
                let key = render::hash_key(&table);
                live_hashes.extend([key.clone(), format!("{key}.version")]);
                refresh_hash(&mut generated, &key, &password.value, &password.version).await?;
                let doc = render::identity_doc(
                    &table,
                    &username,
                    render::secret_ref(&generated_name, &key),
                );
                let claims = render::claims(&doc);
                Ok((doc, claims))
            }
            Err(error) => Err(error.clone()),
        };
        children.push(Child {
            snippet: format!("{name}-config-identity-{table}"),
            owner: identity
                .controller_owner_ref(&())
                .expect("listed objects have a uid"),
            order: (identity.metadata.creation_timestamp.clone(), table),
            rendered_name: username,
            secret_name: password.ok().map(|password| password.secret),
            document,
            status: StatusTarget::Identity(Box::new(identity)),
        });
    }

    let oidc_provider = spec.kubernetes_oidc.as_ref().map(|oidc| {
        oidc.provider_name
            .as_deref()
            .unwrap_or(render::DEFAULT_PROVIDER)
    });
    let repository_bindings = bindings_of(client, registry).await?;
    let labels: BTreeMap<String, BTreeMap<String, String>> = if repository_bindings.is_empty() {
        BTreeMap::new()
    } else {
        Api::<Namespace>::all(client.clone())
            .list_metadata(&ListParams::default())
            .await?
            .into_iter()
            .map(|namespace| {
                let name = namespace.name_any();
                (name, namespace.metadata.labels.unwrap_or_default())
            })
            .collect()
    };
    let no_labels = BTreeMap::new();
    let mut targets: Vec<Option<BindingTarget>> =
        repository_bindings.iter().map(|_| None).collect();
    let repositories: Api<Repository> = Api::namespaced(client.clone(), &namespace);
    for repository in repositories.list(&ListParams::default()).await? {
        if repository.spec.registry != name {
            continue;
        }
        let key = repository
            .spec
            .name
            .clone()
            .unwrap_or_else(|| repository.name_any());
        let snippet = format!("{name}-config-repository-{}", repository.name_any());
        let selector = repository
            .spec
            .access_policy
            .as_ref()
            .and_then(|policy| policy.binding_namespace_selector.clone())
            .map(Selector::try_from)
            .transpose()
            .map_err(|error| format!("accessPolicy.bindingNamespaceSelector: {error}"));
        let mut bound = Vec::new();
        for (binding, target) in repository_bindings.iter().zip(&mut targets) {
            if binding.spec.repository != key {
                continue;
            }
            let from = binding.namespace().unwrap_or_default();
            let accepted = matches!(&selector, Ok(Some(selector))
                if selector.matches(labels.get(&from).unwrap_or(&no_labels)));
            if accepted && binding.spec.service_accounts.is_empty() {
                bound.push(ServiceAccountRef {
                    namespace: from.clone(),
                    name: None,
                });
            } else if accepted {
                bound.extend(binding.spec.service_accounts.iter().map(|account| {
                    ServiceAccountRef {
                        namespace: from.clone(),
                        name: Some(account.clone()),
                    }
                }));
            }
            *target = Some(BindingTarget {
                snippet: snippet.clone(),
                repository: repository.name_any(),
                accepted,
            });
        }
        let document = selector
            .and_then(|_| render::repository_doc(&key, &repository.spec, oidc_provider, &bound))
            .and_then(|mut doc| {
                if spec.scanner.is_some() {
                    render::grant_scanner(&mut doc, /* global= */ false);
                }
                let size = render::to_toml(&doc)?.len();
                if size > MAX_DOCUMENT {
                    return Err(format!(
                        "renders to {size} bytes, over the {MAX_DOCUMENT} a document may take"
                    ));
                }
                match render::validate(&doc, &known) {
                    errors if errors.is_empty() => {
                        let claims = render::claims(&doc);
                        Ok((doc, claims))
                    }
                    errors => Err(errors.join("; ")),
                }
            });
        children.push(Child {
            snippet,
            owner: repository
                .controller_owner_ref(&())
                .expect("listed objects have a uid"),
            order: (
                repository.metadata.creation_timestamp.clone(),
                repository.name_any(),
            ),
            rendered_name: key,
            secret_name: None,
            document,
            status: StatusTarget::Repository(Box::new(repository)),
        });
    }
    children.sort_by(|a, b| a.order.cmp(&b.order));

    // What angos reads now, by document: only a document still wanted keeps
    // its claims, the others are about to be deleted.
    let registry_snippet = format!("{name}-config-registry");
    let wanted: BTreeSet<&str> = children
        .iter()
        .map(|child| child.snippet.as_str())
        .chain([registry_snippet.as_str()])
        .collect();
    let existing: BTreeMap<String, ConfigMap> = config_maps
        .list(&ListParams::default().labels(&format!("{}={name}", workloads::CONFIG_LABEL)))
        .await?
        .into_iter()
        .map(|config_map| (config_map.name_any(), config_map))
        .collect();
    let live: BTreeMap<String, Vec<Claim>> = existing
        .iter()
        .filter(|(snippet, _)| wanted.contains(snippet.as_str()))
        .map(|(snippet, config_map)| {
            let claims = config_map
                .annotations()
                .get(CLAIMS_ANNOTATION)
                .and_then(|claims| serde_json::from_str(claims).ok());
            (snippet.clone(), claims.unwrap_or_default())
        })
        .collect();
    let mut proposals = vec![(registry_snippet.clone(), render::claims(&registry_doc))];
    proposals.extend(children.iter().filter_map(|child| {
        Some((
            child.snippet.clone(),
            child.document.as_ref().ok()?.1.clone(),
        ))
    }));
    let refused = render::arbitrate(&live, &proposals);
    if let Some(reason) = refused.get(&registry_snippet) {
        return refuse(registry, client, format!("spec.config: {reason}")).await;
    }

    // The documents angos will merge: every accepted one, and the live
    // version of every refused one.
    let mut documents: BTreeMap<String, String> = BTreeMap::new();
    let mut writes: Vec<ConfigMap> = Vec::new();
    let registry_owner = registry
        .controller_owner_ref(&())
        .expect("a reconciled Registry has a uid");
    let registry_claims = render::claims(&registry_doc);
    let accepted = children
        .iter()
        .filter(|child| !refused.contains_key(&child.snippet))
        .filter_map(|child| {
            child
                .document
                .as_ref()
                .ok()
                .map(|(doc, claims)| (&child.snippet, doc, claims, &child.owner))
        })
        .chain([(
            &registry_snippet,
            &registry_doc,
            &registry_claims,
            &registry_owner,
        )]);
    for (snippet, doc, claims, owner) in accepted {
        let toml = render::to_toml(doc).map_err(Error::Other)?;
        writes.push(workloads::snippet(
            registry,
            snippet,
            owner.clone(),
            toml.clone(),
            claims,
        ));
        documents.insert(snippet.clone(), toml);
    }
    for child in &children {
        if !documents.contains_key(&child.snippet)
            && let Some(toml) = existing
                .get(&child.snippet)
                .and_then(|config_map| config_map.data.as_ref()?.get("config.toml"))
        {
            documents.insert(child.snippet.clone(), toml.clone());
        }
    }
    let mut referenced = BTreeSet::new();
    for toml in documents.values() {
        if let Ok(doc) = toml::from_str::<Value>(toml) {
            render::secret_refs(&doc, &mut referenced);
        }
    }

    // Generated secrets, then read access to every referenced Secret, then
    // the documents themselves: angos must never see a reference before it
    // may read it.
    generated.retain(|key, _| !key.starts_with("identity-") || live_hashes.contains(key));
    if spec
        .token_service
        .as_ref()
        .is_some_and(|token| token.signing_key.is_none())
    {
        generated
            .entry("token-signing-key".to_string())
            .or_insert_with(credentials::signing_key);
    }
    let mut keep_secrets = BTreeSet::from([generated_name.clone()]);
    if spec.scanner.is_some() {
        let scanner_name = render::scanner_secret(&name);
        let mut scanner = read_secret(&secrets, &scanner_name)
            .await?
            .map(|(data, _)| data)
            .unwrap_or_default();
        scanner
            .entry("token".to_string())
            .or_insert_with(credentials::password);
        let password = scanner
            .entry("password".to_string())
            .or_insert_with(credentials::password)
            .clone();
        let applied = apply(
            &secrets,
            &workloads::secret(registry, &scanner_name, "scanner", scanner),
        )
        .await?;
        refresh_hash(
            &mut generated,
            "scanner-password-hash",
            &password,
            &applied.metadata.resource_version.unwrap_or_default(),
        )
        .await?;
        keep_secrets.insert(scanner_name);
    }
    apply(
        &secrets,
        &workloads::secret(registry, &generated_name, "server", generated),
    )
    .await?;

    let accounts: Api<ServiceAccount> = Api::namespaced(client.clone(), &namespace);
    let roles: Api<Role> = Api::namespaced(client.clone(), &namespace);
    let bindings: Api<RoleBinding> = Api::namespaced(client.clone(), &namespace);
    apply(
        &accounts,
        &workloads::service_account(registry, &name, "server"),
    )
    .await?;
    apply(
        &roles,
        &workloads::registry_role(registry, &referenced.into_iter().collect::<Vec<_>>()),
    )
    .await?;
    apply(
        &bindings,
        &workloads::role_binding(registry, &name, "server"),
    )
    .await?;
    let mut keep_rbac = BTreeSet::from([name.clone()]);

    for config_map in &writes {
        apply(&config_maps, config_map).await?;
    }
    let mut keep_config_maps: BTreeSet<String> = documents.keys().cloned().collect();

    // Workloads. Only a setting angos reads at startup changes a pod template.
    if let Some(claim) = workloads::data(registry) {
        apply(&Api::namespaced(client.clone(), &namespace), &claim).await?;
    }
    let deployments: Api<Deployment> = Api::namespaced(client.clone(), &namespace);
    let services: Api<Service> = Api::namespaced(client.clone(), &namespace);
    let server = apply(
        &deployments,
        &workloads::server(
            registry,
            &render::restart_hash(&registry_doc, /* worker= */ false),
        ),
    )
    .await?;
    apply(&services, &workloads::service(registry)).await?;
    let mut keep_deployments = BTreeSet::from([name.clone()]);
    let mut keep_services = BTreeSet::from([name.clone()]);

    let worker_restart = render::restart_hash(&registry_doc, /* worker= */ true);
    let scaled_objects = keda(client, &namespace);
    let mut keep_scaled = BTreeSet::new();
    for pool in &spec.workers {
        let worker = workloads::worker(registry, pool, &worker_restart);
        keep_deployments.insert(worker.name_any());
        apply(&deployments, &worker).await?;
        if let Some(scaled) = workloads::scaled_object(registry, pool) {
            let scaled_name = worker.name_any();
            scaled_objects
                .patch(
                    &scaled_name,
                    &PatchParams::apply(MANAGER).force(),
                    &Patch::Apply(&scaled),
                )
                .await?;
            keep_scaled.insert(scaled_name);
        }
    }

    if let Some((deployment, service, config)) = workloads::scanner(registry) {
        let scanner_name = workloads::scanner_name(&name);
        apply(
            &accounts,
            &workloads::service_account(registry, &scanner_name, "scanner"),
        )
        .await?;
        apply(&roles, &workloads::scanner_role(registry)).await?;
        apply(
            &bindings,
            &workloads::role_binding(registry, &scanner_name, "scanner"),
        )
        .await?;
        apply(&config_maps, &config).await?;
        apply(&deployments, &deployment).await?;
        apply(&services, &service).await?;
        keep_config_maps.insert(config.name_any());
        keep_deployments.insert(scanner_name.clone());
        keep_services.insert(scanner_name.clone());
        keep_rbac.insert(scanner_name);
    }

    let cron_jobs: Api<CronJob> = Api::namespaced(client.clone(), &namespace);
    let mut keep_cron_jobs = BTreeSet::new();
    for (job, command, schedule) in workloads::maintenance(registry) {
        let cron_job = workloads::cron_job(registry, job, &command, schedule);
        keep_cron_jobs.insert(cron_job.name_any());
        apply(&cron_jobs, &cron_job).await?;
    }

    let cluster_bindings: Api<ClusterRoleBinding> = Api::all(client.clone());
    if spec.kubernetes_oidc.is_some() {
        apply(&cluster_bindings, &workloads::discovery_binding(registry)).await?;
    } else {
        delete(
            &cluster_bindings,
            &workloads::discovery_binding_name(registry),
        )
        .await?;
    }

    // Whatever was made for a setting since removed goes. The data volume is
    // never deleted.
    prune(&deployments, &selector, &keep_deployments).await?;
    prune(&services, &selector, &keep_services).await?;
    prune(&cron_jobs, &selector, &keep_cron_jobs).await?;
    prune(&config_maps, &selector, &keep_config_maps).await?;
    prune(&secrets, &selector, &keep_secrets).await?;
    prune(&bindings, &selector, &keep_rbac).await?;
    prune(&roles, &selector, &keep_rbac).await?;
    prune(&accounts, &selector, &keep_rbac).await?;
    match prune(&scaled_objects, &selector, &keep_scaled).await {
        // KEDA is not installed, so there is nothing of it to remove.
        Err(kube::Error::Api(status)) if status.is_not_found() && keep_scaled.is_empty() => {}
        result => result?,
    }

    // Statuses.
    let (mut rendered_repositories, mut rendered_identities) = (0, 0);
    for child in &children {
        let live = documents.contains_key(&child.snippet);
        let (ok, reason, message) = match (&child.document, refused.get(&child.snippet)) {
            (Err(error), _) => (false, "Invalid", error.clone()),
            (Ok(_), Some(conflict)) => (false, "Conflict", conflict.clone()),
            (Ok(_), None) => (
                true,
                "Rendered",
                format!("rendered into ConfigMap {}", child.snippet),
            ),
        };
        let message = if !ok && live {
            format!("{message}; the previously rendered version stays in effect")
        } else {
            message
        };
        let rendered_name = ok.then(|| child.rendered_name.clone());
        match &child.status {
            StatusTarget::Repository(repository) => {
                rendered_repositories += u32::from(live);
                let status = child_status(
                    repository.status.as_ref(),
                    repository.meta().generation,
                    ok,
                    reason,
                    message,
                    rendered_name,
                    None,
                );
                patch_status(
                    &repositories,
                    repository,
                    repository.status.as_ref(),
                    status,
                )
                .await?;
            }
            StatusTarget::Identity(identity) => {
                rendered_identities += u32::from(live);
                let status = child_status(
                    identity.status.as_ref(),
                    identity.meta().generation,
                    ok,
                    reason,
                    message,
                    rendered_name,
                    child.secret_name.clone(),
                );
                patch_status(&identities, identity, identity.status.as_ref(), status).await?;
            }
        }
    }
    for (binding, target) in repository_bindings.iter().zip(&targets) {
        let (ok, reason, message) = match target {
            None => (
                false,
                "NotFound",
                format!(
                    "no Repository of Registry {namespace}/{name} has the key {}",
                    binding.spec.repository
                ),
            ),
            Some(target)
                if refused.contains_key(&target.snippet)
                    || children.iter().any(|child| {
                        child.snippet == target.snippet && child.document.is_err()
                    }) =>
            {
                (
                    false,
                    "RepositoryRefused",
                    format!(
                        "Repository {namespace}/{} is refused; see its status",
                        target.repository
                    ),
                )
            }
            Some(target) if target.accepted => (
                true,
                "Rendered",
                format!("rendered into ConfigMap {}", target.snippet),
            ),
            Some(target) => (
                false,
                "NotAllowed",
                format!(
                    "Repository {namespace}/{} accepts no binding from namespace {}",
                    target.repository,
                    binding.namespace().unwrap_or_default()
                ),
            ),
        };
        report_binding(client, binding, ok, reason, message).await?;
    }
    let ready_replicas = server
        .status
        .as_ref()
        .and_then(|status| status.ready_replicas)
        .unwrap_or(0);
    let previous = registry.status.clone().unwrap_or_default();
    let generation = registry.meta().generation;
    let status = RegistryStatus {
        observed_generation: generation,
        conditions: vec![
            condition(
                &previous.conditions,
                "Configured",
                true,
                "Rendered",
                "every document is rendered".to_string(),
                generation,
            ),
            if ready_replicas > 0 {
                condition(
                    &previous.conditions,
                    "Ready",
                    true,
                    "Available",
                    format!("{ready_replicas} server replicas ready"),
                    generation,
                )
            } else {
                condition(
                    &previous.conditions,
                    "Ready",
                    false,
                    "Unavailable",
                    "no server replica is ready".to_string(),
                    generation,
                )
            },
        ],
        ready_replicas: Some(ready_replicas),
        endpoint: Some(render::service_url(&name, &namespace, spec.tls.is_some())),
        repositories: rendered_repositories,
        identities: rendered_identities,
    };
    let registries: Api<Registry> = Api::namespaced(client.clone(), &namespace);
    patch_status(&registries, registry, registry.status.as_ref(), status).await?;
    info!(registry = %name, %namespace, documents = documents.len(), "reconciled");
    Ok(Action::requeue(RESYNC))
}

/// Records why the Registry's own configuration cannot apply, and leaves
/// every object as it is.
async fn refuse(registry: &Registry, client: &Client, message: String) -> Result<Action, Error> {
    warn!(registry = %registry.name_any(), %message, "configuration refused");
    let previous = registry.status.clone().unwrap_or_default();
    let generation = registry.meta().generation;
    let mut conditions: Vec<Condition> = previous
        .conditions
        .iter()
        .filter(|c| c.type_ != "Configured")
        .cloned()
        .collect();
    conditions.push(condition(
        &previous.conditions,
        "Configured",
        false,
        "Invalid",
        message,
        generation,
    ));
    let status = RegistryStatus {
        conditions,
        ..previous
    };
    let api: Api<Registry> =
        Api::namespaced(client.clone(), &registry.namespace().unwrap_or_default());
    patch_status(&api, registry, registry.status.as_ref(), status).await?;
    Ok(Action::requeue(RESYNC))
}

/// The password of an identity, or why there is none. A generated password
/// lands in a kubernetes.io/dockerconfigjson Secret workloads can pull with.
async fn identity_password(
    identity: &Identity,
    secrets: &Api<Secret>,
    hosts: &[String],
) -> Result<Result<Password, String>, Error> {
    if let Some(reference) = &identity.spec.password_secret {
        let Some((mut data, version)) = read_secret(secrets, &reference.name).await? else {
            return Ok(Err(format!("Secret {} does not exist", reference.name)));
        };
        return Ok(match data.remove(&reference.key) {
            Some(value) if !value.is_empty() => Ok(Password {
                value,
                version,
                secret: reference.name.clone(),
            }),
            _ => Err(format!(
                "Secret {} has no key {}",
                reference.name, reference.key
            )),
        });
    }
    let name = password_secret(identity);
    let password = read_secret(secrets, &name)
        .await?
        .and_then(|(mut data, _)| data.remove("password"))
        .filter(|password| !password.is_empty())
        .unwrap_or_else(credentials::password);
    let username = identity
        .spec
        .username
        .clone()
        .unwrap_or_else(|| identity.name_any());
    let data = BTreeMap::from([
        ("username".to_string(), username.clone()),
        ("password".to_string(), password.clone()),
        (
            ".dockerconfigjson".to_string(),
            credentials::docker_config(hosts, &username, &password),
        ),
    ]);
    let mut secret: Secret = serde_json::from_value(json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "type": "kubernetes.io/dockerconfigjson",
        "metadata": {
            "name": name,
            "namespace": identity.namespace(),
            "labels": { "app.kubernetes.io/managed-by": MANAGER, "angos.dev/identity": identity.name_any() },
            "ownerReferences": [identity.controller_owner_ref(&())],
        },
    }))
    .map_err(|e| Error::Other(e.to_string()))?;
    secret.data = Some(
        data.into_iter()
            .map(|(key, value)| (key, ByteString(value.into_bytes())))
            .collect(),
    );
    let version = apply(secrets, &secret)
        .await?
        .metadata
        .resource_version
        .unwrap_or_default();
    Ok(Ok(Password {
        value: password,
        version,
        secret: name,
    }))
}

/// The Secret an identity's password is read from: its `passwordSecret`, or
/// the one generated for it.
fn password_secret(identity: &Identity) -> String {
    match &identity.spec.password_secret {
        Some(reference) => reference.name.clone(),
        None => format!("{}-credentials", identity.name_any()),
    }
}

/// The Registries with an identity whose password `secret` holds. angos
/// follows every other Secret a configuration references by itself.
fn password_readers(
    identities: &[Arc<Identity>],
    secret: &PartialObjectMeta<Secret>,
) -> Vec<ObjectRef<Registry>> {
    identities
        .iter()
        .filter(|identity| {
            identity.namespace() == secret.namespace()
                && password_secret(identity) == secret.name_any()
        })
        .filter_map(|identity| {
            Some(ObjectRef::new(&identity.spec.registry).within(&identity.namespace()?))
        })
        .collect()
}

/// Hosts a generated pull secret signs in to: the public names and the Service.
fn pull_hosts(registry: &Registry) -> Vec<String> {
    let mut hosts = registry.spec.hostnames.clone();
    hosts.push(format!(
        "{}.{}.svc:{}",
        registry.name_any(),
        registry.namespace().unwrap_or_default(),
        render::PORT
    ));
    hosts
}

/// Keeps the Argon2 hash under `key` current with `password`. `version` is
/// the resourceVersion of the Secret holding the password, so an unchanged
/// one costs no hashing, and nothing derived from the password is stored
/// beside the hash for an attacker to brute-force faster than Argon2.
async fn refresh_hash(
    generated: &mut BTreeMap<String, String>,
    key: &str,
    password: &str,
    version: &str,
) -> Result<(), Error> {
    let version_key = format!("{key}.version");
    if generated.get(&version_key).map(String::as_str) == Some(version)
        && generated.contains_key(key)
    {
        return Ok(());
    }
    let (password, existing) = (password.to_string(), generated.get(key).cloned());
    // Argon2 at angos' cost takes tens of milliseconds of CPU.
    let hash = tokio::task::spawn_blocking(move || match existing {
        Some(hash) if credentials::verifies(&hash, &password) => Ok(hash),
        _ => credentials::hash(&password),
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
    .map_err(Error::Other)?;
    generated.insert(key.to_string(), hash);
    generated.insert(version_key, version.to_string());
    Ok(())
}

async fn read_secret(
    api: &Api<Secret>,
    name: &str,
) -> Result<Option<(BTreeMap<String, String>, String)>, Error> {
    Ok(api.get_opt(name).await?.map(|secret| {
        let data = secret
            .data
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(key, value)| Some((key, String::from_utf8(value.0).ok()?)))
            .collect();
        (data, secret.metadata.resource_version.unwrap_or_default())
    }))
}

/// The `iss` of this cluster's service-account tokens, from the API server's
/// discovery document.
async fn discover_issuer(client: &Client) -> Option<String> {
    let request = Request::get("/.well-known/openid-configuration")
        .body(Vec::new())
        .ok()?;
    match client.request::<Value>(request).await {
        Ok(document) => document.get("issuer")?.as_str().map(str::to_string),
        Err(error) => {
            warn!(%error, "service-account issuer discovery failed");
            None
        }
    }
}

fn keda(client: &Client, namespace: &str) -> Api<DynamicObject> {
    let resource = ApiResource::from_gvk(&GroupVersionKind::gvk(
        "keda.sh",
        "v1alpha1",
        "ScaledObject",
    ));
    Api::namespaced_with(client.clone(), namespace, &resource)
}

pub async fn apply<K>(api: &Api<K>, object: &K) -> Result<K, kube::Error>
where
    K: Resource + Clone + Serialize + DeserializeOwned + Debug,
{
    api.patch(
        &object.name_any(),
        &PatchParams::apply(MANAGER).force(),
        &Patch::Apply(object),
    )
    .await
}

pub async fn delete<K>(api: &Api<K>, name: &str) -> Result<(), kube::Error>
where
    K: Resource + Clone + DeserializeOwned + Debug,
{
    match api.delete(name, &DeleteParams::background()).await {
        Err(kube::Error::Api(status)) if status.is_not_found() => Ok(()),
        result => result.map(drop),
    }
}

async fn prune<K>(api: &Api<K>, selector: &str, keep: &BTreeSet<String>) -> Result<(), kube::Error>
where
    K: Resource + Clone + DeserializeOwned + Debug,
{
    for object in api.list(&ListParams::default().labels(selector)).await? {
        if !keep.contains(&object.name_any()) {
            delete(api, &object.name_any()).await?;
        }
    }
    Ok(())
}

pub fn condition(
    previous: &[Condition],
    type_: &str,
    ok: bool,
    reason: &str,
    message: String,
    generation: Option<i64>,
) -> Condition {
    let status = if ok { "True" } else { "False" };
    let since = previous
        .iter()
        .find(|condition| condition.type_ == type_ && condition.status == status)
        .map_or_else(
            || Time(Timestamp::now()),
            |condition| condition.last_transition_time.clone(),
        );
    Condition {
        last_transition_time: since,
        message,
        observed_generation: generation,
        reason: reason.to_string(),
        status: status.to_string(),
        type_: type_.to_string(),
    }
}

/// What a RepositoryBinding names, as one pass found it.
struct BindingTarget {
    /// The ConfigMap of the Repository with the binding's key.
    snippet: String,
    repository: String,
    accepted: bool,
}

async fn bindings_of(
    client: &Client,
    registry: &Registry,
) -> Result<Vec<RepositoryBinding>, kube::Error> {
    let (name, namespace) = (
        registry.name_any(),
        registry.namespace().unwrap_or_default(),
    );
    let bindings = Api::<RepositoryBinding>::all(client.clone())
        .list(&ListParams::default())
        .await?;
    Ok(bindings
        .into_iter()
        .filter(|binding| {
            let target = &binding.spec.registry_ref;
            target.name == name && target.namespace == namespace
        })
        .collect())
}

async fn report_binding(
    client: &Client,
    binding: &RepositoryBinding,
    ok: bool,
    reason: &str,
    message: String,
) -> Result<(), kube::Error> {
    let status = child_status(
        binding.status.as_ref(),
        binding.meta().generation,
        ok,
        reason,
        message,
        None,
        None,
    );
    let bindings = Api::namespaced(client.clone(), &binding.namespace().unwrap_or_default());
    patch_status(&bindings, binding, binding.status.as_ref(), status).await
}

fn child_status(
    previous: Option<&ChildStatus>,
    generation: Option<i64>,
    ok: bool,
    reason: &str,
    message: String,
    rendered_name: Option<String>,
    secret_name: Option<String>,
) -> ChildStatus {
    let previous = previous.cloned().unwrap_or_default();
    ChildStatus {
        observed_generation: generation,
        conditions: vec![condition(
            &previous.conditions,
            "Ready",
            ok,
            reason,
            message,
            generation,
        )],
        // A refused change leaves the previous name live.
        rendered_name: rendered_name.or(previous.rendered_name),
        secret_name,
    }
}

/// Writes a status only when it changed, so writing it triggers no new pass,
/// then records an Event for each condition that changed.
pub async fn patch_status<K, S>(
    api: &Api<K>,
    object: &K,
    previous: Option<&S>,
    status: S,
) -> Result<(), kube::Error>
where
    K: Resource<DynamicType = ()> + Clone + DeserializeOwned + Debug,
    S: Serialize,
{
    let status = serde_json::to_value(status).map_err(kube::Error::SerdeError)?;
    let previous = previous.and_then(|previous| serde_json::to_value(previous).ok());
    if previous.as_ref() == Some(&status) {
        return Ok(());
    }
    // An apply, not a merge patch: it also drops the fields left out, as an
    // emptied map or a cleared message.
    api.patch_status(
        &object.name_any(),
        &PatchParams::apply(MANAGER).force(),
        &Patch::Apply(
            json!({ "apiVersion": K::api_version(&()), "kind": K::kind(&()), "status": status }),
        ),
    )
    .await?;
    let events = transitions(previous.as_ref(), &status);
    let recorder = Recorder::new(api.clone().into_client(), MANAGER.into());
    for event in &events {
        // The status is written: failing the pass would not bring the Event back.
        if let Err(error) = recorder.publish(event, &object.object_ref(&())).await {
            warn!(object = %object.name_any(), %error, "recording an event failed");
        }
    }
    Ok(())
}

/// An Event for each condition of `status` whose status or reason differs
/// from `previous`: a Warning when it is False, Normal when True.
fn transitions(previous: Option<&Value>, status: &Value) -> Vec<events::Event> {
    let conditions = |status: Option<&Value>| -> Vec<Condition> {
        status
            .and_then(|status| status.get("conditions"))
            .and_then(|conditions| serde_json::from_value(conditions.clone()).ok())
            .unwrap_or_default()
    };
    let before = conditions(previous);
    conditions(Some(status))
        .into_iter()
        .filter(|condition| {
            !before.iter().any(|old| {
                old.type_ == condition.type_
                    && old.status == condition.status
                    && old.reason == condition.reason
            })
        })
        .map(|condition| {
            let mut note = condition.message;
            // The API server refuses a note over 1 kB.
            note.truncate(note.floor_char_boundary(1024));
            events::Event {
                type_: if condition.status == "True" {
                    EventType::Normal
                } else {
                    EventType::Warning
                },
                reason: condition.reason,
                note: Some(note),
                action: condition.type_,
                secondary: None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crd::{IdentitySpec, SecretKeyRef};

    #[test]
    fn an_event_is_recorded_only_when_a_condition_changes_status_or_reason() {
        let status = |ok, reason, message: &str| {
            let ready = condition(&[], "Ready", ok, reason, message.to_string(), None);
            json!({ "conditions": [ready] })
        };
        let installing = status(false, "Installing", "installed on 1 of 3 nodes");
        let events = transitions(None, &installing);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].type_, EventType::Warning);
        assert_eq!(events[0].action, "Ready");
        assert_eq!(events[0].reason, "Installing");

        let progress = status(false, "Installing", "installed on 2 of 3 nodes");
        assert!(transitions(Some(&installing), &progress).is_empty());

        let failed = status(false, "InstallFailed", &"é".repeat(1000));
        let events = transitions(Some(&progress), &failed);
        assert_eq!(events[0].type_, EventType::Warning);
        assert_eq!(events[0].note.as_ref().map(String::len), Some(1024));

        let installed = status(true, "Installed", "installed on 3 of 3 nodes");
        let events = transitions(Some(&failed), &installed);
        assert_eq!(events[0].type_, EventType::Normal);
        assert_eq!(events[0].note.as_deref(), Some("installed on 3 of 3 nodes"));
    }

    #[test]
    fn a_secret_triggers_the_registries_of_the_identities_it_holds_passwords_for() {
        use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
        use kube::core::PartialObjectMetaExt;
        let identity = |namespace: &str, name: &str, registry: &str, secret: Option<&str>| {
            let mut identity = Identity::new(
                name,
                IdentitySpec {
                    registry: registry.into(),
                    username: None,
                    password_secret: secret.map(|secret| SecretKeyRef {
                        name: secret.into(),
                        key: "password".into(),
                    }),
                },
            );
            identity.metadata.namespace = Some(namespace.into());
            Arc::new(identity)
        };
        let identities = [
            identity("a", "ci", "one", Some("shared")),
            identity("a", "bot", "two", Some("shared")),
            identity("a", "gen", "one", None),
            identity("b", "ci", "three", Some("shared")),
        ];
        let readers = |namespace: &str, name: &str| {
            let secret = ObjectMeta {
                name: Some(name.into()),
                namespace: Some(namespace.into()),
                ..ObjectMeta::default()
            }
            .into_request_partial::<Secret>();
            password_readers(&identities, &secret)
        };
        let registry = |name: &str, namespace: &str| ObjectRef::new(name).within(namespace);
        assert_eq!(
            readers("a", "shared"),
            [registry("one", "a"), registry("two", "a")]
        );
        assert_eq!(readers("a", "gen-credentials"), [registry("one", "a")]);
        assert_eq!(readers("b", "gen-credentials"), []);
        assert_eq!(readers("a", "ci-credentials"), []);
    }
}
