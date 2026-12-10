//! The workflow wrapper hands seven hooks of the gateway host to the Toolkit
//! host it wraps, unchanged.
//!
//! These rows read the wrapper's impl text. The wrapper holds the Toolkit
//! host as its concrete type, and that host answers the trait's defaults for
//! the seven hooks today, so no run can tell a forward from the default. What
//! a row holds is the text of the forward: from the hook's own signature it
//! derives the one body it accepts, the call of the same hook on the wrapped
//! host with the hook's own parameters in their order (awaited when the hook
//! is async), and nothing else. A hook that is missing (the trait's default),
//! names another hook, drops or reorders an argument, or does anything to the
//! answer fails its row.
//! Nothing here qualifies what the Toolkit host does with a call.

const WRAPPER: &str = include_str!("../installed.rs");

/// The wrapper's impl of the gateway host trait, from its opening line to the
/// line before the brace that closes it.
fn wrapper_impl() -> &'static str {
    let Some(start) = WRAPPER.find("impl GatewayHostComposition for InstalledWorkflowHost {")
    else {
        panic!("the wrapper's impl of the gateway host trait is not in its source");
    };
    let from_start = &WRAPPER[start..];
    let Some(end) = from_start.find("\n}\n") else {
        panic!("the wrapper's impl of the gateway host trait does not close");
    };
    &from_start[..=end]
}

/// The names of a hook's parameters after `self`, in their order, read from
/// the text between the parentheses of its signature.
fn parameter_names(signature: &str) -> Vec<String> {
    let mut depth = 0_usize;
    let mut previous = ' ';
    let mut chunk = String::new();
    let mut chunks = Vec::new();
    for character in signature.chars() {
        // The `>` of an arrow closes nothing.
        let arrow = character == '>' && previous == '-';
        previous = character;
        match character {
            '(' | '<' | '[' => depth += 1,
            ')' | '>' | ']' if depth > 0 && !arrow => depth -= 1,
            ')' => break,
            ',' if depth == 0 => {
                chunks.push(std::mem::take(&mut chunk));
                continue;
            }
            _ => {}
        }
        chunk.push(character);
    }
    chunks.push(chunk);
    chunks
        .iter()
        .filter_map(|chunk| {
            let chunk = chunk.trim();
            if chunk.is_empty() || chunk.ends_with("self") {
                return None;
            }
            let name = chunk.split(':').next().unwrap_or(chunk).trim();
            Some(name.strip_prefix("mut ").unwrap_or(name).to_owned())
        })
        .collect()
}

/// The body the wrapper gives a hook, without whitespace, and the one body a
/// bare forward of that hook has, derived from the hook's own signature.
fn written_and_bare_forward(name: &str) -> (String, String) {
    let text = wrapper_impl();
    let marker = format!("fn {name}(");
    let Some(start) = text.find(&marker) else {
        panic!(
            "the wrapper leaves `{name}` at the trait's default: the Toolkit host is never asked"
        );
    };
    let awaited = if text[..start].ends_with("async ") {
        ".await"
    } else {
        ""
    };
    let from_signature = &text[start + marker.len()..];
    let Some(end) = from_signature.find("\n    }\n") else {
        panic!("`{name}` does not close inside the wrapper's impl");
    };
    let method = &from_signature[..end];
    let Some(open) = method.find("{\n") else {
        panic!("`{name}` has no body in the wrapper's impl");
    };
    let (signature, body) = method.split_at(open);
    let written = body
        .chars()
        .skip(1)
        .filter(|character| !character.is_whitespace())
        .collect();
    let bare = format!(
        "self.host.{name}({}){awaited}",
        parameter_names(signature).join(",")
    );
    (written, bare)
}

fn is_handed_to_the_toolkit_host_unchanged(name: &str) {
    let (written, bare) = written_and_bare_forward(name);
    assert_eq!(
        written, bare,
        "`{name}` is not the bare forward of the same hook with its own arguments"
    );
}

#[test]
fn the_parameter_names_of_a_signature_are_read_in_their_order() {
    assert_eq!(
        parameter_names("&self) -> Option<A> "),
        Vec::<String>::new()
    );
    assert_eq!(
        parameter_names(
            "\n        &self,\n        members: Vec<a::B>,\n        mut done: Map<C, D>,\n    ) -> Result<(), E> "
        ),
        ["members", "done"]
    );
}

#[test]
fn provider_auth_persistence_is_handed_to_the_toolkit_host_unchanged() {
    is_handed_to_the_toolkit_host_unchanged("provider_auth_persistence");
}

#[test]
fn host_runnables_is_handed_to_the_toolkit_host_unchanged() {
    is_handed_to_the_toolkit_host_unchanged("host_runnables");
}

#[test]
fn identity_bootstrap_hold_is_handed_to_the_toolkit_host_unchanged() {
    is_handed_to_the_toolkit_host_unchanged("identity_bootstrap_hold");
}

#[test]
fn complete_held_identity_members_is_handed_to_the_toolkit_host_unchanged() {
    is_handed_to_the_toolkit_host_unchanged("complete_held_identity_members");
}

#[test]
fn identity_creation_policy_is_handed_to_the_toolkit_host_unchanged() {
    is_handed_to_the_toolkit_host_unchanged("identity_creation_policy");
}

#[test]
fn validate_identity_request_is_handed_to_the_toolkit_host_unchanged() {
    is_handed_to_the_toolkit_host_unchanged("validate_identity_request");
}

#[test]
fn identity_consequences_is_handed_to_the_toolkit_host_unchanged() {
    is_handed_to_the_toolkit_host_unchanged("identity_consequences");
}
