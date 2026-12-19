# Configure TLS

Let angos terminate TLS with a certificate cert-manager renews, and optionally
require client certificates.

## Prerequisites

- A `kubernetes.io/tls` Secret in the registry's namespace, or cert-manager to
  issue one

## Issue the Certificate

```yaml
apiVersion: cert-manager.io/v1
kind: Certificate
metadata:
  name: registry-tls
  namespace: registry
spec:
  secretName: registry-tls
  dnsNames:
    - cr.example.com
    - angos.registry.svc
  issuerRef: { name: letsencrypt, kind: ClusterIssuer }
```

Include `<registry>.<namespace>.svc` if pods reach the registry through its
Service, as generated pull secrets and the scanner may.

## Turn It On

```yaml
spec:
  hostnames: [cr.example.com]
  tls:
    secretName: registry-tls
```

The server restarts once, since angos reads whether TLS is on only at startup.
After that a renewed certificate reloads in place. The Service now speaks HTTPS,
and `status.endpoint` starts with `https://`.

## Accept Client Certificates

Give angos the CA that signs client certificates, from a ConfigMap or a Secret:

```bash
kubectl -n registry create configmap corporate-ca --from-file=ca.crt=corporate-ca.pem
```

```yaml
spec:
  tls:
    secretName: registry-tls
    clientCa: { configMap: corporate-ca, key: ca.crt }
    clientAuth: optional
```

With `optional`, a client may present a certificate, and policies can grant on
it; one without still signs in by password or token. See
[Configure mTLS](https://github.com/project-angos/angos/blob/main/doc/how-to/configure-mtls.md)
for rules on `identity.certificate`.

## Require Client Certificates

```yaml
spec:
  tls:
    secretName: registry-tls
    clientCa: { configMap: corporate-ca, key: ca.crt }
    clientAuth: required
```

This has consequences:

- The server's probes become TCP checks, since the kubelet presents no
  certificate.
- A `scanner` is refused: it cannot present one.
- Image pulls by the nodes fail unless each node's container runtime presents a
  client certificate, such as containerd through the `client` setting of its
  `hosts.toml`.
- Anything in front of angos must pass TLS through.

## Check

```bash
kubectl -n registry get registry angos -o jsonpath='{.status.endpoint}'
openssl s_client -connect cr.example.com:443 -servername cr.example.com </dev/null | head -20
```
