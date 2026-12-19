# Expose the Registry

Make the registry reachable from outside the cluster, under its public name.

## Name It

List the names clients will use in `hostnames`, with a port where it is not
443:

```yaml
spec:
  hostnames: [cr.example.com]
```

Generated pull secrets sign in to these names, the scanner pulls from the first
one under TLS, and a CredentialProvider hands tokens to them.

## Through a Load Balancer

```yaml
spec:
  service:
    type: LoadBalancer
    annotations:
      service.beta.kubernetes.io/aws-load-balancer-type: nlb
```

The Service listens on port 8000. A layer-4 load balancer in front of it passes
TLS through to angos, so configure [TLS](configure-tls.md) on the Registry; that
is also the only way to enforce mTLS.

For a fixed port on every node, use `type: NodePort` and `nodePort`.

## Through an Ingress or a Gateway

Point the route at the Service `<registry>`, port 8000. The operator does not
create the route.

```yaml
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: angos
  namespace: registry
  annotations:
    # Image layers are large; let them through whole.
    nginx.ingress.kubernetes.io/proxy-body-size: "0"
spec:
  ingressClassName: nginx
  tls:
    - hosts: [cr.example.com]
      secretName: cr-example-com-tls
  rules:
    - host: cr.example.com
      http:
        paths:
          - path: /
            pathType: Prefix
            backend:
              service: { name: angos, port: { number: 8000 } }
```

```yaml
apiVersion: gateway.networking.k8s.io/v1
kind: HTTPRoute
metadata:
  name: angos
  namespace: registry
spec:
  parentRefs: [{ name: public, namespace: gateways }]
  hostnames: [cr.example.com]
  rules:
    - backendRefs: [{ name: angos, port: 8000 }]
```

With TLS terminated at the proxy, angos speaks plain HTTP behind it. Tell angos
which proxies to believe, so client IPs and the scheme come from their
forwarded headers:

```yaml
spec:
  config:
    global:
      trusted_proxies: ["10.0.0.0/8"]
```

List only the proxies' addresses: a range that also covers clients lets them
spoof the headers.

## Issue Bearer Tokens

`tokenService` makes angos answer `401` with a `Bearer` challenge and issue its
own tokens at `/token`, so a client signing in with a short-lived credential
keeps working after that credential expires:

```yaml
spec:
  tokenService:
    realm: https://cr.example.com/token
    ttlSecs: 3600
```

The operator generates the signing key into `<registry>-generated` and keeps it.
To bring your own, at least 32 random bytes in base64:

```bash
kubectl -n registry create secret generic registry-token-key \
  --from-literal=key="$(openssl rand -base64 32)"
```

```yaml
spec:
  tokenService:
    realm: https://cr.example.com/token
    signingKey: { name: registry-token-key, key: key }
```

Set `realm` when anything in front of the registry caches responses, or strips
a path prefix. Without it angos builds the challenge from each request's
`Host`, which suits a registry serving several names.

## Check

```bash
curl -si https://cr.example.com/v2/ | head -5
```

A `401` with a `WWW-Authenticate` header means angos answered.
