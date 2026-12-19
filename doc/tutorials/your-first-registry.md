# Your First Registry

In this tutorial you run the angos operator on a local kind cluster, ask it for a
registry, give yourself an account, and push and pull an image. Along the way
you see how a mistake in one resource is reported, and how it is kept from
breaking the registry.

It takes about fifteen minutes, most of it spent building the operator image.

## What You'll Learn

By the end of this tutorial, you will have:

- Installed the operator and its four custom resources
- Created a `Registry`, an `Identity` and a `Repository`
- Pushed an image with the generated password, and pulled it back
- Read the configuration the operator renders for angos
- Seen how an invalid or conflicting resource is refused

## Prerequisites

- Docker, with about 4 GB of memory for the cluster
- [kind](https://kind.sigs.k8s.io/) 0.31 or later
- `kubectl`
- A clone of this repository, as your working directory

```bash
git clone https://github.com/project-angos/angos-operator.git
cd angos-operator
```

## Step 1: Create a Cluster

Create a file named `kind.yaml`:

```yaml
kind: Cluster
apiVersion: kind.x-k8s.io/v1alpha4
networking:
  kubeProxyMode: iptables
nodes:
  - role: control-plane
    extraPortMappings:
      - containerPort: 30500
        hostPort: 30500
```

The port mapping makes port 30500 of the cluster's node reachable as
`localhost:30500` on your machine; the registry will listen there. The
`iptables` proxy mode is only needed by the [next tutorial](pull-with-service-account-tokens.md),
where the node itself pulls from that port.

Create the cluster with Kubernetes 1.35:

```bash
kind create cluster --name angos-tutorial --config kind.yaml \
  --image kindest/node:v1.35.0@sha256:452d707d4862f52530247495d180205e029056831160e22870e37e3f6c1ac31f
```

## Step 2: Install the Operator

Build the operator image from your checkout and load it into the cluster:

```bash
docker build -t localhost/angos-operator:dev .
kind load docker-image localhost/angos-operator:dev --name angos-tutorial
```

Install the custom resource definitions, then the operator, and point it at the
image you just built:

```bash
kubectl apply --server-side -f deploy/crds.yaml
kubectl apply -f deploy/operator.yaml
kubectl -n angos-system set image deployment/angos-operator operator=localhost/angos-operator:dev
kubectl -n angos-system rollout status deployment/angos-operator
```

You should see:

```
deployment "angos-operator" successfully rolled out
```

## Step 3: Ask for a Registry

Create a namespace for the registry:

```bash
kubectl create namespace registry
```

Create a file named `registry.yaml`:

```yaml
apiVersion: angos.dev/v1alpha1
kind: Registry
metadata:
  name: angos
  namespace: registry
spec:
  hostnames: [localhost:30500]
  service:
    type: NodePort
    nodePort: 30500
  storage:
    fs:
      size: 1Gi
  config:
    global:
      access_policy:
        default: deny
        rules:
          - "request.action in ['healthz', 'readyz', 'metrics']"
          - "request.action == 'get-api-version' && identity.username != null"
          - "has_repository_policy()"
```

This asks for a registry that:

- Is reached at `localhost:30500`, through a NodePort Service
- Keeps its images on a 1 GiB volume
- Denies everything, except health checks, a signed-in client checking the API
  version (which is what `docker login` does), and whatever a repository's own
  policy allows

Everything under `config` is angos configuration, in angos' own keys.

Apply it, and watch the registry come up:

```bash
kubectl apply -f registry.yaml
kubectl -n registry get registry angos --watch
```

After a few seconds `READY` turns `True`:

```
NAME    READY   REPLICAS   ENDPOINT                         AGE
angos   True    1          http://angos.registry.svc:8000   20s
```

Press Ctrl+C to stop watching. Look at what the operator made for you:

```bash
kubectl -n registry get deployments,services,persistentvolumeclaims,configmaps
```

There is a Deployment and a Service named `angos`, a volume claim named
`angos-data`, and a ConfigMap named `angos-config-registry`.

## Step 4: Give Yourself an Account and a Repository

Nobody can push yet: the registry knows no one, and no repository allows
anything. Create a file named `access.yaml`:

```yaml
apiVersion: angos.dev/v1alpha1
kind: Identity
metadata:
  name: alice
  namespace: registry
spec:
  registry: angos
---
apiVersion: angos.dev/v1alpha1
kind: Repository
metadata:
  name: demo
  namespace: registry
spec:
  registry: angos
  accessPolicy:
    default: deny
    rules:
      - "identity.username == 'alice'"
```

The Identity is a user named `alice`. The Repository covers every image whose
name starts with `demo/`, and lets `alice`, and only her, do anything there.

```bash
kubectl apply -f access.yaml
```

After a few seconds, both are ready:

```bash
kubectl -n registry get identities,repositories
```

```
NAME                       REGISTRY   USERNAME   SECRET              READY   AGE
identity.angos.dev/alice   angos      alice      alice-credentials   True    5s

NAME                        REGISTRY   NAME   READY   REASON     AGE
repository.angos.dev/demo   angos      demo   True    Rendered   5s
```

The operator generated a password for `alice` and put it in the Secret
`alice-credentials`.

## Step 5: Push and Pull an Image

Sign in with the generated password:

```bash
kubectl -n registry get secret alice-credentials -o jsonpath='{.data.password}' \
  | base64 -d | docker login localhost:30500 --username alice --password-stdin
```

```
Login Succeeded
```

Tag an image for your registry and push it:

```bash
docker pull alpine:3.22
docker tag alpine:3.22 localhost:30500/demo/alpine:3.22
docker push localhost:30500/demo/alpine:3.22
```

Remove your local copy and pull it back from the registry:

```bash
docker rmi localhost:30500/demo/alpine:3.22
docker pull localhost:30500/demo/alpine:3.22
```

```
Status: Downloaded newer image for localhost:30500/demo/alpine:3.22
```

## Step 6: Read What the Operator Rendered

Each of your three resources became one ConfigMap carrying the label
`angos.dev/config=angos`:

```bash
kubectl -n registry get configmaps -l angos.dev/config=angos
```

```
NAME                           DATA   AGE
angos-config-identity-alice    1      2m
angos-config-registry          1      3m
angos-config-repository-demo   1      2m
```

Print the Repository's:

```bash
kubectl -n registry get configmap angos-config-repository-demo -o jsonpath='{.data.config\.toml}'
```

```toml
[repository.demo.access_policy]
default = "deny"
rules = ["identity.username == 'alice'"]
```

And the Identity's:

```bash
kubectl -n registry get configmap angos-config-identity-alice -o jsonpath='{.data.config\.toml}'
```

```toml
[auth.identity.alice]
username = "alice"

[auth.identity.alice.password]
from_secret = "angos-generated"
key = "identity-alice"
```

The password itself is not there: angos reads its hash from the Secret
`angos-generated`. angos merges every ConfigMap with that label into one
configuration, and reloads it whenever one changes.

## Step 7: Make a Mistake

Break the Repository's rule by leaving it unfinished:

```bash
kubectl -n registry patch repository demo --type merge \
  -p '{"spec":{"accessPolicy":{"rules":["identity.username == "]}}}'
```

A few seconds later:

```bash
kubectl -n registry get repositories
```

```
NAME   REGISTRY   NAME   READY   REASON    AGE
demo   angos      demo   False   Invalid   3m
```

Read why:

```bash
kubectl -n registry get repository demo -o jsonpath='{.status.conditions[0].message}'
```

```
repository."demo".access_policy.rules[0] is not CEL: ERROR: <input>:1:22: Syntax error: ...
| identity.username ==
| .....................^; the previously rendered version stays in effect
```

The operator refused the change before angos ever saw it. Check that the
previous rule is still in force: pull again.

```bash
docker rmi localhost:30500/demo/alpine:3.22
docker pull localhost:30500/demo/alpine:3.22
```

The pull succeeds. Put the rule back:

```bash
kubectl -n registry patch repository demo --type merge \
  -p '{"spec":{"accessPolicy":{"rules":["identity.username == '"'"'alice'"'"'"]}}}'
```

A few seconds later, `kubectl -n registry get repositories` shows `REASON`
`Rendered` again.

## Step 8: Collide with Another Repository

Repository names are prefixes, so `demo/tools` lies inside `demo`. Ask for it
anyway:

```bash
kubectl apply -f - <<'EOF'
apiVersion: angos.dev/v1alpha1
kind: Repository
metadata:
  name: demo-tools
  namespace: registry
spec:
  registry: angos
  name: demo/tools
EOF
kubectl -n registry get repositories
```

```
NAME         REGISTRY   NAME   READY   REASON     AGE
demo         angos      demo   True    Rendered   4m
demo-tools   angos             False   Conflict   4s
```

The older Repository keeps its name; the newer one is refused and says which
one it collides with. Remove it:

```bash
kubectl -n registry delete repository demo-tools
```

Through all of this the registry pod never restarted:

```bash
kubectl -n registry get pods
```

```
NAME                     READY   STATUS    RESTARTS   AGE
angos-844dc5cbb8-l742j   1/1     Running   0          5m
```

## What You've Built

You have a registry run by the operator, an account and a repository declared as
Kubernetes resources, and you have seen the two ways the operator protects the
registry: it checks each resource before angos reads it, and it keeps two
resources from claiming the same name.

The next tutorial, [Pull Images with Service-Account Tokens](pull-with-service-account-tokens.md),
continues on this cluster. If you stop here, delete it:

```bash
kind delete cluster --name angos-tutorial
docker logout localhost:30500
```

## What's Next?

- [Pull Images with Service-Account Tokens](pull-with-service-account-tokens.md): let pods pull with no password at all
- [How the Operator Works](../explanation/architecture.md): what happened behind each step
- [Install the Operator](../how-to/install-the-operator.md): install it on a real cluster
