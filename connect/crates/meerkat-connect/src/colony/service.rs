//! Host-only handoff to a process supervisor. The profile identifies a
//! deployment. Meta still owns selection and execution, Core the calendar.
use super::{ContentDigest, Mode, Options, Result, TeamSelection, daily, draft, operator, reload};
use meerkat_mobkit::UnifiedRuntime;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, BufRead, Read},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const LIMIT: u64 = 1024 * 1024;

#[derive(clap::Args)]
pub(super) struct Serve {
    /// Private profile saved with /service in the trusted terminal.
    profile: PathBuf,
    /// Exact SHA-256 printed after saving the profile.
    sha256: String,
    #[cfg(unix)]
    #[arg(long, hide = true)]
    background_id: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    path: PathBuf,
    sha256: ContentDigest,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    version: u8,
    project: String,
    selection: TeamSelection,
    working_directory: PathBuf,
    state: PathBuf,
    team: File,
    destination: Option<File>,
    additions: Vec<File>,
    model_config: Option<File>,
}

fn canonical(path: &Path) -> Result<PathBuf> {
    let canonical = path.canonicalize()?;
    if canonical
        .to_str()
        .is_none_or(|s| s.chars().any(char::is_control))
    {
        return Err("Expected a UTF-8 path without control characters".into());
    }
    Ok(canonical)
}

impl File {
    fn reviewed(path: &Path, sha256: ContentDigest) -> Result<Self> {
        let file = Self {
            path: canonical(path)?,
            sha256,
        };
        file.check()?;
        Ok(file)
    }
    fn check(&self) -> Result<()> {
        if canonical(&self.path)? != self.path
            || !self.path.is_file()
            || ContentDigest::of_bytes(&fs::read(&self.path)?) != self.sha256
        {
            return Err("A reviewed service input changed".into());
        }
        Ok(())
    }
}

impl Profile {
    pub(super) fn capture(inputs: &reload::Inputs<'_>) -> Result<Self> {
        let o = inputs.options;
        let pinned =
            |path: &Path, bytes: &[u8]| File::reviewed(path, ContentDigest::of_bytes(bytes));
        let profile = Self {
            version: 1,
            project: o.project.clone(),
            selection: inputs.selection.clone(),
            working_directory: canonical(Path::new("."))?,
            state: canonical(o.state_dir.as_deref().ok_or("missing state")?)?,
            team: pinned(&o.team, inputs.team)?,
            destination: o
                .destination
                .as_deref()
                .zip(inputs.destination)
                .map(|(p, b)| pinned(p, b))
                .transpose()?,
            additions: o
                .add_reads
                .iter()
                .zip(inputs.additions)
                .map(|(p, b)| pinned(p, b))
                .collect::<Result<_>>()?,
            model_config: o
                .meerkat_config
                .as_deref()
                .zip(o.config_pin.as_ref())
                .map(|(path, pin)| File::reviewed(path, pin.clone()))
                .transpose()?,
        };
        if profile.model_config.is_some() != o.meerkat_config.is_some() || !inputs.files_unchanged()
        {
            return Err("The deployment changed".into());
        }
        Ok(profile)
    }

    fn validate(&self) -> Result<()> {
        if canonical(Path::new("."))? != self.working_directory {
            return Err("Start the service in the reviewed working directory".into());
        }
        if self.version != 1
            || self.selection.active != self.team.sha256
            || !self.state.is_dir()
            || canonical(&self.state)? != self.state
        {
            return Err("Invalid service deployment".into());
        }
        for file in std::iter::once(&self.team)
            .chain(&self.destination)
            .chain(&self.additions)
            .chain(&self.model_config)
        {
            file.check()?;
        }
        Ok(())
    }

    #[cfg(unix)]
    pub(super) fn background(
        &self,
        input: &mut impl BufRead,
    ) -> Result<Option<super::background::Launch>> {
        let profile = serde_json::to_vec_pretty(self)?;
        if profile.len() as u64 > LIMIT {
            return Err("Service profile too large".into());
        }
        let review =
            serde_json::to_vec(&(uuid::Uuid::new_v4(), ContentDigest::of_bytes(&profile)))?;
        let expected = format!("background {}", ContentDigest::of_bytes(&review));
        println!(
            "Run this team on this computer after closing Forge. Current Core schedules may incur charges. No automatic restart, sign-in or build approval. Stopping allows up to 15 minutes for scheduled work, after which you may need to check interrupted runs."
        );
        println!("{}", std::str::from_utf8(&profile)?);
        println!("Reopen this same team to stop it or check its results.");
        print!(
            "Type {expected} to close this operator and run the team, or press Enter to cancel > "
        );
        if !operator::confirmed(input, &expected)? {
            println!("Cancelled. No background handoff.");
            return Ok(None);
        }
        self.validate()?;
        let launch = super::background::Launch {
            state: self.state.clone(),
            team: self.team.sha256.clone(),
            profile,
        };
        launch.check_slot()?;
        Ok(Some(launch))
    }

    pub(super) fn save(&self, path: &Path, input: &mut impl BufRead) -> Result<()> {
        let parent = canonical(
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )?;
        let path = parent.join(path.file_name().ok_or("Choose a new file")?);
        let display = path
            .to_str()
            .filter(|s| !s.chars().any(char::is_control))
            .ok_or("Invalid profile path")?;
        if path.try_exists()? {
            return Err("Choose a new profile file".into());
        }
        let bytes = serde_json::to_vec_pretty(self)?;
        if bytes.len() as u64 > LIMIT {
            return Err("Service profile too large".into());
        }
        let digest = ContentDigest::of_bytes(&bytes);
        let challenge = serde_json::to_string(
            &serde_json::json!({"review":uuid::Uuid::new_v4(),"path":display,"sha256":digest}),
        )?;
        let expected = format!("service {}", ContentDigest::of_bytes(challenge.as_bytes()));
        println!(
            "Private profile for {display:?}. This saves paths and file digests. It starts no process."
        );
        println!("{}", std::str::from_utf8(&bytes)?);
        println!(
            "Serving resumes this generation and its current Core schedules, including later changes made by the operator. Runs may incur charges. No sign-in prompts, command channel or build approval."
        );
        print!("Type {expected} to save, or press Enter to cancel > ");
        if !operator::confirmed(input, &expected)? {
            println!("Cancelled. No profile saved.");
            return Ok(());
        }
        self.validate()?;
        draft::save_private(&path, &bytes)?;
        #[cfg(unix)]
        fs::File::open(parent)?.sync_all()?;
        println!("Saved private profile. Stop this host with /quit before starting the service.");
        let executable = std::env::current_exe()?;
        let executable = executable
            .to_str()
            .filter(|s| !s.chars().any(char::is_control))
            .ok_or("Cannot display the current executable path")?;
        println!(
            "'{}' serve '{}' {digest}",
            executable.replace('\'', "'\\''"),
            display.replace('\'', "'\\''")
        );
        Ok(())
    }
}

impl Serve {
    fn read(&self) -> Result<Profile> {
        let digest = ContentDigest::parse(self.sha256.clone())?;
        let meta = self.profile.symlink_metadata()?;
        if !meta.is_file() || meta.len() > LIMIT {
            return Err("Expected a regular service profile up to 1 MiB".into());
        }
        let mut bytes = Vec::new();
        fs::File::open(&self.profile)?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT || ContentDigest::of_bytes(&bytes) != digest {
            return Err("Service profile differs from its reviewed SHA-256".into());
        }
        let profile: Profile = serde_json::from_slice(&bytes)?;
        if serde_json::to_vec_pretty(&profile)? != bytes {
            return Err("Expected the original service profile".into());
        }
        profile.validate()?;
        Ok(profile)
    }

    pub(super) async fn run(self) -> Result<()> {
        let p = self.read()?;
        #[cfg(unix)]
        let control = self
            .background_id
            .map(|id| -> Result<_> {
                super::background::Control::bind(
                    &p.state,
                    &p.team.sha256,
                    uuid::Uuid::parse_str(&id)?,
                    p.selection.generation,
                )
            })
            .transpose()?;
        #[cfg(unix)]
        let mode = Mode::Service(control.as_ref());
        #[cfg(not(unix))]
        let mode = Mode::Service(std::marker::PhantomData);
        let mut options = Options {
            project: p.project,
            team: p.team.path,
            approved_sha256: p.team.sha256.to_string(),
            state_dir: Some(p.state),
            destination: p.destination.as_ref().map(|f| f.path.clone()),
            destination_sha256: p.destination.map(|f| f.sha256.to_string()),
            add_reads: p.additions.iter().map(|f| f.path.clone()).collect(),
            add_reads_sha256: p.additions.iter().map(|f| f.sha256.to_string()).collect(),
            meerkat_config: p.model_config.as_ref().map(|f| f.path.clone()),
            config_pin: None,
            startup: Default::default(),
            interactive: false,
            check: false,
            draft_startup: None,
            draft_read: None,
            daily_draft: Default::default(),
            playtest_runner: None,
            finder: None,
            apply_reads_at: None,
        };
        let config = super::load_config(&mut options)?;
        if options.config_pin != p.model_config.map(|f| f.sha256) {
            return Err("Model configuration changed".into());
        }
        if Box::pin(super::run_team(&options, &config, Some(&p.selection), mode))
            .await?
            .is_some()
        {
            return Err("Unexpected change in unattended service".into());
        }
        #[cfg(unix)]
        if let Some(control) = control {
            control.finish().await;
        }
        Ok(())
    }
}

type ShutdownRequest = std::pin::Pin<Box<dyn Future<Output = Result<()>> + Send>>;

/// Register before starting the host. An OS request follows the same drain
/// path as an explicit stop. The browser control channel remains available
/// for detached processes, which need not receive console events.
pub(super) fn shutdown_request() -> io::Result<ShutdownRequest> {
    #[cfg(unix)]
    let (mut interrupt, mut terminate) = {
        use tokio::signal::unix::{SignalKind, signal};
        (
            signal(SignalKind::interrupt())?,
            signal(SignalKind::terminate())?,
        )
    };
    #[cfg(windows)]
    let (mut interrupt, mut ctrl_break, mut close, mut logoff, mut shutdown) = {
        use tokio::signal::windows;
        (
            windows::ctrl_c()?,
            windows::ctrl_break()?,
            windows::ctrl_close()?,
            windows::ctrl_logoff()?,
            windows::ctrl_shutdown()?,
        )
    };
    Ok(Box::pin(async move {
        #[cfg(unix)]
        let received = tokio::select! {
            event = interrupt.recv() => event,
            event = terminate.recv() => event,
        };
        #[cfg(windows)]
        let received = tokio::select! {
            event = interrupt.recv() => event,
            event = ctrl_break.recv() => event,
            event = close.recv() => event,
            event = logoff.recv() => event,
            event = shutdown.recv() => event,
        };
        #[cfg(not(any(unix, windows)))]
        let received = Some(tokio::signal::ctrl_c().await?);
        received.ok_or_else(|| "Termination listener stopped".into())
    }))
}

/// Register stop listeners before Core can dispatch an occurrence.
pub(super) struct Startup {
    calendar: meerkat::ScheduleService,
    stop_request: ShutdownRequest,
}

impl Startup {
    pub(super) async fn prepare(generation: &Path, review: &operator::Review) -> Result<Self> {
        Ok(Self {
            calendar: daily::calendar(generation, Some(review)).await?,
            stop_request: shutdown_request()?,
        })
    }

    pub(super) async fn run(
        self,
        runtime: &Arc<UnifiedRuntime>,
        review: Arc<operator::Review>,
        #[cfg(unix)] control: Option<&super::background::Control>,
    ) -> Result<Option<reload::Change>> {
        let mut actor = runtime.mob_handle().actor_task_watch();
        let mut stop_request = self.stop_request;
        // A stop received during bootstrap must not start a new worker.
        tokio::select! {
            biased;
            result = &mut stop_request => { result?; return Ok(None); }
            () = std::future::ready(()) => {}
        }
        let scheduler = daily::Daily::start(runtime, review, self.calendar)?;
        eprintln!(
            "Service ready. Core owns the calendar. Stop the service before reopening the operator."
        );
        let local_stop = async {
            #[cfg(unix)]
            if let Some(control) = control {
                return control.wait(false).await;
            }
            std::future::pending::<Result<()>>().await
        };
        tokio::pin!(local_stop);
        let mut health = tokio::time::interval(Duration::from_secs(2));
        // On failure dropping Core's handle stops its worker. Do not wait
        // indefinitely for status from an actor that can no longer answer.
        // wait() is bounded. Pending means the actor is still working.
        let ended =
            async { while matches!(actor.wait().await, meerkat_mob::MobActorTaskWait::Pending) {} };
        tokio::pin!(ended);
        let lost = "Team actor stopped unexpectedly. Check /schedules after restart.";
        loop {
            tokio::select! {
                _ = &mut ended => return Err(lost.into()),
                result = &mut stop_request => { result?; break; },
                result = &mut local_stop => { result?; break; },
                _ = health.tick() => {
                    if !scheduler.running() || !runtime.speaks_for_composition() {
                        return Err("Service lost its scheduler or composition authority. Check /schedules after restart.".into());
                    }
                }
            }
        }
        eprintln!("Stopping service. Finishing any scheduled work.");
        // A detached host has no terminal from which to interrupt an
        // indefinitely uncertain admission. Keep status available and
        // report uncertainty instead of inventing a terminal Core result.
        let drain = async {
            #[cfg(unix)]
            if let Some(control) = control {
                tokio::select! {
                    result = control.wait(true) => return result,
                    result = tokio::time::timeout(super::background::DRAIN, scheduler.shutdown()) => {
                        return result.map_err(|_| "Scheduled work still pending. Check /schedules after restart.")?;
                    }
                }
            }
            scheduler.shutdown().await
        };
        tokio::select! {
            _ = &mut ended => return Err(lost.into()),
            result = drain => result?,
        }
        Ok(None)
    }
}
