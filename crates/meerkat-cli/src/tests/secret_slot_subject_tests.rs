//! A session's named secret slots are granted by its host by who the session
//! is. The command line is the host's own operator: it picks the realm a run
//! is in, and it has no argument that names a slot or a member binding for a
//! session, so nothing typed on a command line reaches the slot policy as a
//! name.

use clap::CommandFactory;

use super::super::Cli;

fn collect_arguments(command: &clap::Command, found: &mut Vec<String>) {
    for argument in command.get_arguments() {
        found.push(argument.get_id().as_str().to_owned());
        if let Some(long) = argument.get_long() {
            found.push(long.to_owned());
        }
    }
    for subcommand in command.get_subcommands() {
        collect_arguments(subcommand, found);
    }
}

#[test]
fn no_command_line_argument_names_a_secret_slot_or_a_member_binding() {
    let mut found = Vec::new();
    collect_arguments(&Cli::command(), &mut found);
    assert!(
        found.iter().any(|name| name == "realm"),
        "the row reads the command line's own arguments: {found:?}"
    );
    for word in [
        "secret_slot",
        "secret-slot",
        "member_binding",
        "member-binding",
    ] {
        assert!(
            !found.iter().any(|name| name.contains(word)),
            "a command line argument names `{word}`"
        );
    }
}
