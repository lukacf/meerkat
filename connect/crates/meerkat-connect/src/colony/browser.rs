//! Private Forge process protocol. Only the local operator supplies files
//! and program settings. A review lives in one planner and ends on approval
//! or EOF. The detached host reopens the same inputs under native ownership.

use super::{
    ContentDigest, Mode, Options, PortableTeam, Result, ReviewedFile, background, managed,
    startup_review, stdio,
};
use clap::{Args, FromArgMatches};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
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
    inputs: ContentDigest,
}

pub(super) fn commands(cli: clap::Command) -> clap::Command {
    cli.subcommand(Target::augment_args(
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

fn decode<T: serde::de::DeserializeOwned>(line: &str) -> Result<T> {
    serde_json::from_str::<super::unique_json::UniqueJson>(line)?;
    Ok(serde_json::from_str(line)?)
}

fn send(value: Value) -> Result<()> {
    let line = serde_json::to_string(&value)?;
    if line.len() > 4 * 1024 * 1024 {
        return Err("Local response too large".into());
    }
    let mut out = io::stdout().lock();
    writeln!(out, "{line}")?;
    out.flush()?;
    Ok(())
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
    ) -> Result<(ContentDigest, Option<super::TeamSelection>)> {
        if let Some(pin) = base {
            let path = self.state_dir.join("startup.json");
            ReviewedFile::new(&fs::read(&path)?, pin)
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
                    match Box::pin(review.act(&team, &bytes, &config, &self.state_dir, command))
                        .await
                    {
                        Ok(result) => {
                            send(json!({"services":review.view(&team,&config)?,"result":result}))?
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
                    let (inputs, selection) = self.bind(&mut options, destination.as_ref()).await?;
                    review.verify_selection(selection.as_ref(), &options.add_reads_sha256)?;
                    let receipt = Receipt {
                        launch,
                        team: ContentDigest::of_bytes(&bytes),
                        destination,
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
        let line = stdio::read_line(&mut io::stdin().lock())?.ok_or("Missing launch selection")?;
        let receipt: Receipt = decode(&line)?;
        let (mut options, config, _, bytes) = self.load()?;
        if receipt.launch.is_nil() || receipt.team != ContentDigest::of_bytes(&bytes) {
            return Err("Launch selection changed".into());
        }
        let (inputs, selection) = self
            .bind(&mut options, receipt.destination.as_ref())
            .await?;
        if receipt.inputs != inputs {
            return Err("Host inputs changed after review".into());
        }
        if Box::pin(super::run_team(
            &options,
            &config,
            selection.as_ref(),
            Mode::Browser(receipt.launch),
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
    fn browser_deploy_only_selects_a_launch() {
        let id = Uuid::new_v4();
        let input = format!(r#"{{"action":"deploy","launch":"{id}"}}"#);
        assert!(matches!(decode::<Request>(&input),Ok(Request::Deploy{launch}) if launch==id));
        for extra in [
            r#""launch":null"#,
            r#""team":"other""#,
            r#""action":"deploy""#,
            r#""config":"other""#,
        ] {
            let invalid = format!("{},{}{}", &input[..input.len() - 1], extra, "}");
            assert!(decode::<Request>(&invalid).is_err());
        }
    }
}
