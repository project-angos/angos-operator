# Keeping the Configuration Valid

Many people may write Repositories and Identities for one registry. This page
explains how the operator keeps any one of them from stopping the others.

## The Problem

angos validates its configuration as a whole. When a source changes, it merges
every source and checks the result. If the result is invalid, it refuses the
reload and keeps the previous configuration, for everyone.

That is the right behaviour for a registry: a broken configuration never goes
live. But it has a cost once the configuration comes from many resources. If one
Repository has a typo in a rule, angos refuses the merged configuration, and
from then on no one's change applies, not the new identity in another team's
namespace prefix, not the urgent policy fix. Everything waits until someone
finds and fixes the typo, and the only sign is a line in the registry's log.

## Check Each Document First

So the operator checks each document before writing it, for the mistakes that
would make angos refuse the whole: rules that do not parse as CEL, regexes that
do not compile, policy defaults angos does not know, webhooks that do not exist,
scan policies with no scanner. The list is in the
[reference](../reference/rendered-configuration.md#validation).

A document that fails is not written. Its resource reports `Invalid`, with every
error and its path, on its own status, where its author will look. The other
documents are written as usual.

Mistakes that need nothing but the resource's own fields, such as an unknown
policy default or two storage backends, are caught earlier still. The CRDs'
schemas carry them, so the API server rejects the resource at
`kubectl apply` and its author sees the error at once. The operator checks them
again all the same: the rules cannot see into `spec.config`, and an object
stored before its CRD had them may still break them.

## Arbitrate Names

Some mistakes only show when two documents are put together. Two repositories
named `team` and `team/app` overlap: angos matches a request to a repository by
namespace prefix, and could not say which one owns `team/app/api`. Two
repositories mirroring `docker.io` would leave a mirroring client's request
ambiguous. Two identities with the same username, or an identity named like an
OIDC provider, would let one credential be read as another's.

Each of these is valid alone and invalid together, so the operator records the
names each document claims and arbitrates between them.

The rule is first come, first served. The live documents keep their names.
Proposals are considered in a fixed order, the Registry's own first, then the
rest by creation time, and each is accepted only if none of its names collides
with a name another document holds at that point. Whoever was there first keeps
the name; the newcomer reports `Conflict` and names the document it collides
with.

The order makes the result stable. A change never takes a name from a resource
that already holds it, so applying the same resources again gives the same
answer, and a refused resource cannot evict an accepted one by being edited.

## A Refused Resource Keeps What It Had

A refused change does not remove the resource from the configuration. If it was
rendered before, that version stays live, and the status says so: `the
previously rendered version stays in effect`.

The alternative, dropping the resource, would turn a typo into an outage: a
repository whose policy no longer parses would suddenly deny everyone, or a
mirror would vanish. Keeping the last good version means a mistake delays a
change but never breaks what worked.

The Registry's own document is treated more strictly. It holds the settings
everyone depends on, so when it is refused the whole pass stops, and nothing
changes at all until it is fixed.

## angos Is Still the Judge

The operator's checks are a filter, not a guarantee. It does not run
`angos validate`, and angos checks more than the operator does. When angos
refuses a configuration the operator accepted, the old behaviour returns: angos
keeps the previous configuration for everyone and logs
`Failed to reload the configuration`.

The checks cover the mistakes that are easy to make and easy to attribute to one
resource. The rest is caught by angos, as it would be without the operator.
