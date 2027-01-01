//! Private Forge process protocol. Only the local operator supplies files
//! and program settings. A review lives in one planner and ends on approval
//! or EOF. The detached host reopens the same inputs under native ownership.

use super::{
    ContentDigest, Mode, Options, PortableTeam, Result, ReviewedFile, background, managed,
    startup_review, stdio,
};
use clap::{Args, FromArgMatches};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    fs,
    io::{self, Read, Write},
    path::PathBuf,
};
use uuid::Uuid;

#[derive(Args)]
struct Target {
    #[arg(long)]
    project: String,
    #[arg(long)]
    team: PathBuf,
    #[arg(long)]
    approved_sha256: String,
    #[arg(long)]
    state_dir: PathBuf,
    #[arg(long)]
    meerkat_config: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Setup { command: startup_review::Action },
    Deploy { launch: Uuid },
}

// Transport only. The normal launcher rechecks the original hashes and
// selected generation. This does not confer any service or model grant.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    launch: Uuid,
    team: ContentDigest,
    destination: Option<ContentDigest>,
    live_revision: usize,
    inputs: ContentDigest,
}

pub(super) fn commands(cli: clap::Command) -> clap::Command {
    cli.subcommand(clap::Command::new("browser-models").hide(true))
        .subcommand(Target::augment_args(
            clap::Command::new("browser-plan").hide(true),
        ))
        .subcommand(Target::augment_args(
            clap::Command::new("browser-host").hide(true),
        ))
        .subcommand(background::BrowserControl::augment_args(
            clap::Command::new("browser-control").hide(true),
        ))
}

pub(super) async fn run(name: &str, args: &clap::ArgMatches) -> Result<()> {
    match name {
        "browser-models" => send(guide_models()?),
        "browser-plan" => {
            let target = Target::from_arg_matches(args)?;
            if Box::pin(target.plan()).await.is_err() {
                send(
                    json!({"error":"Could not verify the local team, model configuration or saved services. Reopen the current design and check the installation."}),
                )?;
            }
            Ok(())
        }
        "browser-host" => Box::pin(Target::from_arg_matches(args)?.start()).await,
        "browser-control" => {
            background::BrowserControl::from_arg_matches(args)?
                .run()
                .await
        }
        _ => Err("Unknown browser command".into()),
    }
}

#[derive(Serialize)]
struct GuideModels {
    anthropic: Vec<&'static str>,
    openai: Vec<&'static str>,
    gemini: Vec<&'static str>,
}

// Available before setup. The Guide chooses from the linked catalog without
// opening a project or inspecting the operator's accounts.
fn guide_models() -> Result<GuideModels> {
    use meerkat_core::{Provider, model_profile::catalog::ModelReleaseStage};
    fn ids(provider: Provider) -> Result<Vec<&'static str>> {
        let group = meerkat_models::provider_defaults()
            .iter()
            .find(|group| group.provider == provider.as_str())
            .ok_or("Guide provider missing from the model catalog")?;
        // The Guide makes ordinary agent turns with an API key. Live voice and
        // experimental routes require their own transport and admission.
        let mut ids: Vec<_> = group
            .models
            .iter()
            .filter(|model| {
                model.release_stage == ModelReleaseStage::Stable
                    && meerkat_models::capabilities_for(provider, model.id)
                        .is_some_and(|capability| !capability.realtime)
            })
            .map(|model| model.id)
            .collect();
        ids.sort_by_key(|id| *id != group.default_model_id);
        if ids.first() != Some(&group.default_model_id) {
            return Err("Guide default is unavailable for ordinary model turns".into());
        }
        Ok(ids)
    }
    Ok(GuideModels {
        anthropic: ids(Provider::Anthropic)?,
        openai: ids(Provider::OpenAI)?,
        gemini: ids(Provider::Gemini)?,
    })
}

fn decode<T: serde::de::DeserializeOwned>(line: &str) -> Result<T> {
    serde_json::from_str::<super::unique_json::UniqueJson>(line)?;
    Ok(serde_json::from_str(line)?)
}

fn send(value: impl Serialize) -> Result<()> {
    let line = serde_json::to_string(&value)?;
    if line.len() > 4 * 1024 * 1024 {
        return Err("Local response too large".into());
    }
    let mut out = io::stdout().lock();
    writeln!(out, "{line}")?;
    out.flush()?;
    Ok(())
}

// Only browser-host maps these startup phases to process exit codes. No
// diagnostics, paths or credentials cross the detached process boundary.
// The browser client still needs a matching control reply for success.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[repr(u8)]
pub(super) enum LaunchFailure {
    #[error("invalid colony launch receipt")]
    Receipt = 41,
    #[error("unable to reopen reviewed team or model settings")]
    Inputs = 42,
    #[error("unable to bind the reviewed destination")]
    Destination = 43,
    #[error("host inputs changed after review")]
    Changed = 44,
}

impl Target {
    fn load(&self) -> Result<(Options, meerkat_core::Config, PortableTeam, Vec<u8>)> {
        if !self.state_dir.is_absolute() || !self.team.is_absolute() {
            return Err("Use absolute local paths".into());
        }
        let pin = ContentDigest::parse(self.approved_sha256.clone())?;
        let mut bytes = Vec::new();
        const LIMIT: u64 = 1024 * 1024;
        fs::File::open(&self.team)?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT {
            return Err("Team exceeds the browser review limit".into());
        }
        ReviewedFile::new(&bytes, &pin).map_err(|_| "Team changed after review")?;
        let team = PortableTeam::parse(&self.project, &bytes)?;
        let mut options = Options {
            project: self.project.clone(),
            team: self.team.clone(),
            approved_sha256: self.approved_sha256.clone(),
            state_dir: Some(self.state_dir.clone()),
            meerkat_config: self.meerkat_config.clone(),
            destination: None,
            destination_sha256: None,
            config_pin: None,
            add_reads: vec![],
            add_reads_sha256: vec![],
            apply_reads_at: None,
            interactive: true,
            check: false,
            startup: Default::default(),
            draft_read: None,
            draft_startup: None,
            finder: None,
            playtest_runner: None,
            daily_draft: Default::default(),
        };
        let config = super::load_config(&mut options)?;
        Ok((options, config, team, bytes))
    }

    async fn bind(
        &self,
        options: &mut Options,
        base: Option<&ContentDigest>,
        live_revision: usize,
    ) -> Result<(ContentDigest, Option<super::TeamSelection>)> {
        if let Some(pin) = base {
            let path = self.state_dir.join("startup.json");
            ReviewedFile::new(&startup_review::reviewed_bytes(&path)?, pin)
                .map_err(|_| "Startup service selection changed")?;
            options.destination = Some(path);
            options.destination_sha256 = Some(pin.to_string());
        } else {
            match self.state_dir.join("startup.json").symlink_metadata() {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                _ => return Err("Startup service selection changed".into()),
            }
        }
        let selection = managed::recover_selection(options).await?;
        let inputs = serde_json::to_vec(&(
            &self.state_dir,
            &self.project,
            &self.approved_sha256,
            &self.meerkat_config,
            &options.config_pin,
            base,
            &selection,
            &options.add_reads_sha256,
            live_revision,
        ))?;
        Ok((ContentDigest::of_bytes(&inputs), selection))
    }

    async fn plan(&self) -> Result<()> {
        let (mut options, config, team, bytes) = self.load()?;
        let mut review = Box::pin(startup_review::Review::open(
            &team,
            &bytes,
            &config,
            &self.state_dir,
        ))
        .await?;
        send(json!({"services":review.view(&team,&config)?}))?;
        while let Some(line) = stdio::read_line(&mut io::stdin().lock())? {
            let Ok(request) = decode::<Request>(&line) else {
                send(json!({"error":"Unknown setup request. Refresh the service review."}))?;
                continue;
            };
            match request {
                Request::Setup { command } => {
                    let listing =
                        matches!(&command, startup_review::Action::ListPackageTools { .. });
                    match Box::pin(review.act(&team, &bytes, &config, &self.state_dir, command))
                        .await
                    {
                        Ok(result) => {
                            send(json!({"services":review.view(&team,&config)?,"result":result}))?
                        }
                        Err(error) if error.is::<startup_review::InstallationUnavailable>() => {
                            send(
                                json!({"error":startup_review::InstallationUnavailable.to_string()}),
                            )?;
                        }
                        Err(error) if listing => {
                            use meerkat_connect::provisioning::acquisition::InstalledReadError;
                            let message = error
                                .downcast_ref::<InstalledReadError>()
                                .unwrap_or(&InstalledReadError::Transport)
                                .listing_message();
                            send(json!({"error":message}))?;
                        }
                        Err(_) => send(
                            json!({"error":"The host could not confirm this service choice. Check the reviewed details and refresh before trying again."}),
                        )?,
                    }
                }
                Request::Deploy { launch } => {
                    if !review.ready() || launch.is_nil() {
                        send(json!({"error":"Review the startup services before deploying."}))?;
                        continue;
                    }
                    let destination = review.destination_sha256().cloned();
                    let live_revision = Box::pin(review.checked_live_revision(
                        &self.project,
                        &bytes,
                        &config,
                        &self.state_dir,
                    ))
                    .await?;
                    let (inputs, selection) = self
                        .bind(&mut options, destination.as_ref(), live_revision)
                        .await?;
                    review.verify_selection(selection.as_ref(), &options.add_reads_sha256)?;
                    let receipt = Receipt {
                        launch,
                        team: ContentDigest::of_bytes(&bytes),
                        destination,
                        live_revision,
                        inputs,
                    };
                    send(json!({"receipt":receipt}))?;
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    async fn start(&self) -> Result<()> {
        let line = stdio::read_line(&mut io::stdin().lock())
            .map_err(|_| LaunchFailure::Receipt)?
            .ok_or(LaunchFailure::Receipt)?;
        let receipt: Receipt = decode(&line).map_err(|_| LaunchFailure::Receipt)?;
        if receipt.launch.is_nil() {
            return Err(LaunchFailure::Receipt.into());
        }
        let (mut options, config, _, bytes) = self.load().map_err(|_| LaunchFailure::Inputs)?;
        if receipt.team != ContentDigest::of_bytes(&bytes) {
            return Err(LaunchFailure::Changed.into());
        }
        let (inputs, selection) = self
            .bind(
                &mut options,
                receipt.destination.as_ref(),
                receipt.live_revision,
            )
            .await
            .map_err(|_| LaunchFailure::Destination)?;
        if receipt.inputs != inputs {
            return Err(LaunchFailure::Changed.into());
        }
        // Planning and rejected receipts never create a destination. Pin the
        // private state path for the lifetime of the approved Windows host.
        #[cfg(windows)]
        let _root = {
            startup_review::ensure_state_root(&self.state_dir)
                .map_err(|_| LaunchFailure::Destination)?;
            forge_windows::storage::private_directory(&self.state_dir)
                .map_err(|_| LaunchFailure::Destination)?
        };
        if Box::pin(super::run_team(
            &options,
            &config,
            selection.as_ref(),
            Mode::Browser {
                launch: receipt.launch,
                live_revision: receipt.live_revision,
            },
        ))
        .await?
        .is_some()
        {
            return Err("Unexpected team replacement".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_models_accepts_no_setup_arguments() {
        let parse = |args: &[&str]| {
            crate::colony_command().try_get_matches_from(
                ["meerkat-colony", "browser-models"]
                    .into_iter()
                    .chain(args.iter().copied()),
            )
        };
        assert_eq!(
            parse(&[]).unwrap().subcommand_name(),
            Some("browser-models")
        );
        for args in [
            &["arbitrary"][..],
            &["--state-dir", "/tmp/state"],
            &["--meerkat-config", "other.toml"],
            &["--project", "other"],
            &["--provider", "anthropic"],
        ] {
            assert!(parse(args).is_err());
        }
    }

    #[test]
    fn browser_models_lists_only_core_ids_with_each_default_first() {
        let output = serde_json::to_value(guide_models().unwrap()).unwrap();
        assert_eq!(output.as_object().unwrap().len(), 3);
        use meerkat_core::Provider;
        for provider in [Provider::Anthropic, Provider::OpenAI, Provider::Gemini] {
            let group = meerkat_models::provider_defaults()
                .iter()
                .find(|group| group.provider == provider.as_str())
                .unwrap();
            let ids = output[provider.as_str()].as_array().unwrap();
            assert_eq!(ids[0], group.default_model_id);
            let unique = ids
                .iter()
                .map(|id| id.as_str().unwrap())
                .collect::<std::collections::BTreeSet<_>>();
            assert_eq!(ids.len(), unique.len());
            for model in &group.models {
                let capability = meerkat_models::capabilities_for(provider, model.id).unwrap();
                let ordinary = !capability.realtime
                    && matches!(
                        model.release_stage,
                        meerkat_core::model_profile::catalog::ModelReleaseStage::Stable
                    );
                assert_eq!(unique.contains(model.id), ordinary, "{}", model.id);
            }
        }
    }

    #[tokio::test]
    async fn launch_inputs_bind_the_reviewed_live_revision() -> Result<()> {
        let root = tempfile::tempdir()?;
        let bytes = include_bytes!("../../tests/fixtures/portable/team.json");
        let target = Target {
            project: "launch-brief".into(),
            team: root.path().join("team.json"),
            approved_sha256: ContentDigest::of_bytes(bytes).to_string(),
            state_dir: root.path().join("state"),
            meerkat_config: None,
        };
        fs::write(&target.team, bytes)?;
        let (mut options, _, _, _) = target.load()?;
        let (before, _) = target.bind(&mut options, None, 0).await?;
        let (after, _) = target.bind(&mut options, None, 1).await?;
        assert_ne!(before, after);
        assert!(!target.state_dir.exists());
        Ok(())
    }

    #[test]
    fn browser_deploy_only_selects_a_launch() {
        let id = Uuid::new_v4();
        let input = format!(r#"{{"action":"deploy","launch":"{id}"}}"#);
        assert!(matches!(decode::<Request>(&input),Ok(Request::Deploy{launch}) if launch==id));
        for extra in [
            r#""launch":null"#,
            r#""team":"other""#,
            r#""action":"deploy""#,
            r#""config":"other""#,
            r#""live_revision":1"#,
        ] {
            let invalid = format!("{},{}{}", &input[..input.len() - 1], extra, "}");
            assert!(decode::<Request>(&invalid).is_err());
        }
    }
}
