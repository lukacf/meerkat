//! Local process handoff. Only Meta's claim can start a team. A private
//! local connection lets the same operator control that exact process.
//! There is no pid file, client-supplied launch command or second calendar.
mod browser;
mod running;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use super::operator;
use super::{ContentDigest, Result};
pub(super) use browser::BrowserControl;
use browser::{BrowserRequest, Event, ListenerMode, StopReply};
pub(super) use running::run_browser;
#[cfg(unix)]
use std::{
    fs,
    io::Write,
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt},
        process::CommandExt,
    },
    path::PathBuf,
    process::{Command, Stdio},
};
use std::{io, path::Path, time::Duration};
#[cfg(unix)]
use tokio::{
    io::AsyncWriteExt,
    net::{UnixListener, UnixStream},
    time::sleep,
};
#[cfg(unix)]
type ServerStream = UnixStream;
use tokio::{
    io::AsyncReadExt,
    sync::{Notify, OnceCell},
    time::timeout,
};
use uuid::Uuid;
#[cfg(windows)]
use windows::{Endpoint, ServerStream};

const SHORT: Duration = Duration::from_secs(3);
pub(super) const DRAIN: Duration = Duration::from_secs(15 * 60);
#[cfg(unix)]
const READY: &str = "Background team ready.";

// Unix socket filenames are short even when the deployment path isn't.
// Use a private directory, verify ownership on both ends and never follow
// a pre-existing link. A stale socket cannot attest that a team is running.
#[cfg(unix)]
fn directory(state: &Path, team: &ContentDigest, create: bool) -> Result<Option<PathBuf>> {
    let root = state.canonicalize()?;
    let meta = root.metadata()?;
    if !meta.is_dir() || meta.uid() != nix::unistd::Uid::effective().as_raw() {
        return Err("Expected the team state directory".into());
    }
    let key = ContentDigest::of_bytes(&serde_json::to_vec(&(root, team))?);
    let dir = Path::new("/tmp").join(format!("meerkat-{}", &key.as_str()[..48]));
    if create
        && let Err(e) = fs::DirBuilder::new().mode(0o700).create(&dir)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    let owner = match dir.symlink_metadata() {
        Ok(m) => m,
        Err(e) if !create && e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if !owner.is_dir() || owner.uid() != meta.uid() || owner.mode() & 0o077 != 0 {
        return Err("Expected a private local control directory owned by the state owner".into());
    }
    Ok(Some(dir))
}

#[cfg(unix)]
fn verify_peer(stream: &UnixStream) -> io::Result<()> {
    if stream.peer_cred()?.uid() != nix::unistd::Uid::effective().as_raw() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

#[cfg(unix)]
struct Endpoint {
    listener: UnixListener,
    path: PathBuf,
    _guard: fs::File,
}

#[cfg(unix)]
impl Drop for Endpoint {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_dir(self.path.parent().unwrap());
    }
}

#[cfg(unix)]
impl Endpoint {
    fn bind(state: &Path, team: &ContentDigest) -> Result<Self> {
        let dir = directory(state, team, true)?.ok_or("Missing control directory")?;
        let guard = fs::File::open(&dir)?;
        guard
            .try_lock()
            .map_err(|_| "Another background handoff is active")?;
        let path = dir.join("host");
        if let Ok(file) = path.symlink_metadata() {
            if !file.file_type().is_socket() {
                return Err("Expected a local control socket".into());
            }
            fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        Ok(Self {
            listener,
            path,
            _guard: guard,
        })
    }

    async fn accept(&self) -> io::Result<ServerStream> {
        Ok(self.listener.accept().await?.0)
    }
}

pub(super) struct Control {
    endpoint: Endpoint,
    // The launch ID identifies this handoff. The instance ID is generated
    // afresh by the child even if the invocation is later repeated.
    launch: Uuid,
    instance: Uuid,
    generation: Uuid,
    confirmation: OnceCell<(ServerStream, StopReply)>,
    browser_shutdown: Notify,
}

impl Control {
    pub(super) fn bind(
        state: &Path,
        team: &ContentDigest,
        launch: Uuid,
        generation: Uuid,
    ) -> Result<Self> {
        Ok(Self {
            endpoint: Endpoint::bind(state, team)?,
            launch,
            instance: Uuid::new_v4(),
            generation,
            confirmation: OnceCell::new(),
            browser_shutdown: Notify::new(),
        })
    }

    async fn request(&self, stream: &mut ServerStream, mode: ListenerMode) -> io::Result<Event> {
        #[cfg(unix)]
        verify_peer(stream)?;
        let mut buf = [0; 16];
        stream.read_exact(&mut buf).await?;
        let requested = Uuid::from_bytes(buf);
        if requested == browser::PREFIX {
            return self.browser_request(stream, mode).await;
        }
        // Only the Unix terminal uses bare UUIDs. Windows requires the
        // browser prefix and its bounded envelope, even for this instance.
        #[cfg(unix)]
        {
            if requested.is_nil() {
                stream.write_all(self.launch.as_bytes()).await?;
                stream.write_all(self.instance.as_bytes()).await?;
                stream.write_all(self.generation.as_bytes()).await?;
                stream
                    .write_u8(u8::from(mode == ListenerMode::Draining))
                    .await?;
            }
            if requested == self.instance && mode != ListenerMode::Draining {
                return Ok(Event::Stop(StopReply::Terminal));
            }
        }
        Ok(Event::Handled)
    }

    async fn receive(&self, mode: ListenerMode) -> Result<Option<BrowserRequest>> {
        loop {
            let mut stream = self.endpoint.accept().await?;
            // A bad or disconnected client cannot bring down the team.
            match timeout(SHORT, self.request(&mut stream, mode)).await {
                Ok(Ok(Event::Dispatch(command))) => {
                    return Ok(Some(BrowserRequest { command, stream }));
                }
                Ok(Ok(Event::Stop(reply))) => {
                    self.confirmation
                        .set((stream, reply))
                        .map_err(|_| "Duplicate stop")?;
                    return Ok(None);
                }
                Ok(Ok(Event::Handled)) | Ok(Err(_)) | Err(_) => {}
            }
        }
    }

    // The runtime owner dispatches commands serially. A stop uses the
    // existing drain and only gets its confirmation after Meta exits.
    async fn next(&self) -> Result<Option<BrowserRequest>> {
        self.receive(ListenerMode::Browser).await
    }

    pub(super) async fn wait(&self, draining: bool) -> Result<()> {
        let mode = if draining {
            ListenerMode::Draining
        } else {
            ListenerMode::Service
        };
        self.receive(mode).await?;
        Ok(())
    }

    pub(super) async fn finish(mut self) {
        // Called after the original owner released Meta and the calendar.
        // A disconnected client must not reverse the stop.
        let reply = self.confirmation.take();
        let instance = self.instance;
        drop(self);
        if let Some((mut stream, kind)) = reply {
            let _ = timeout(SHORT, kind.send(&mut stream, instance)).await;
        }
    }
}

#[cfg(unix)]
struct Host {
    launch: Uuid,
    instance: Uuid,
    generation: Uuid,
    draining: bool,
}

#[cfg(unix)]
enum Observation {
    Absent,
    Active,
    Stopped,
}

struct Team<'a> {
    state: &'a Path,
    digest: &'a ContentDigest,
}

#[cfg(unix)]
impl Team<'_> {
    async fn connect(&self) -> Result<Option<UnixStream>> {
        let Some(dir) = directory(self.state, self.digest, false)? else {
            return Ok(None);
        };
        match UnixStream::connect(dir.join("host")).await {
            Ok(stream) => {
                verify_peer(&stream)?;
                Ok(Some(stream))
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }

    async fn status(&self) -> Result<Option<Host>> {
        timeout(SHORT, async {
            let Some(mut stream) = self.connect().await? else {
                return Ok(None);
            };
            stream.write_all(Uuid::nil().as_bytes()).await?;
            let mut launch = [0; 16];
            let mut instance = [0; 16];
            stream.read_exact(&mut launch).await?;
            stream.read_exact(&mut instance).await?;
            let mut generation = [0; 16];
            stream.read_exact(&mut generation).await?;
            Ok(Some(Host {
                launch: Uuid::from_bytes(launch),
                instance: Uuid::from_bytes(instance),
                generation: Uuid::from_bytes(generation),
                draining: stream.read_u8().await? != 0,
            }))
        })
        .await
        .map_err(|_| "Background host is starting, stopping or unavailable. Check again.")?
    }

    async fn inspect(&self, stop: bool) -> Result<Observation> {
        let Some(Host {
            instance,
            generation,
            draining,
            ..
        }) = self.status().await?
        else {
            return Ok(Observation::Absent);
        };
        if draining {
            println!(
                "Background team stopping. Waiting for scheduled work. Check again before reopening."
            );
            return Ok(Observation::Active);
        }
        println!(
            "{READY} Team {} in {:?}. Meta generation {generation}.",
            self.digest, self.state
        );
        if !stop {
            return Ok(Observation::Active);
        }
        let challenge = serde_json::to_vec(&(instance, self.digest, self.state, Uuid::new_v4()))?;
        let expected = format!("stop {}", ContentDigest::of_bytes(&challenge));
        print!(
            "Type {expected} to stop the background team, or press Enter to leave it running > "
        );
        if !operator::confirmed(&mut io::stdin().lock(), &expected)? {
            println!("No stop requested.");
            return Ok(Observation::Active);
        }
        let mut stream = timeout(SHORT, self.connect())
            .await??
            .ok_or("The background host changed")?;
        stream.write_all(instance.as_bytes()).await?;
        println!("Waiting for the background team to finish its work.");
        let mut reply = [0; 7];
        timeout(
            DRAIN + Duration::from_secs(60),
            stream.read_exact(&mut reply),
        )
        .await
        .map_err(|_| "Stop timed out. Check the background host before reopening.")?
        .map_err(|_| "Stop unconfirmed. Recheck background status.")?;
        if &reply != b"stopped" {
            return Err("Stop unconfirmed".into());
        }
        println!("Background team stopped.");
        Ok(Observation::Stopped)
    }
}

#[cfg(unix)]
pub(super) async fn reopen(state: &Path, digest: &ContentDigest) -> Result<bool> {
    Ok(!matches!(
        Team { state, digest }.inspect(true).await?,
        Observation::Active
    ))
}

#[cfg(unix)]
#[derive(clap::Args)]
pub(super) struct Inspect {
    state: PathBuf,
    team_sha256: String,
    /// Offer to stop this background team and wait for dispatched work.
    #[arg(long)]
    stop: bool,
}

#[cfg(unix)]
impl Inspect {
    pub(super) async fn run(self) -> Result<()> {
        let digest = ContentDigest::parse(self.team_sha256)?;
        let team = Team {
            state: &self.state,
            digest: &digest,
        };
        if matches!(team.inspect(self.stop).await?, Observation::Absent) {
            println!("No background team.");
        }
        Ok(())
    }
}

#[cfg(unix)]
pub(super) struct Launch {
    pub state: PathBuf,
    pub team: ContentDigest,
    pub profile: Vec<u8>,
}

#[cfg(unix)]
impl Launch {
    // The default state directory is per team. If an operator deliberately
    // shares a root across destinations, reject a collision before closing
    // the active operator. Only the child can acquire the actual ownership.
    pub(super) fn check_slot(&self) -> Result<()> {
        if let Some(dir) = directory(&self.state, &self.team, false)? {
            let guard = fs::File::open(dir)?;
            guard.try_lock().map_err(|_| "This team already has a background host under this state directory. Check its generation before stopping it.")?;
        }
        Ok(())
    }

    pub(super) async fn start(self) -> Result<()> {
        let id = Uuid::new_v4();
        let team = Team {
            state: &self.state,
            digest: &self.team,
        };
        let mut file = tempfile::NamedTempFile::new_in(&self.state)?;
        file.write_all(&self.profile)?;
        file.as_file().sync_all()?;
        let digest = ContentDigest::of_bytes(&self.profile);
        // Keep the child out of Forge's foreground group and off its pipes.
        // It reads the pinned private profile once. No shell or saved argv.
        let mut child = Command::new(std::env::current_exe()?)
            .arg("serve")
            .arg(file.path())
            .arg(digest.as_str())
            .arg("--background-id")
            .arg(id.to_string())
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let ready = async {
            loop {
                if let Some(exit) = child.try_wait()? {
                    return Err(format!("Background startup failed ({exit}). Reopen the team and check the inputs and /schedules.").into());
                }
                if let Ok(Some(host)) = team.status().await
                    && host.launch == id
                    && !host.draining
                {
                    println!(
                        "{READY} You can close Forge. Reopen this same team to check results or stop it."
                    );
                    return Ok(());
                }
                sleep(Duration::from_millis(100)).await;
            }
        };
        timeout(Duration::from_secs(100), ready)
            .await
            .map_err(|_| "Background startup unconfirmed. Check status before retrying.")?
    }
}
