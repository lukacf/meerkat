//! One Connect terminal with a standalone agent and optional realm setup.
use clap::{Parser, Subcommand};
use std::process::ExitCode;

#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    all(windows, target_arch = "x86_64")
))]
mod agent;
#[cfg(feature = "cli")]
mod main_connector;
#[cfg(feature = "cli")]
mod setup_cli;
#[cfg(feature = "cli")]
use meerkat_connect::{ConnectError, ConnectSession, terminal::display_text};

#[derive(Parser)]
#[command(version, about = "Discover tools for a running Meerkat agent")]
#[cfg_attr(not(feature = "cli"), command(subcommand_required = true))]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[cfg(feature = "cli")]
    #[command(flatten)]
    setup: setup_cli::SetupOptions,
}

#[derive(Subcommand)]
enum Command {
    /// Start a standalone agent that can request missing tools.
    #[cfg(any(
        target_os = "linux",
        target_os = "macos",
        all(windows, target_arch = "x86_64")
    ))]
    Agent(Box<agent::Options>),
    /// Inspect, set or remove credentials for an existing service without setup or a model.
    #[cfg(feature = "cli")]
    Credentials {
        #[command(subcommand)]
        action: setup_cli::CredentialAction,
    },
}

fn main() -> ExitCode {
    match meerkat_runtime::host_stack::run_host("meerkat-connect", cli_main) {
        Ok(result) => result,
        Err(error) => {
            eprintln!("Connect startup failed. {:?}", error.to_string());
            ExitCode::FAILURE
        }
    }
}

async fn cli_main() -> ExitCode {
    let cli = Cli::parse();
    #[cfg(feature = "cli")]
    if let Err(error) = cli.check_command_options() {
        eprintln!("{}", display_text(&error.to_string()));
        return ExitCode::FAILURE;
    }
    #[cfg(any(
        target_os = "linux",
        target_os = "macos",
        all(windows, target_arch = "x86_64")
    ))]
    if let Some(Command::Agent(options)) = cli.command {
        return match agent::run(*options).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("Agent session failed. {:?}", error.to_string());
                ExitCode::FAILURE
            }
        };
    }
    #[cfg(feature = "cli")]
    match setup_cli::run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", display_text(&error.to_string()));
            ExitCode::FAILURE
        }
    }
    #[cfg(not(feature = "cli"))]
    {
        eprintln!("Run the agent command from a Linux, macOS or Windows x64 terminal.");
        ExitCode::FAILURE
    }
}

#[cfg(all(
    test,
    any(
        target_os = "linux",
        target_os = "macos",
        all(windows, target_arch = "x86_64")
    )
))]
mod tests {
    use super::*;

    const AGENT: [&str; 5] = ["agent", "--config", "local.toml", "--model", "fixture"];

    #[test]
    fn standalone_agent_owns_its_model_and_configuration() {
        let cli = Cli::try_parse_from(["meerkat-connect"].into_iter().chain(AGENT)).unwrap();
        #[cfg(feature = "cli")]
        cli.check_command_options().unwrap();
        assert!(matches!(cli.command, Some(Command::Agent(_))));
        assert!(Cli::try_parse_from(["meerkat-connect", "agent", "--model", "fixture"]).is_err());
        #[cfg(not(feature = "cli"))]
        assert!(Cli::try_parse_from(["meerkat-connect"]).is_err());
    }

    #[cfg(feature = "cli")]
    #[test]
    fn agent_cannot_inherit_setup_or_realm_options() {
        for flag in [
            &["--realm", "work"][..],
            &["--state-root", "state"],
            &["--context-root", "context"],
            &["--user-config-root", "user"],
            &["--paired-host", "https://example.invalid"],
            &["--choose-model"],
            &["--model", "other"],
            &["--stdio"],
            &["--provider-stdio", "--provider-native-default"],
        ] {
            let command = ["meerkat-connect"]
                .into_iter()
                .chain(flag.iter().copied())
                .chain(AGENT);
            if let Ok(cli) = Cli::try_parse_from(command) {
                assert!(cli.check_command_options().is_err(), "{flag:?}");
            }
        }
    }
}
