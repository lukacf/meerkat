#![allow(clippy::unwrap_used)]

use super::*;
use FileRight::{Deliver, Derive, Read, Reshare};
use meerkat_authorization::clock::{LocalAuthorizationTime, LocalClockError};
use meerkat_core::artifact::ArtifactId;
use meerkat_core::auth::{PrincipalKind, TrustDomainId};
use meerkat_core::connection::RealmId;
use std::sync::atomic::{AtomicU64, Ordering};

struct Clock(AtomicU64);

impl LocalAuthorizationClock for Clock {
    fn now(&self) -> Result<LocalAuthorizationTime, LocalClockError> {
        Ok(LocalAuthorizationTime {
            unix_ms: self.0.load(Ordering::Relaxed),
            monotonic: meerkat_core::time_compat::Instant::now(),
        })
    }
}

fn principal(id: &str) -> PrincipalRef {
    PrincipalRef::in_domain(
        PrincipalKind::SharedAgent,
        id,
        TrustDomainId::new("mob-incarnation-1").unwrap(),
    )
    .unwrap()
}

fn file(n: u64) -> FileRevision {
    FileRevision {
        realm: RealmId::parse("one").unwrap(),
        artifact_id: ArtifactId::new("statement").unwrap(),
        revision: n.try_into().unwrap(),
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    clock: Arc<Clock>,
}

impl Fixture {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            clock: Arc::new(Clock(AtomicU64::new(10))),
        }
    }
    fn open(&self) -> FileGrants {
        FileGrants::open_with_clock(
            self.dir.path().join("grants"),
            principal("host"),
            self.clock.clone(),
        )
        .unwrap()
    }
}

#[test]
fn restart_keeps_exact_rights_but_cannot_reanimate_a_revocation() {
    let fixture = Fixture::new();
    let auth = fixture.open();
    let owner = principal("owner");
    let finance = principal("finance");
    let other = principal("other");
    let revision = file(1);
    let op = Uuid::new_v4();
    let grant = auth
        .share(
            &owner,
            &owner,
            &revision,
            finance.clone(),
            vec![Read],
            100,
            op,
        )
        .unwrap();
    assert!(
        !serde_json::to_value(&grant)
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("scoped_order_id")
    );
    let original = auth
        .grants
        .issued_reference(&EvidenceId::new(&grant.grant_id).unwrap())
        .unwrap()
        .unwrap();
    assert!(matches!(
        auth.grants
            .resolve_controller_lineage(&[original], &finance, Some(&owner)),
        Err(GrantRefusal::Denied)
    ));
    assert!(FileGrants::open(fixture.dir.path().join("grants"), principal("host")).is_err());
    drop(auth);
    assert!(FileGrants::open(fixture.dir.path().join("grants"), principal("wrong-host")).is_err());
    let auth = fixture.open();
    assert_eq!(
        auth.grants(&owner, &owner, &revision).unwrap(),
        std::slice::from_ref(&grant)
    );
    assert_eq!(
        auth.share(
            &owner,
            &owner,
            &revision,
            finance.clone(),
            vec![Read],
            100,
            op
        )
        .unwrap(),
        grant
    );
    assert_eq!(
        auth.share(
            &owner,
            &owner,
            &revision,
            finance.clone(),
            vec![Read, Derive],
            100,
            op
        ),
        Err(AccessError::Conflict)
    );
    assert_eq!(
        auth.share(
            &owner,
            &owner,
            &file(2),
            finance.clone(),
            vec![Read],
            100,
            op
        ),
        Err(AccessError::Conflict)
    );
    assert_eq!(
        auth.rights(&finance, &owner, &revision).unwrap(),
        vec![Read]
    );
    assert_eq!(
        auth.grants(&finance, &owner, &revision),
        Err(AccessError::Denied)
    );
    let replaced = PrincipalRef::in_domain(
        PrincipalKind::SharedAgent,
        "finance",
        TrustDomainId::new("mob-incarnation-2").unwrap(),
    )
    .unwrap();
    for (actor, who, subject) in [
        (&finance, &other, &revision),
        (&other, &owner, &revision),
        (&replaced, &owner, &revision),
        (&finance, &owner, &file(2)),
        (
            &finance,
            &owner,
            &FileRevision {
                realm: RealmId::parse("two").unwrap(),
                ..file(1)
            },
        ),
    ] {
        assert!(auth.rights(actor, who, subject).unwrap().is_empty());
    }
    assert_eq!(
        auth.revoke(&other, &owner, &revision, &grant.grant_id),
        Err(AccessError::Denied)
    );
    assert_eq!(
        auth.revoke(&owner, &owner, &file(2), &grant.grant_id),
        Err(AccessError::Denied)
    );
    auth.revoke(&owner, &owner, &revision, &grant.grant_id)
        .unwrap();
    drop(auth);
    let auth = fixture.open();
    auth.revoke(&owner, &owner, &revision, &grant.grant_id)
        .unwrap();
    assert!(auth.grants(&owner, &owner, &revision).unwrap().is_empty());
    assert!(auth.rights(&finance, &owner, &revision).unwrap().is_empty());
    assert_eq!(
        auth.share(&owner, &owner, &revision, finance, vec![Read], 100, op),
        Err(AccessError::Denied)
    );
}

#[test]
fn reshare_requires_one_sufficient_ancestor_and_cannot_survive_it() {
    let fixture = Fixture::new();
    let auth = fixture.open();
    let owner = principal("owner");
    let finance = principal("finance");
    let analyst = principal("analyst");
    let revision = file(1);
    let op = Uuid::new_v4();
    for right in [Read, Reshare] {
        auth.share(
            &owner,
            &owner,
            &revision,
            finance.clone(),
            vec![right],
            100,
            Uuid::new_v4(),
        )
        .unwrap();
    }
    assert_eq!(
        auth.share(
            &finance,
            &owner,
            &revision,
            analyst.clone(),
            vec![Read],
            90,
            op
        ),
        Err(AccessError::Denied)
    );
    let parent = auth
        .share(
            &owner,
            &owner,
            &revision,
            finance.clone(),
            vec![Read, Reshare],
            100,
            Uuid::new_v4(),
        )
        .unwrap();
    for (rights, expiry) in [(vec![Read, Derive], 90), (vec![Read], 101)] {
        assert_eq!(
            auth.share(
                &finance,
                &owner,
                &revision,
                analyst.clone(),
                rights,
                expiry,
                op
            ),
            Err(AccessError::Denied)
        );
    }
    let child = auth
        .share(
            &finance,
            &owner,
            &revision,
            analyst.clone(),
            vec![Read],
            90,
            op,
        )
        .unwrap();
    assert_eq!(
        auth.rights(&analyst, &owner, &revision).unwrap(),
        vec![Read]
    );
    auth.revoke(&owner, &owner, &revision, &parent.grant_id)
        .unwrap();
    assert!(auth.rights(&analyst, &owner, &revision).unwrap().is_empty());
    drop(auth);
    let auth = fixture.open();
    assert!(auth.rights(&analyst, &owner, &revision).unwrap().is_empty());
    auth.share(
        &owner,
        &owner,
        &revision,
        finance.clone(),
        vec![Read, Reshare],
        100,
        Uuid::new_v4(),
    )
    .unwrap();
    assert_eq!(
        auth.share(&finance, &owner, &revision, analyst, vec![Read], 90, op),
        Err(AccessError::Denied)
    );
    auth.revoke(&finance, &owner, &revision, &child.grant_id)
        .unwrap();
}

#[test]
fn temporary_share_needs_the_live_order_binding_at_every_use() {
    let fixture = Fixture::new();
    let auth = fixture.open();
    let initiator = principal("owner");
    let finance = principal("finance");
    let revision = file(1);
    let work = FileWork {
        order_id: "order-01",
        initiator: &initiator,
        holder: &finance,
        inputs: std::slice::from_ref(&revision),
        rights: &[Read, Derive],
        grant_temporary: true,
        holder_lease_expires_at_ms: None,
        expires_at_ms: 100,
    };
    auth.check_for_work(&initiator, &revision, &work).unwrap();
    let expired_lease = FileWork {
        holder_lease_expires_at_ms: Some(10),
        ..work
    };
    assert_eq!(
        auth.ensure_for_work(&initiator, &revision, &expired_lease),
        Err(AccessError::Denied)
    );
    assert!(auth.grants.unrevoked_grants(|_| true).unwrap().is_empty());
    assert_eq!(
        auth.authorize_for_work(&initiator, &revision, Read, &work),
        Err(AccessError::Denied)
    );
    auth.ensure_for_work(&initiator, &revision, &work).unwrap();
    let grant = auth.share_for_work(&initiator, &revision, &work).unwrap();
    assert_eq!(auth.grants.unrevoked_grants(|_| true).unwrap().len(), 1);
    drop(auth);
    let auth = fixture.open();
    let inventory = auth.grants(&initiator, &initiator, &revision).unwrap();
    assert_eq!(inventory, std::slice::from_ref(&grant));
    assert_eq!(grant.scoped_order_id.as_deref(), Some(work.order_id));
    assert_eq!(
        serde_json::to_value(&grant).unwrap()["scoped_order_id"],
        work.order_id
    );
    for right in [Read, Derive] {
        auth.authorize_for_work(&initiator, &revision, right, &work)
            .unwrap();
        assert!(
            !auth
                .rights(&finance, &initiator, &revision)
                .unwrap()
                .contains(&right)
        );
    }
    let renewed = FileWork {
        holder_lease_expires_at_ms: Some(20),
        ..work
    };
    auth.authorize_for_work(&initiator, &revision, Read, &renewed)
        .unwrap();
    assert_eq!(
        auth.share_for_work(&initiator, &revision, &renewed)
            .unwrap(),
        grant
    );
    fixture.clock.0.store(20, Ordering::Relaxed);
    for edited in [
        renewed,
        FileWork {
            order_id: "order-02",
            ..work
        },
        FileWork {
            holder: &principal("new"),
            ..work
        },
        FileWork {
            initiator: &principal("new"),
            ..work
        },
        FileWork {
            grant_temporary: false,
            ..work
        },
        FileWork {
            rights: &[Read],
            ..work
        },
        FileWork {
            inputs: &[file(1), file(2)],
            ..work
        },
        FileWork {
            rights: &[Read, Deliver],
            ..work
        },
        FileWork {
            inputs: &[file(2)],
            ..work
        },
        FileWork {
            expires_at_ms: 101,
            ..work
        },
    ] {
        assert_eq!(
            auth.authorize_for_work(&initiator, &revision, Read, &edited),
            Err(AccessError::Denied)
        );
    }
    assert_eq!(
        auth.authorize_for_work(&initiator, &revision, Deliver, &work),
        Err(AccessError::Denied)
    );
    auth.revoke(&initiator, &initiator, &revision, &inventory[0].grant_id)
        .unwrap();
    assert!(
        auth.grants(&initiator, &initiator, &revision)
            .unwrap()
            .is_empty()
    );
    auth.share(
        &initiator,
        &initiator,
        &revision,
        finance.clone(),
        vec![Read, Derive],
        120,
        Uuid::new_v4(),
    )
    .unwrap();
    assert!(
        auth.rights(&finance, &initiator, &revision)
            .unwrap()
            .contains(&Read)
    );
    assert_eq!(
        auth.check_for_work(&initiator, &revision, &work),
        Err(AccessError::Denied)
    );
    assert_eq!(
        auth.ensure_for_work(&initiator, &revision, &work),
        Err(AccessError::Denied)
    );
    assert_eq!(
        auth.authorize_for_work(&initiator, &revision, Read, &work),
        Err(AccessError::Denied)
    );
}

#[test]
fn qualified_principals_expiry_and_independent_grants() {
    let fixture = Fixture::new();
    let auth = fixture.open();
    let owner = principal("owner");
    let initiator = principal("requester");
    let holder = principal("finance");
    let revision = file(1);
    let unqualified = PrincipalRef::new(PrincipalKind::SharedAgent, "finance").unwrap();
    assert_eq!(
        auth.share(
            &owner,
            &owner,
            &revision,
            unqualified,
            vec![Read],
            100,
            Uuid::new_v4()
        ),
        Err(AccessError::Invalid)
    );
    let work = FileWork {
        order_id: "order",
        initiator: &initiator,
        holder: &holder,
        inputs: std::slice::from_ref(&revision),
        rights: &[Read],
        grant_temporary: false,
        holder_lease_expires_at_ms: None,
        expires_at_ms: 90,
    };
    assert_eq!(
        auth.check_for_work(&owner, &revision, &work),
        Err(AccessError::Denied)
    );
    let requester_grant = auth
        .share(
            &owner,
            &owner,
            &revision,
            initiator.clone(),
            vec![Read],
            100,
            Uuid::new_v4(),
        )
        .unwrap();
    assert_eq!(
        auth.check_for_work(&owner, &revision, &work),
        Err(AccessError::Denied)
    );
    auth.share(
        &owner,
        &owner,
        &revision,
        holder.clone(),
        vec![Read, Deliver],
        100,
        Uuid::new_v4(),
    )
    .unwrap();
    auth.ensure_for_work(&owner, &revision, &work).unwrap();
    assert_eq!(auth.grants.unrevoked_grants(|_| true).unwrap().len(), 2);
    auth.authorize_for_work(&owner, &revision, Read, &work)
        .unwrap();
    fixture.clock.0.store(90, Ordering::Relaxed);
    assert_eq!(
        auth.authorize_for_work(&owner, &revision, Read, &work),
        Err(AccessError::Denied)
    );
    auth.revoke(&owner, &owner, &revision, &requester_grant.grant_id)
        .unwrap();
    let later = FileWork {
        order_id: "later",
        expires_at_ms: 98,
        ..work
    };
    assert_eq!(
        auth.authorize_for_work(&owner, &revision, Read, &later),
        Err(AccessError::Denied)
    );
    assert!(
        auth.rights(&holder, &owner, &revision)
            .unwrap()
            .contains(&Deliver)
    );
    fixture.clock.0.store(100, Ordering::Relaxed);
    assert!(auth.rights(&holder, &owner, &revision).unwrap().is_empty());
    assert!(auth.grants(&owner, &owner, &revision).unwrap().is_empty());
}

#[test]
fn read_expiry_tracks_the_last_independent_read_and_excludes_other_actions() {
    let fixture = Fixture::new();
    let auth = fixture.open();
    let owner = principal("owner");
    let reader = principal("reader");
    let revision = file(1);
    assert_eq!(auth.read_expiry(&owner, &owner, &revision), Ok(None));
    let expiry = || auth.read_expiry(&reader, &owner, &revision);
    let issue = |rights: Vec<FileRight>, until: u64| {
        auth.share(
            &owner,
            &owner,
            &revision,
            reader.clone(),
            rights,
            until,
            Uuid::new_v4(),
        )
        .unwrap()
    };
    issue(vec![Derive], 150);
    assert_eq!(expiry(), Err(AccessError::Denied));
    issue(vec![Read], 70);
    let longer = issue(vec![Read], 120);
    assert_eq!(expiry(), Ok(Some(120)));
    auth.revoke(&owner, &owner, &revision, &longer.grant_id)
        .unwrap();
    assert_eq!(expiry(), Ok(Some(70)));
    fixture.clock.0.store(70, Ordering::Relaxed);
    assert_eq!(expiry(), Err(AccessError::Denied));
}

#[test]
fn scoped_child_cannot_outlive_or_switch_its_delegating_parent() {
    let fixture = Fixture::new();
    let auth = fixture.open();
    let owner = principal("owner");
    let initiator = principal("requester");
    let holder = principal("analyst");
    let revision = file(1);
    let work = FileWork {
        order_id: "order",
        initiator: &initiator,
        holder: &holder,
        inputs: std::slice::from_ref(&revision),
        rights: &[Read, Derive],
        grant_temporary: true,
        holder_lease_expires_at_ms: None,
        expires_at_ms: 90,
    };
    let delegate = |auth: &FileGrants| {
        auth.share(
            &owner,
            &owner,
            &revision,
            initiator.clone(),
            vec![Read, Derive, Reshare],
            100,
            Uuid::new_v4(),
        )
        .unwrap()
    };
    let parent = delegate(&auth);
    let too_long = FileWork {
        expires_at_ms: 101,
        ..work
    };
    assert_eq!(
        auth.check_for_work(&owner, &revision, &too_long),
        Err(AccessError::Denied)
    );
    auth.ensure_for_work(&owner, &revision, &work).unwrap();
    drop(auth);
    let auth = fixture.open();
    auth.authorize_for_work(&owner, &revision, Derive, &work)
        .unwrap();
    let inventory = auth.grants(&owner, &owner, &revision).unwrap();
    assert_eq!(inventory.len(), 2);
    assert!(
        inventory.iter().any(|grant| grant.grantee == holder
            && grant.scoped_order_id.as_deref() == Some(work.order_id))
    );
    delegate(&auth);
    auth.revoke(&owner, &owner, &revision, &parent.grant_id)
        .unwrap();
    assert_eq!(
        auth.authorize_for_work(&owner, &revision, Derive, &work),
        Err(AccessError::Denied)
    );
    assert_eq!(
        auth.ensure_for_work(&owner, &revision, &work),
        Err(AccessError::Denied)
    );
    assert_eq!(auth.grants(&owner, &owner, &revision).unwrap().len(), 1);
}

#[test]
fn existing_access_order_never_creates_a_grant_even_after_revocation() {
    let fixture = Fixture::new();
    let auth = fixture.open();
    let owner = principal("owner");
    let holder = principal("analyst");
    let revision = file(1);
    let work = FileWork {
        order_id: "existing",
        initiator: &owner,
        holder: &holder,
        inputs: std::slice::from_ref(&revision),
        rights: &[Read],
        grant_temporary: false,
        holder_lease_expires_at_ms: None,
        expires_at_ms: 90,
    };
    assert_eq!(
        auth.ensure_for_work(&owner, &revision, &work),
        Err(AccessError::Denied)
    );
    let direct = auth
        .share(
            &owner,
            &owner,
            &revision,
            holder.clone(),
            vec![Read],
            100,
            Uuid::new_v4(),
        )
        .unwrap();
    auth.ensure_for_work(&owner, &revision, &work).unwrap();
    auth.authorize_for_work(&owner, &revision, Read, &work)
        .unwrap();
    assert_eq!(
        auth.share_for_work(&owner, &revision, &work),
        Err(AccessError::Denied)
    );
    assert_eq!(auth.grants(&owner, &owner, &revision).unwrap().len(), 1);
    let explicit = FileWork {
        order_id: "explicit",
        grant_temporary: true,
        ..work
    };
    // A separately requested grant is visible even with independent access.
    auth.ensure_for_work(&owner, &revision, &explicit).unwrap();
    assert_eq!(auth.grants(&owner, &owner, &revision).unwrap().len(), 2);
    auth.revoke(&owner, &owner, &revision, &direct.grant_id)
        .unwrap();
    drop(auth);
    let auth = fixture.open();
    assert_eq!(
        auth.check_for_work(&owner, &revision, &work),
        Err(AccessError::Denied)
    );
    assert_eq!(
        auth.ensure_for_work(&owner, &revision, &work),
        Err(AccessError::Denied)
    );
    assert_eq!(
        auth.authorize_for_work(&owner, &revision, Read, &work),
        Err(AccessError::Denied)
    );
    assert_eq!(
        auth.share_for_work(&owner, &revision, &work),
        Err(AccessError::Denied)
    );
    auth.authorize_for_work(&owner, &revision, Read, &explicit)
        .unwrap();
    assert_eq!(auth.grants(&owner, &owner, &revision).unwrap().len(), 1);
}

#[test]
fn file_custody_cannot_be_used_to_revoke_a_controller_eligible_grant() {
    let fixture = Fixture::new();
    let auth = fixture.open();
    let recipient = principal("other");
    let reference = auth
        .grants
        .issue_root(
            &AdmissionGuard::none(),
            &auth.root,
            EvidenceId::new("not-a-file-grant").unwrap(),
            recipient.clone(),
            None,
            ExecutionRestrictions::unrestricted(),
        )
        .unwrap();
    let current = || {
        auth.grants
            .resolve_controller_lineage(std::slice::from_ref(&reference), &recipient, None)
            .is_ok()
    };
    assert!(current());
    assert_eq!(
        auth.grants.revoke(
            &AdmissionGuard::none(),
            &auth.root,
            &reference,
            &mut FileCustody(&auth)
        ),
        Err(GrantRefusal::Unavailable)
    );
    assert!(current());
}
