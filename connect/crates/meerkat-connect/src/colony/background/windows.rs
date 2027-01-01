//! Transport for browser commands. The pipe owns the local name and peer
//! checks. The host still owns dispatch, instance checks and stop receipts.
use super::{ContentDigest, Result, Team};
use forge_windows::pipe::{Address, Listener};
use std::{io, path::Path, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::{NamedPipeClient, NamedPipeServer},
    sync::Mutex,
    time::sleep,
};

pub(super) type ServerStream = NamedPipeServer;

pub(super) struct Endpoint(Mutex<Listener>);

impl Endpoint {
    pub(super) fn bind(state: &Path, digest: &ContentDigest) -> Result<Self> {
        let address =
            Address::lookup(state, digest.as_str())?.ok_or("Missing local colony state")?;
        Ok(Self(Mutex::new(address.bind()?)))
    }

    pub(super) async fn accept(&self) -> io::Result<ServerStream> {
        // Cancellation leaves the pending instance with the listener for the
        // shutdown observer. Only accepting is serialized, never dispatch.
        self.0.lock().await.accept().await
    }
}

impl Team<'_> {
    pub(super) async fn connect(&self) -> Result<Option<NamedPipeClient>> {
        let Some(address) = Address::lookup(self.state, self.digest.as_str())? else {
            return Ok(None);
        };
        // Team and browser callers bound this entire operation with SHORT.
        // Retry only before acquiring a connection, never replay a command.
        loop {
            match address.connect() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    sleep(Duration::from_millis(10)).await;
                }
                result => return Ok(result?),
            }
        }
    }
}

pub(super) async fn read_frame(
    stream: &mut (impl AsyncRead + Unpin),
    limit: u64,
) -> io::Result<Vec<u8>> {
    let len = stream.read_u32().await?;
    if u64::from(len) > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; len as usize];
    stream.read_exact(&mut bytes).await?;
    Ok(bytes)
}

// Tokio can report a queued Windows write as complete before the client
// reads it. Keep the server alive until the client consumes the frame and
// closes, including for the final stop receipt. On cancellation, disconnect
// explicitly to release pending I/O even if the client stops reading.
pub(super) async fn write_reply(stream: &mut ServerStream, bytes: &[u8]) -> io::Result<()> {
    struct Reply<'a>(&'a mut ServerStream);
    impl Drop for Reply<'_> {
        fn drop(&mut self) {
            let _ = self.0.disconnect();
        }
    }
    let reply = Reply(stream);
    reply
        .0
        .write_u32(u32::try_from(bytes.len()).map_err(|_| io::ErrorKind::InvalidInput)?)
        .await?;
    reply.0.write_all(bytes).await?;
    if reply.0.read(&mut [0; 1]).await? != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn one_complete_bounded_request_without_waiting_for_eof() {
        let mut reader = &b"\0\0\0\x03abcnext"[..];
        assert_eq!(read_frame(&mut reader, 3).await.unwrap(), b"abc");
        assert_eq!(reader, b"next");
        let mut oversized = &b"\xff\xff\xff\xff"[..];
        assert_eq!(
            read_frame(&mut oversized, 3).await.unwrap_err().kind(),
            io::ErrorKind::InvalidData,
        );
        let mut truncated = &b"\0\0\0\x03ab"[..];
        assert_eq!(
            read_frame(&mut truncated, 3).await.unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof,
        );
    }

    #[test]
    fn only_a_missing_local_directory_is_absent() {
        let root = tempfile::tempdir().unwrap();
        let digest = ContentDigest::of_bytes(b"team");
        let missing = root.path().join("missing");
        assert!(
            Address::lookup(&missing, digest.as_str())
                .unwrap()
                .is_none()
        );
        assert!(Endpoint::bind(&missing, &digest).is_err());
        for invalid in [Path::new("relative"), Path::new(r"\\server\share\state")] {
            assert!(Address::lookup(invalid, digest.as_str()).is_err());
        }
    }

    #[tokio::test]
    async fn listener_stays_exclusive_through_handoff_and_large_replies() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("private");
        forge_windows::storage::create_private_dir(&state).unwrap();
        let digest = ContentDigest::of_bytes(b"first");
        let other = ContentDigest::of_bytes(b"second");
        let endpoint = Endpoint::bind(&state, &digest).unwrap();
        let team = Team {
            state: &state,
            digest: &digest,
        };
        let different = Team {
            state: &state,
            digest: &other,
        };
        let bytes = vec![42; 512 * 1024];
        tokio::time::timeout(Duration::from_secs(10), async {
            assert!(different.connect().await.unwrap().is_none());
            let mut client = team.connect().await.unwrap().unwrap();
            let mut server = endpoint.accept().await.unwrap();
            assert!(Endpoint::bind(&state, &digest).is_err());
            let probe = team.connect().await.unwrap().unwrap();
            let _live = endpoint.accept().await.unwrap();
            drop(probe);
            let receive = async {
                let received = read_frame(&mut client, bytes.len() as u64).await.unwrap();
                assert_eq!(received, bytes);
                drop(client);
            };
            let (result, ()) = tokio::join!(write_reply(&mut server, &bytes), receive);
            result.unwrap();
        })
        .await
        .unwrap();
    }
}
