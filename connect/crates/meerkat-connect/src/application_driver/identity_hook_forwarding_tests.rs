//! The hooks Meta asks of the gateway host after the installed host is
//! adopted are defined on the Driver and ask that host: the three identity
//! hooks, the host's runnables and the host's routes with the send precheck.
//!
//! These rows read the Driver's source. The installed host answers these
//! hooks with the trait's defaults today, so no run can tell a forward
//! from the Driver's own default: what a row can hold is that each hook is
//! written in the Driver's impl and hands the call to the host `installed()`
//! returns. A hook that goes back to the trait's default fails its row.
//! Nothing here qualifies an adoption, a retirement, an identity request, a
//! schedule fire or a route.

const DRIVER: &str = include_str!("../application_driver.rs");

/// The Driver's impl of the gateway host trait, from its opening line to the
/// brace that closes it.
fn driver_impl() -> &'static str {
    let Some(start) = DRIVER.find("impl GatewayHostComposition for Driver {") else {
        panic!("the Driver's impl of the gateway host trait is not in its source");
    };
    let from_start = &DRIVER[start..];
    let Some(end) = from_start.find("\n}\n") else {
        panic!("the Driver's impl of the gateway host trait does not close");
    };
    &from_start[..end]
}

/// The text of one method of the Driver's impl, from its `fn` line to the
/// brace that closes it.
fn hook(name: &str) -> &'static str {
    let body = driver_impl();
    let Some(start) = body.find(&format!("fn {name}(")) else {
        panic!(
            "the Driver leaves `{name}` at the trait's default: the installed host is never asked"
        );
    };
    let from_start = &body[start..];
    let Some(end) = from_start.find("\n    }\n") else {
        panic!("`{name}` does not close inside the Driver's impl");
    };
    &from_start[..end]
}

fn asks_the_installed_host(name: &str) {
    let text = hook(name);
    assert!(
        text.contains("self.installed()"),
        "`{name}` does not take the host from installed():\n{text}"
    );
    assert!(
        text.contains(&format!("host.{name}(")),
        "`{name}` does not hand the call to the installed host:\n{text}"
    );
}

#[test]
fn the_driver_hands_a_retired_identity_member_to_the_installed_host_once_adopted() {
    asks_the_installed_host("identity_member_retired");
}

#[test]
fn the_driver_hands_the_check_of_an_identity_request_to_the_installed_host_once_adopted() {
    asks_the_installed_host("validate_identity_request");
}

#[test]
fn the_driver_hands_the_consequences_of_an_identity_request_to_the_installed_host_once_adopted() {
    asks_the_installed_host("identity_consequences");
}

#[test]
fn the_driver_asks_the_installed_host_for_its_runnables_once_adopted() {
    asks_the_installed_host("host_runnables");
}

#[test]
fn the_driver_hands_the_send_precheck_of_the_host_routes_to_the_installed_host() {
    asks_the_installed_host("host_app_routes_with_send_precheck");
}
