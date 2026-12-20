#!/usr/bin/env bash
# Runs the operator on kind against a real angos and checks what it promises:
# one replica holds the leader Lease and serves metrics, generated identities
# sign in, a push pulls back, a conflicting or invalid Repository is refused
# without holding up anyone else's change, a spec the CRD's validation rules
# forbid is rejected at apply time, a rotated password applies, every change
# reloads in place, the kubelet credential provider lets a pod pull with its
# own token, a RepositoryBinding grants pulls only from the namespaces its
# Repository selects, and deleting the Registry removes its cluster-scoped
# binding.
#
#   docker build -t localhost/angos-operator:e2e .
#   test/e2e.sh
#
# The Registry runs the operator's default angos image, which the node pulls.
# ANGOS_IMAGE names a local build to run instead, loaded into kind:
#
#   docker build -t localhost/angos:dev ../angos
#   ANGOS_IMAGE=localhost/angos:dev test/e2e.sh
#
# Creates the kind cluster angos-operator-e2e unless it exists. The kubelet
# flags of its node are changed for the credential provider, so do not point
# KIND_CLUSTER at a cluster you use. The namespaces are kept on failure.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
cluster=${KIND_CLUSTER:-angos-operator-e2e}
angos=${ANGOS_IMAGE:-}
operator=${OPERATOR_IMAGE:-localhost/angos-operator:e2e}
# The credential provider is installed from a published release.
provider_version=${PROVIDER_VERSION:-v1.0.0}
# Kubernetes 1.34 or later: the kubelet hands pods' tokens to credential providers.
node_image=${KIND_NODE_IMAGE:-kindest/node:v1.35.0@sha256:452d707d4862f52530247495d180205e029056831160e22870e37e3f6c1ac31f}
port=${PORT:-18000}
namespace=registry-e2e
node=$cluster-control-plane
registry=http://127.0.0.1:$port
work=$(mktemp -d)

k() { kubectl --context "kind-$cluster" "$@"; }
kn() { k --namespace "$namespace" "$@"; }

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

eventually() {
  local timeout=$1 what=$2
  shift 2
  local deadline=$((SECONDS + timeout))
  until "$@"; do
    ((SECONDS < deadline)) || fail "$what, within ${timeout}s"
    sleep 2
  done
  echo "ok: $what"
}

on_exit() {
  local status=$?
  [[ -n ${forward:-} ]] && { kill "$forward"; wait "$forward"; } 2>/dev/null || true
  if ((status != 0)); then
    echo "--- operator log" >&2
    k --namespace angos-system logs "$(leader)" --tail=40 >&2 || true
    echo "--- resources" >&2
    kn get registries,repositories,identities,pods -o wide >&2 || true
    k get repositorybindings --all-namespaces >&2 || true
    echo "--- registry log" >&2
    kn logs deploy/angos --tail=40 >&2 || true
    echo "kept the namespaces of kind cluster $cluster for inspection" >&2
  fi
  rm -rf "$work"
}
trap on_exit EXIT

leader() { k --namespace angos-system get lease angos-operator -o jsonpath='{.spec.holderIdentity}'; }
leader_metrics() { k get --raw "/api/v1/namespaces/angos-system/pods/$(leader):8080/proxy/metrics" 2>/dev/null; }
leads() { leader_metrics | grep -qx 'angos_operator_leader 1'; }
counts_reconciles() { leader_metrics | grep -q '^angos_operator_reconciles_total{controller="registry",result="success"} '; }
condition() { k get "$@" -o jsonpath='{.status.conditions[?(@.type=="Ready")].reason}'; }
reason_is() { [[ $(condition "$1" --namespace "$namespace") == "$2" ]]; }
status() { curl -s -o /dev/null -w '%{http_code}' -u "$1" "$registry/v2/"; }
login_is() { [[ $(status "$1") == "$2" ]]; }
secret_value() { kn get secret "$1" -o jsonpath="{.data.$2}" | base64 -d; }
sha() { openssl dgst -sha256 -r "$1" | cut -d' ' -f1; }
reload_failed() { kn logs deploy/angos | grep -q 'Failed to reload the configuration'; }

upload() {
  local credentials=$1 repository=$2 file=$3 digest=$4 location separator='?'
  location=$(curl -sf -u "$credentials" -X POST -D - -o /dev/null "$registry/v2/$repository/blobs/uploads/" |
    tr -d '\r' | awk -F': ' 'tolower($1) == "location" { print $2 }')
  [[ $location == http* ]] || location=$registry$location
  [[ $location == *\?* ]] && separator='&'
  curl -sf -u "$credentials" -X PUT -H 'Content-Type: application/octet-stream' \
    --data-binary "@$file" -o /dev/null "$location${separator}digest=$digest"
}

echo "=== Cluster and operator"
if ! kind get clusters | grep -qx "$cluster"; then
  # Localhost NodePorts, which the kubelet pulls through, need iptables mode.
  printf 'kind: Cluster\napiVersion: kind.x-k8s.io/v1alpha4\nnetworking:\n  kubeProxyMode: iptables\n' >"$work/kind.yaml"
  kind create cluster --name "$cluster" --config "$work/kind.yaml" --image "$node_image" --wait 120s
fi
kind load docker-image ${angos:+"$angos"} "$operator" --name "$cluster" >/dev/null
k apply --server-side -f "$root/deploy/crds.yaml" >/dev/null
k wait --for=condition=established --timeout=60s \
  crd/registries.angos.dev crd/repositories.angos.dev crd/repositorybindings.angos.dev \
  crd/identities.angos.dev crd/credentialproviders.angos.dev >/dev/null
sed "s|image: ghcr.io/project-angos/angos-operator:0.1.0|image: $operator\n          imagePullPolicy: Never|" \
  "$root/deploy/operator.yaml" | k apply -f - >/dev/null
# The tag stays the same across rebuilds.
k --namespace angos-system rollout restart deploy/angos-operator >/dev/null
k --namespace angos-system rollout status deploy/angos-operator --timeout=120s >/dev/null
# The old leader's Lease expires within 15 seconds.
eventually 60 "an operator replica holds the leader Lease and reports it leads" leads

echo "=== Deploy a Registry on rustfs"
k delete namespace "$namespace" apps tenant outsider --ignore-not-found --wait >/dev/null
k create namespace "$namespace" >/dev/null
k create namespace apps >/dev/null
kn apply -f "$here/rustfs.yaml" >/dev/null
kn create secret generic s3 --from-literal=access-key-id=root --from-literal=secret-key=roottoor >/dev/null
kn wait --for=condition=complete job/create-bucket --timeout=180s >/dev/null
if [[ -n $angos ]]; then
  # The Registry's spec, the first in the file. A loaded image is never pulled.
  sed "1,/^spec:/s|^spec:|spec:\n  image: $angos\n  imagePullPolicy: Never|" "$here/registry.yaml"
else
  cat "$here/registry.yaml"
fi | kn apply -f - >/dev/null
eventually 180 "the Registry reports Ready" reason_is registry/angos Available
eventually 30 "the leader's metrics count Registry reconciles" counts_reconciles
kn rollout status deploy/angos --timeout=60s >/dev/null
pod=$(kn get pods -l app.kubernetes.io/component=server -o jsonpath='{.items[0].metadata.name}')
kn port-forward "pod/$pod" "$port:8000" >"$work/port-forward.log" 2>&1 &
forward=$!
eventually 30 "the registry answers through a port-forward" login_is x:y 401

echo "=== A generated identity signs in"
eventually 60 "the ci Identity is rendered" reason_is identity/ci Rendered
[[ $(kn get secret ci-credentials -o jsonpath='{.type}') == kubernetes.io/dockerconfigjson ]] \
  || fail "ci-credentials is not a pull secret"
ci="ci:$(secret_value ci-credentials password)"
eventually 30 "ci signs in with its generated password" login_is "$ci" 200
login_is ci:wrong 401 || fail "a wrong password is accepted"

echo "=== Push an image and pull it back"
mkdir "$work/layer"
echo "angos operator e2e" >"$work/layer/hello.txt"
tar -cf "$work/layer.tar" -C "$work/layer" hello.txt
gzip -nc "$work/layer.tar" >"$work/layer.tar.gz"
printf '{"architecture":"%s","os":"linux","rootfs":{"type":"layers","diff_ids":["sha256:%s"]}}' \
  "$(kubectl --context "kind-$cluster" get node "$node" -o jsonpath='{.status.nodeInfo.architecture}')" \
  "$(sha "$work/layer.tar")" >"$work/config.json"
layer=sha256:$(sha "$work/layer.tar.gz")
config=sha256:$(sha "$work/config.json")
upload "$ci" team/app "$work/layer.tar.gz" "$layer" || fail "the layer upload failed"
upload "$ci" team/app "$work/config.json" "$config" || fail "the config upload failed"
printf '{"schemaVersion":2,"mediaType":"application/vnd.oci.image.manifest.v1+json","config":{"mediaType":"application/vnd.oci.image.config.v1+json","digest":"%s","size":%d},"layers":[{"mediaType":"application/vnd.oci.image.layer.v1.tar+gzip","digest":"%s","size":%d}]}' \
  "$config" "$(wc -c <"$work/config.json")" "$layer" "$(wc -c <"$work/layer.tar.gz")" >"$work/manifest.json"
curl -sf -u "$ci" -X PUT -H 'Content-Type: application/vnd.oci.image.manifest.v1+json' \
  --data-binary "@$work/manifest.json" -o /dev/null "$registry/v2/team/app/manifests/e2e" || fail "the manifest push failed"
curl -sf -u "$ci" -H 'Accept: application/vnd.oci.image.manifest.v1+json' \
  -o "$work/pulled.json" "$registry/v2/team/app/manifests/e2e" || fail "the manifest pull failed"
cmp -s "$work/manifest.json" "$work/pulled.json" || fail "the pulled manifest differs"
echo "ok: the pushed image pulls back"

echo "=== A conflicting Repository is refused"
kn apply -f - >/dev/null <<'EOF'
apiVersion: angos.dev/v1alpha1
kind: Repository
metadata:
  name: team-app
spec:
  registry: angos
  name: team/app
EOF
eventually 60 "the overlapping Repository reports Conflict" reason_is repository/team-app Conflict
warned() {
  kn get events -o name --field-selector \
    "involvedObject.kind=$1,involvedObject.name=$2,reason=$3,type=Warning,reportingComponent=angos-operator" | grep -q .
}
eventually 30 "the Conflict is recorded as a Warning Event" warned Repository team-app Conflict

echo "=== An invalid Repository holds up no one else"
kn apply -f - >/dev/null <<'EOF'
apiVersion: angos.dev/v1alpha1
kind: Repository
metadata:
  name: broken
spec:
  registry: angos
  accessPolicy:
    rules: ["identity.username =="]
---
apiVersion: angos.dev/v1alpha1
kind: Identity
metadata:
  name: late
spec:
  registry: angos
EOF
eventually 60 "the broken Repository reports Invalid" reason_is repository/broken Invalid
eventually 60 "the late Identity is rendered" reason_is identity/late Rendered
eventually 30 "an identity added beside the broken Repository signs in" \
  login_is "late:$(secret_value late-credentials password)" 200

echo "=== A spec the CRD's rules forbid is rejected at apply time"
kn apply -f - >/dev/null 2>"$work/rejected.log" <<'EOF' && fail "an allow default beside serviceAccounts was accepted"
apiVersion: angos.dev/v1alpha1
kind: Repository
metadata:
  name: rejected
spec:
  registry: angos
  accessPolicy:
    default: allow
    serviceAccounts: [{ namespace: apps }]
EOF
grep -q 'spec.accessPolicy: Invalid value: .*need a deny default' "$work/rejected.log" \
  || fail "the rejection does not give the rule's message: $(cat "$work/rejected.log")"
echo "ok: an allow default beside serviceAccounts is rejected at apply time"

echo "=== A rotated password applies"
kn create secret generic ext-password --from-literal=password=first-password >/dev/null
kn apply -f - >/dev/null <<'EOF'
apiVersion: angos.dev/v1alpha1
kind: Identity
metadata:
  name: ext
spec:
  registry: angos
  passwordSecret: { name: ext-password, key: password }
EOF
eventually 60 "a password from a Secret signs in" login_is ext:first-password 200
kn patch secret ext-password --type merge -p '{"stringData":{"password":"second-password"}}' >/dev/null
# Well before the five-minute resync: a change to the Secret triggers a pass.
eventually 30 "the rotated password signs in" login_is ext:second-password 200
login_is ext:first-password 401 || fail "the old password is still accepted"
late=$(secret_value late-credentials password)
kn delete secret late-credentials >/dev/null
replaced() {
  local password
  password=$(secret_value late-credentials password 2>/dev/null)
  [[ $password && $password != "$late" ]] && login_is "late:$password" 200
}
eventually 30 "a deleted generated password is replaced" replaced
login_is "late:$late" 401 || fail "the deleted password is still accepted"

echo "=== Workers and maintenance"
kn rollout status deploy/angos-worker-jobs --timeout=60s >/dev/null
kn create job scrub-e2e --from=cronjob/angos-scrub >/dev/null
kn wait --for=condition=complete job/scrub-e2e --timeout=180s >/dev/null || fail "the scrub job did not complete"
kn logs job/scrub-e2e | grep -q 'scrub complete: .* 0 failure(s)' || fail "the scrub job reported failures"
echo "ok: the scrub CronJob reads the operator's configuration and completes"

reload_failed && fail "angos refused a configuration the operator rendered"
[[ $(kn get pods -l app.kubernetes.io/component=server -o jsonpath='{.items[*].metadata.name}') == "$pod" ]] \
  || fail "the server pod was replaced"
[[ $(kn get pod "$pod" -o jsonpath='{.status.containerStatuses[0].restartCount}') == 0 ]] \
  || fail "the server restarted"
echo "ok: every change reloaded in place"

echo "=== The kubelet pulls with the pod's own token"
for arch in amd64 arm64; do
  curl -sfL -o "$work/provider-$arch" \
    "https://github.com/project-angos/angos-kubelet-credential-provider/releases/download/$provider_version/angos-credential-provider-linux-$arch"
  printf -v "sha_$arch" '%s' "$(sha "$work/provider-$arch")"
done
# Something to install even on a rerun, so the installer must restart the kubelet.
docker exec "$node" rm -f /etc/kubernetes/angos-credential-provider.yaml
# A CredentialProvider left by a failed run would report its install as current.
k delete credentialprovider angos --ignore-not-found --wait >/dev/null
kubelet_run() { docker exec "$node" systemctl show --property=InvocationID --value kubelet; }
before=$(kubelet_run)
k apply -f - >/dev/null <<EOF
apiVersion: angos.dev/v1alpha1
kind: CredentialProvider
metadata:
  name: angos
spec:
  version: $provider_version
  checksums: { amd64: "$sha_amd64", arm64: "$sha_arm64" }
  configPath: /etc/kubernetes/angos-credential-provider.yaml
  installerImage: localhost/angos-operator:e2e
EOF
installed() { [[ $(condition credentialprovider/angos) == Installed ]]; }
eventually 180 "the credential provider is installed on the node" installed
[[ $(kubelet_run) != "$before" ]] || fail "the installer did not restart the kubelet"
[[ -n $(k get credentialprovider angos -o jsonpath="{.status.installed['$node']}") ]] \
  || fail "the status does not record the install on $node"
installer_gone() {
  [[ -z $(k --namespace angos-system get pods,daemonsets -l app.kubernetes.io/name=angos-credential-provider -o name) ]]
}
eventually 60 "nothing of the installer stays on the node" installer_gone
docker exec "$node" test -x /var/lib/kubelet/credential-providers/angos-credential-provider || fail "no binary on the node"
docker exec "$node" grep -q '"--registry", "localhost:30500"' /etc/kubernetes/angos-credential-provider.yaml \
  || fail "the kubelet configuration does not serve localhost:30500"
# Node bootstrap owns the kubelet flags; here they are set by hand, once.
docker exec "$node" sh -c '
  grep -q image-credential-provider /var/lib/kubelet/kubeadm-flags.env ||
    sed -i "s|\"\$| --image-credential-provider-config=/etc/kubernetes/angos-credential-provider.yaml --image-credential-provider-bin-dir=/var/lib/kubelet/credential-providers\"|" \
      /var/lib/kubelet/kubeadm-flags.env
  mkdir -p /etc/containerd/certs.d/localhost:30500
  printf "server = \"http://localhost:30500\"\n[host.\"http://localhost:30500\"]\n  capabilities = [\"pull\", \"resolve\"]\n" \
    >/etc/containerd/certs.d/localhost:30500/hosts.toml
  systemctl restart kubelet'
k wait --for=condition=Ready "node/$node" --timeout=120s >/dev/null
for account in puller other; do
  k --namespace apps create serviceaccount "$account" >/dev/null
  # The image holds a text file and no command: only its pull is under test.
  k --namespace apps run "$account" --image=localhost:30500/team/app:e2e --image-pull-policy=Always \
    --overrides="{\"spec\":{\"serviceAccountName\":\"$account\"}}" --restart=Never >/dev/null
done
pulled() { k --namespace apps get events --field-selector "involvedObject.name=$1,reason=$2" -o name | grep -q .; }
eventually 120 "a pod pulls with its service-account token" pulled puller Pulled
eventually 120 "a service account the policy does not name is refused" pulled other Failed
pulled other Pulled && fail "the other service account pulled"

echo "=== A RepositoryBinding grants pulls where its Repository allows them"
# The kubelet path is the one above; here a token checks the policy directly,
# through the NodePort, since the kubelet's restarts ended the port-forward.
manifest_status() {
  docker exec "$node" curl -s -o /dev/null -w '%{http_code}' \
    -u "kube:$(k --namespace "$1" create token puller --audience angos)" \
    -H 'Accept: application/vnd.oci.image.manifest.v1+json' http://localhost:30500/v2/team/app/manifests/e2e
}
reads() { [[ $(manifest_status "$1") == 200 ]]; }
binding_is() { [[ $(condition repositorybinding/team --namespace "$1") == "$2" ]]; }
for tenant in tenant outsider; do
  k create namespace "$tenant" >/dev/null
  k --namespace "$tenant" create serviceaccount puller >/dev/null
  k --namespace "$tenant" apply -f - >/dev/null <<EOF
apiVersion: angos.dev/v1alpha1
kind: RepositoryBinding
metadata:
  name: team
spec:
  registryRef: { namespace: $namespace, name: angos }
  repository: team
  serviceAccounts: [puller]
EOF
done
eventually 60 "a binding from an unselected namespace reports NotAllowed" binding_is tenant NotAllowed
reads tenant && fail "a binding from an unselected namespace grants pulls"
k label namespace tenant angos-e2e/tenant=true >/dev/null
eventually 60 "labeling the namespace renders its binding" binding_is tenant Rendered
eventually 30 "its service account reads the repository" reads tenant
binding_is outsider NotAllowed || fail "the binding from the unlabeled namespace is accepted"
reads outsider && fail "the binding from the unlabeled namespace grants pulls"
k label namespace tenant angos-e2e/tenant- >/dev/null
eventually 60 "unlabeling the namespace withdraws its binding" binding_is tenant NotAllowed
withdrawn() { ! reads tenant; }
eventually 30 "its service account no longer reads the repository" withdrawn

echo "=== Deleting the Registry removes its cluster-scoped binding"
binding=angos-issuer-discovery-$namespace-angos
k get clusterrolebinding "$binding" >/dev/null || fail "no issuer discovery binding"
kn delete registry angos --wait --timeout=60s >/dev/null
k get clusterrolebinding "$binding" >/dev/null 2>&1 && fail "the binding outlived its Registry"
echo "ok: the finalizer removed $binding"
eventually 30 "the bindings of a deleted Registry report NotFound" binding_is outsider NotFound
forgotten() {
  [[ $(condition credentialprovider/angos) == NoRegistries &&
    -z $(k get credentialprovider angos -o jsonpath='{.status.installed}{.status.registries}{.status.configMap}') ]]
}
eventually 60 "a CredentialProvider serving no Registry clears its status" forgotten

k delete credentialprovider angos >/dev/null
k delete namespace "$namespace" apps tenant outsider --wait=false >/dev/null
echo "PASS"
