//! Leader election on a coordination.k8s.io Lease, which kube-runtime does not
//! provide: only the replica holding the Lease runs the controllers.

use std::time::Duration;

use k8s_openapi::api::coordination::v1::{Lease, LeaseSpec};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::MicroTime;
use k8s_openapi::jiff::{SignedDuration, Timestamp};
use kube::api::{Api, PostParams};
use tokio::time::{self, Instant};
use tracing::{error, info, warn};

use crate::metrics;

const NAME: &str = "angos-operator";
/// How long others wait for a Lease that is not renewed before taking it.
const LEASE_SECONDS: i32 = 15;
/// How long the leader leads without a renewal: less than `LEASE_SECONDS`, so
/// it has stopped before another replica can take over.
const RENEW_DEADLINE: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_secs(2);

/// Returns once `identity` holds the Lease. It then renews it in the
/// background, and exits the process when it cannot within `RENEW_DEADLINE`:
/// that stops the controllers, and the restart stands by.
pub async fn acquire(api: Api<Lease>, identity: String) {
    info!(%identity, "waiting for the leader Lease");
    let mut renewed = loop {
        let attempt = Instant::now();
        match hold(&api, &identity).await {
            Ok(true) => break attempt,
            Ok(false) => {}
            Err(error) => warn!(%error, "acquiring the leader Lease"),
        }
        time::sleep(RETRY).await;
    };
    info!(%identity, "leading");
    metrics::LEADER.set(1);
    tokio::spawn(async move {
        loop {
            time::sleep(RETRY).await;
            let attempt = Instant::now();
            match time::timeout_at(renewed + RENEW_DEADLINE, hold(&api, &identity)).await {
                Ok(Ok(true)) => renewed = attempt,
                Ok(Ok(false)) => {
                    error!("another replica took the leader Lease");
                    std::process::exit(1);
                }
                Ok(Err(error)) => warn!(%error, "renewing the leader Lease"),
                Err(_) => {
                    error!("could not renew the leader Lease in time");
                    std::process::exit(1);
                }
            }
        }
    });
}

/// Takes or renews the Lease for `identity`, unless another holder's has not
/// expired. The replace carries the resourceVersion read, so of two replicas
/// taking it at once, one fails.
async fn hold(api: &Api<Lease>, identity: &str) -> Result<bool, kube::Error> {
    let now = Timestamp::now();
    let mut lease = api.get_opt(NAME).await?.unwrap_or_default();
    if !may_hold(&lease.spec.unwrap_or_default(), identity, now) {
        return Ok(false);
    }
    lease.metadata.name = Some(NAME.to_string());
    lease.spec = Some(LeaseSpec {
        holder_identity: Some(identity.to_string()),
        lease_duration_seconds: Some(LEASE_SECONDS),
        renew_time: Some(MicroTime(now)),
        ..LeaseSpec::default()
    });
    if lease.metadata.resource_version.is_some() {
        api.replace(NAME, &PostParams::default(), &lease).await?;
    } else {
        api.create(&PostParams::default(), &lease).await?;
    }
    Ok(true)
}

/// Whether `identity` may take or keep a Lease: it holds it already, no one
/// does, or its holder has not renewed it in time.
fn may_hold(spec: &LeaseSpec, identity: &str, now: Timestamp) -> bool {
    let holder = spec.holder_identity.as_deref().unwrap_or_default();
    let duration =
        SignedDuration::from_secs(spec.lease_duration_seconds.unwrap_or_default().into());
    holder.is_empty()
        || holder == identity
        || spec
            .renew_time
            .as_ref()
            .is_none_or(|renewed| now.duration_since(renewed.0) > duration)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_a_free_or_expired_lease_and_keeps_its_own() {
        let now = Timestamp::now();
        let held = |holder: &str, seconds_ago: i64| LeaseSpec {
            holder_identity: Some(holder.to_string()),
            lease_duration_seconds: Some(LEASE_SECONDS),
            renew_time: Some(MicroTime(now - SignedDuration::from_secs(seconds_ago))),
            ..LeaseSpec::default()
        };
        assert!(may_hold(&LeaseSpec::default(), "a", now));
        assert!(may_hold(&held("a", 1), "a", now));
        assert!(may_hold(&held("a", 60), "a", now));
        assert!(!may_hold(&held("b", 1), "a", now));
        assert!(may_hold(&held("b", 16), "a", now));
    }
}
