//! One request per private connection. Only this client handles Forge's
//! stdin. The running host has no terminal and dispatches the original
//! command bytes to its own typed handlers.
use super::{ContentDigest, Control, DRAIN, Result, SHORT, ServerStream, Team};
use crate::unique_json::UniqueJson;
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};
use std::{
    io::{self, Read},
    path::PathBuf,
    time::Duration,
};
#[cfg(any(unix, test))]
use tokio::io::AsyncReadExt;
use tokio::{io::AsyncWriteExt, time::timeout};
use uuid::Uuid;

// Cannot collide with the legacy status (nil) or stop (v4 instance).
pub(super) const PREFIX: Uuid = Uuid::from_bytes([0xff; 16]);
const INPUT: u64 = 1 << 20;
const OUTPUT: u64 = 4 << 20;
const COMMAND: Duration = Duration::from_secs(300);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ListenerMode {
    Service,
    Browser,
    Draining,
}

pub(super) enum Event {
    Handled,
    Stop(StopReply),
    Dispatch(Box<RawValue>),
}

pub(super) enum StopReply {
    #[cfg(unix)]
    Terminal,
    Browser,
}

#[cfg(windows)]
use super::windows::write_reply;

#[cfg(unix)]
async fn write_reply(stream: &mut ServerStream, bytes: &[u8]) -> io::Result<()> {
    stream.write_all(bytes).await
}

impl StopReply {
    pub(super) async fn send(self, stream: &mut ServerStream, instance: Uuid) -> io::Result<()> {
        match self {
            #[cfg(unix)]
            Self::Terminal => stream.write_all(b"stopped").await,
            Self::Browser => {
                let reply = json!({"status":"stopped","instance":instance}).to_string();
                write_reply(stream, reply.as_bytes()).await
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    instance: Option<Uuid>,
    command: Box<RawValue>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Status {},
    Stop {},
    #[serde(other)]
    Dispatch,
}

fn parse(bytes: &[u8]) -> io::Result<(Envelope, Action)> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "Invalid browser request");
    if bytes.len() as u64 > INPUT {
        return Err(invalid());
    }
    serde_json::from_slice::<UniqueJson>(bytes).map_err(|_| invalid())?;
    let request: Envelope = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let action: Action = serde_json::from_str(request.command.get()).map_err(|_| invalid())?;
    if !matches!(action, Action::Status {}) && request.instance.is_none() {
        return Err(invalid());
    }
    Ok((request, action))
}

pub(super) struct BrowserRequest {
    pub(super) command: Box<RawValue>,
    pub(super) stream: ServerStream,
}

impl BrowserRequest {
    async fn reply(mut self, response: Value) {
        // Disconnecting from Forge must never undo a host decision or
        // turn a reply error into a reason to terminate the colony.
        if let Ok(bytes) = serde_json::to_vec(&response)
            && bytes.len() as u64 <= OUTPUT
        {
            let _ = timeout(SHORT, write_reply(&mut self.stream, &bytes)).await;
        }
    }
}

impl Control {
    // One read-only listener spans Console closure, Core drain and Meta
    // shutdown. Do not drop a half-read status request between phases, or
    // cancel the owner's teardown if the observer fails.
    pub(crate) async fn observe_browser_shutdown<T>(
        &self,
        session: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        let observer = async {
            self.browser_shutdown.notified().await;
            self.wait(true).await
        };
        tokio::pin!(session);
        tokio::select! {
            biased;
            result = &mut session => result,
            status = observer => {
                let result = session.await;
                status?;
                result
            }
        }
    }

    pub(super) async fn serve_browser(
        &self,
        shutdown: impl Future<Output = Result<()>>,
        mut dispatch: impl AsyncFnMut(&str) -> Value,
    ) -> Result<()> {
        tokio::pin!(shutdown);
        let mut next = Box::pin(self.next());
        loop {
            let request = tokio::select! {
                biased;
                signal = &mut shutdown => return signal,
                request = next => request?,
            };
            let Some(request) = request else {
                return Ok(());
            };
            let handle = async {
                let reply = dispatch(request.command.get()).await;
                request.reply(reply).await;
            };
            tokio::pin!(handle);
            // Keep status and stop available during a login. A second approval
            // cannot queue behind an operation that might change its meaning.
            // Retain the accept/read future across replies, including partial reads.
            next = Box::pin(self.next());
            loop {
                let received = tokio::select! {
                    biased;
                    () = &mut handle => break,
                    signal = &mut shutdown => signal.map(|()| None),
                    other = &mut next => other,
                };
                let other = match received {
                    Ok(Some(other)) => other,
                    ending => {
                        // Never cancel an admitted grant or publication halfway
                        // through a decision. A new hold must be returned to
                        // the operator so it can be withdrawn before shutdown.
                        drop(next);
                        self.browser_shutdown.notify_one();
                        handle.await;
                        return ending.map(|_| ());
                    }
                };
                other.reply(json!({"error":"A colony operation is in progress. Check its result before trying again."})).await;
                next = Box::pin(self.next());
            }
        }
    }

    pub(super) async fn browser_request(
        &self,
        stream: &mut ServerStream,
        mode: ListenerMode,
    ) -> io::Result<Event> {
        #[cfg(unix)]
        let bytes = {
            let mut bytes = Vec::new();
            stream.take(INPUT + 1).read_to_end(&mut bytes).await?;
            bytes
        };
        #[cfg(windows)]
        let bytes = super::windows::read_frame(stream, INPUT).await?;
        let (request, action) = parse(&bytes)?;
        if request.instance.is_some_and(|id| id != self.instance) {
            return Ok(Event::Handled);
        }
        match action {
            Action::Status {} => {
                let status = match mode {
                    ListenerMode::Service => json!({"status":"unavailable"}),
                    ListenerMode::Browser | ListenerMode::Draining => json!({
                        "status": if mode == ListenerMode::Draining {"stopping"} else {"running"},
                        "launch": self.launch,
                        "instance": self.instance,
                        "generation": self.generation,
                    }),
                };
                write_reply(stream, &serde_json::to_vec(&status)?).await?;
                Ok(Event::Handled)
            }
            _ if mode != ListenerMode::Browser => Ok(Event::Handled),
            Action::Stop {} => Ok(Event::Stop(StopReply::Browser)),
            Action::Dispatch => Ok(Event::Dispatch(request.command)),
        }
    }
}

#[derive(clap::Args)]
pub(crate) struct BrowserControl {
    #[arg(long)]
    state_dir: PathBuf,
    #[arg(long)]
    approved_sha256: String,
}

impl BrowserControl {
    pub(crate) async fn run(self) -> Result<()> {
        let mut bytes = Vec::new();
        io::stdin().lock().take(INPUT + 1).read_to_end(&mut bytes)?;
        let response = self.exchange(&bytes).await?;
        println!("{}", serde_json::to_string(&response)?);
        Ok(())
    }

    async fn exchange(&self, bytes: &[u8]) -> Result<Value> {
        let (request, action) = parse(bytes)?;
        let digest = ContentDigest::parse(&self.approved_sha256)?;
        let team = Team {
            state: &self.state_dir,
            digest: &digest,
        };
        #[cfg(windows)]
        let stream = timeout(SHORT, team.connect()).await??;
        #[cfg(unix)]
        let stream = if team.state.try_exists()? {
            timeout(SHORT, team.connect()).await??
        } else {
            None
        };
        let Some(mut stream) = stream else {
            if matches!(action, Action::Status {}) && request.instance.is_none() {
                return Ok(json!({"status":"absent"}));
            }
            return Err("The reviewed host is no longer available".into());
        };
        timeout(SHORT, async {
            stream.write_all(PREFIX.as_bytes()).await?;
            // A named pipe cannot half-close. The Windows host reads exactly
            // one bounded frame and keeps this same connection for the reply.
            #[cfg(windows)]
            stream.write_u32(bytes.len() as u32).await?;
            stream.write_all(bytes).await?;
            #[cfg(unix)]
            stream.shutdown().await?;
            Ok::<_, io::Error>(())
        })
        .await??;
        let deadline = match action {
            Action::Status {} => SHORT,
            // One admitted decision and the calendar can use their whole
            // windows before Meta starts shutdown. This bounds only the client.
            Action::Stop {} => {
                COMMAND
                    + DRAIN
                    + meerkat_mobkit::gateway_composition::GATEWAY_RUNTIME_SHUTDOWN_TIMEOUT
                    + Duration::from_secs(60)
            }
            Action::Dispatch => COMMAND,
        };
        #[cfg(unix)]
        let receive = async {
            let mut reply = Vec::new();
            stream.take(OUTPUT + 1).read_to_end(&mut reply).await?;
            Ok::<_, io::Error>(reply)
        };
        #[cfg(windows)]
        let receive = super::windows::read_frame(&mut stream, OUTPUT);
        let reply = timeout(deadline, receive)
            .await
            .map_err(|_| "Colony response timed out. Recheck status before retrying.")??;
        if reply.len() as u64 > OUTPUT {
            return Err("Colony response exceeded the limit".into());
        }
        let response: Value =
            serde_json::from_slice(&reply).map_err(|_| "No confirmed response from this colony")?;
        if matches!(action, Action::Stop {})
            && response != json!({"status":"stopped","instance":request.instance})
        {
            return Err("Stop unconfirmed. Recheck the running team.".into());
        }
        Ok(response)
    }
}

#[cfg(test)]
#[path = "browser_tests.rs"]
mod tests;
