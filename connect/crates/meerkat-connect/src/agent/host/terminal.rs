//! A blocking terminal read must not prevent shutdown on Ctrl-C. A single
//! reader serves requests and never forwards terminal input to an agent.
use super::Result;
use std::io::{self, BufRead, Read, Write};
use tokio::sync::{oneshot, watch};

type Reply = oneshot::Sender<io::Result<String>>;
pub(super) struct Terminal {
    requests: std::sync::mpsc::Sender<Reply>,
    stop: watch::Receiver<bool>,
}

fn read(input: &mut impl BufRead) -> io::Result<String> {
    const LIMIT: u64 = 64 * 1024;
    let mut line = String::new();
    input.take(LIMIT + 1).read_line(&mut line)?;
    if line.len() as u64 > LIMIT || !line.ends_with('\n') {
        return Err(io::Error::other("Incomplete or oversized terminal input"));
    }
    line.pop();
    if line.ends_with('\r') {
        line.pop();
    }
    Ok(line)
}

impl Terminal {
    pub(super) fn new() -> Self {
        let (requests, receiver) = std::sync::mpsc::channel::<Reply>();
        std::thread::spawn(move || {
            let mut stdin = io::stdin().lock();
            for request in receiver {
                let line = read(&mut stdin);
                let failed = line.is_err();
                if request.send(line).is_err() || failed {
                    break;
                }
            }
        });
        let (stop_tx, stop) = watch::channel(false);
        tokio::spawn(async move {
            let _ = tokio::signal::ctrl_c().await;
            stop_tx.send_replace(true);
        });
        Self { requests, stop }
    }
    pub(super) async fn interrupted(&self) {
        let mut signal = self.stop.clone();
        let _ = signal.wait_for(|stop| *stop).await;
    }
    pub(super) async fn ask(&self, label: &str) -> Result<String> {
        eprint!("{label} > ");
        io::stderr().flush()?;
        let (sender, reply) = oneshot::channel();
        self.requests.send(sender).map_err(|_| "Terminal closed")?;
        tokio::select! {
            biased;
            _=self.interrupted()=>Err("Terminal interrupted".into()),
            line=reply=>Ok(line??),
        }
    }
    pub(super) async fn confirm(&self, expected: &str) -> Result<()> {
        if self.ask(&format!("Type {expected}")).await? != expected {
            return Err("Cancelled".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn confirmation_must_be_a_complete_line() {
        assert!(read(&mut "launch slack".as_bytes()).is_err());
        assert!(read(&mut format!("{}\n", "a".repeat(65536)).as_bytes()).is_err());
        assert_eq!(
            read(&mut " launch slack \r\n".as_bytes()).unwrap(),
            " launch slack "
        );
    }
}
