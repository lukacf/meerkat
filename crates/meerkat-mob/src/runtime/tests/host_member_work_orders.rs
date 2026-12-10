//! Member work orders as a declared host capability, at the mob actor with a
//! host stub that serves bind, rebind, revoke and status. The stub places no
//! member, so these rows cover what needs none: what a bound host declared is
//! recorded and shown, a host that declares nothing is recorded as before,
//! and a host may stop declaring while no member admitted under the
//! declaration is placed there.

use super::*;

/// A bound host is recorded with what it declared: in the bind report, in
/// MobMachine's fact, in the stored record, in the wire flags and in the
/// hosts list. A host that declares nothing leaves the member out of every
/// serialized form, so its record and its answers keep their bytes.
#[tokio::test]
async fn a_bound_host_is_recorded_and_shown_with_what_it_declared_about_member_work_orders() {
    let _serial = lock_real_comms_tests();
    for declared in [false, true] {
        let label = if declared {
            "host-declares-member-work-orders"
        } else {
            "host-declares-no-member-work-orders"
        };
        let (handle, mob_id, runtime_metadata) = create_host_ceremony_mob(label).await;
        let stub = spawn_host_daemon_stub(label, None).await;
        stub.declare_member_work_orders(declared);

        let report = handle
            .bind_host(stub.bind_request())
            .await
            .expect("bind host");
        assert_eq!(
            report.capabilities.member_work_orders, declared,
            "{label}: the bind report"
        );

        let host_id = host_dsl::HostId::from(stub.peer_id.to_string());
        let state = handle
            .query_machine_state()
            .await
            .expect("query machine state");
        assert_eq!(
            state.host_member_work_orders.get(&host_id).copied(),
            Some(declared),
            "{label}: MobMachine's fact"
        );

        let records = runtime_metadata
            .list_mob_host_authorities(&mob_id)
            .await
            .expect("load host authority records");
        assert_eq!(
            records.len(),
            1,
            "{label}: one durable record per bound host"
        );
        assert_eq!(
            records[0].capabilities.member_work_orders, declared,
            "{label}: the stored record"
        );

        let hosts = handle.hosts().expect("hosts list");
        assert_eq!(hosts.hosts.len(), 1, "{label}: one host");
        let listed = hosts.hosts[0]
            .capabilities
            .as_ref()
            .expect("a bound host lists its capabilities");
        assert_eq!(
            listed.member_work_orders, declared,
            "{label}: the hosts list"
        );

        let stored = serde_json::to_value(&records[0]).expect("the record serializes");
        let flags = serde_json::to_value(report.capabilities.to_wire()).expect("flags serialize");
        let reported = serde_json::to_value(&report.capabilities).expect("the report serializes");
        let listed = serde_json::to_value(listed).expect("the listed flags serialize");
        for (what, value) in [
            ("the stored record", &stored["capabilities"]),
            ("the wire flags", &flags),
            ("the serialized report", &reported),
            ("the listed flags", &listed),
        ] {
            assert_eq!(
                value.get("member_work_orders"),
                declared.then_some(&serde_json::Value::Bool(true)),
                "{label}: {what} names the member only for a host that declared it: {value}"
            );
        }
    }
}

/// With no member admitted under the declaration placed there, a host may
/// stop declaring member work orders: the next bind of the bound host takes
/// the record it declares now, and the mob runs on.
#[tokio::test]
async fn a_host_may_stop_declaring_member_work_orders_while_no_member_requires_them() {
    let _serial = lock_real_comms_tests();
    let (handle, mob_id, runtime_metadata) =
        create_host_ceremony_mob("host-stops-declaring-member-work-orders").await;
    let stub = spawn_host_daemon_stub("host-stops-declaring-member-work-orders", None).await;
    stub.declare_member_work_orders(true);
    handle
        .bind_host(stub.bind_request())
        .await
        .expect("bind host");

    stub.declare_member_work_orders(false);
    let report = handle
        .bind_host(stub.bind_request())
        .await
        .expect("the bind of the bound host takes the record it declares now");
    assert!(!report.capabilities.member_work_orders);

    let host_id = host_dsl::HostId::from(stub.peer_id.to_string());
    let state = handle
        .query_machine_state()
        .await
        .expect("query machine state");
    assert_eq!(
        state.host_member_work_orders.get(&host_id).copied(),
        Some(false)
    );
    let records = runtime_metadata
        .list_mob_host_authorities(&mob_id)
        .await
        .expect("load host authority records");
    assert!(!records[0].capabilities.member_work_orders);
    assert_eq!(
        handle.status().await.expect("the mob runs on"),
        MobState::Running
    );
    assert!(handle.lifecycle_observation().failure.is_none());
}

struct NoProviders;

#[async_trait::async_trait]
impl crate::runtime::host_actor::ProviderPresenceProbe for NoProviders {
    async fn resolvable_providers(
        &self,
    ) -> Result<Vec<meerkat_core::Provider>, crate::runtime::host_actor::ProviderPresenceProbeError>
    {
        Ok(Vec::new())
    }
}

/// A member host declares member work orders only when its operator turned
/// them on. The option is off unless stated, and a host that states nothing
/// answers with a capability record that does not name the member, as it
/// answered before the option existed.
#[tokio::test]
async fn a_member_host_declares_member_work_orders_only_when_its_operator_turned_them_on() {
    use crate::runtime::host_actor::{
        HostCapabilitiesComposer, HostCapabilityFacts, MobHostActorOptions,
    };
    let facts = HostCapabilityFacts {
        durable_sessions: true,
        memory_store: false,
        mcp: false,
    };
    assert!(
        !MobHostActorOptions::default().member_work_orders(),
        "off unless stated"
    );
    assert!(
        MobHostActorOptions::default()
            .with_member_work_orders(true)
            .member_work_orders()
    );

    let silent = HostCapabilitiesComposer::new(Arc::new(NoProviders), facts)
        .compose()
        .await
        .expect("compose capabilities");
    assert!(!silent.member_work_orders);
    let answered = serde_json::to_value(&silent).expect("capabilities serialize");
    assert!(
        answered.get("member_work_orders").is_none(),
        "a host that configures nothing answers without the member: {answered}"
    );

    let declaring = HostCapabilitiesComposer::new(Arc::new(NoProviders), facts)
        .with_member_work_orders(true)
        .compose()
        .await
        .expect("compose capabilities");
    assert!(declaring.member_work_orders);
    assert_eq!(
        serde_json::to_value(&declaring).expect("capabilities serialize")["member_work_orders"],
        serde_json::Value::Bool(true)
    );
}
