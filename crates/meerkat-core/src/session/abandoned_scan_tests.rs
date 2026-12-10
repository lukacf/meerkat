//! A scan of the transcript in place that never reported what it changed.
//!
//! [`Session::externalize_media`] and the other media scans rewrite rows in
//! place and await a blob store between two rows. A caller that drops such
//! a scan there leaves rows changed and nothing reported. These rows pin
//! that the scan after it brings back nothing the buffer knew of the rows
//! before the dropped one.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::types::{ContentBlock, ImageData, UserMessage};

fn image_row(index: usize) -> Message {
    use base64::Engine as _;
    let data = base64::engine::general_purpose::STANDARD.encode(format!("PNG photo {index}"));
    Message::User(UserMessage::with_blocks(vec![ContentBlock::Image {
        media_type: "image/png".to_string(),
        data: ImageData::Inline { data },
    }]))
}

fn text_row(text: &str) -> Message {
    Message::User(UserMessage::text(text))
}

fn names_a_blob(row: &Message) -> bool {
    matches!(
        row,
        Message::User(user) if matches!(
            user.content.as_slice(),
            [ContentBlock::Image {
                data: ImageData::Blob { .. },
                ..
            }]
        )
    )
}

/// A blob store that completes its first `open` puts and no put after them.
struct StallingStore {
    open: AtomicUsize,
    stalled: tokio::sync::Notify,
}

impl StallingStore {
    fn completing(open: usize) -> Self {
        Self {
            open: AtomicUsize::new(open),
            stalled: tokio::sync::Notify::new(),
        }
    }
}

#[async_trait::async_trait]
impl crate::BlobStore for StallingStore {
    async fn put_image(
        &self,
        media_type: &str,
        data: &str,
    ) -> Result<crate::BlobRef, crate::BlobStoreError> {
        let completes = self
            .open
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |open| {
                open.checked_sub(1)
            })
            .is_ok();
        if !completes {
            self.stalled.notify_one();
            std::future::pending::<()>().await;
        }
        Ok(crate::BlobRef {
            blob_id: crate::content_blob_id(media_type, data),
            media_type: media_type.to_string(),
        })
    }

    async fn get(
        &self,
        blob_id: &crate::BlobId,
    ) -> Result<crate::BlobPayload, crate::BlobStoreError> {
        Err(crate::BlobStoreError::NotFound(blob_id.clone()))
    }

    async fn delete(&self, _blob_id: &crate::BlobId) -> Result<(), crate::BlobStoreError> {
        Ok(())
    }

    fn is_persistent(&self) -> bool {
        false
    }
}

/// Externalize from the first row against a store that completes one put,
/// and drop the scan where it waits for the second.
async fn externalize_and_drop_at_the_second_put(session: &mut Session) {
    let store = StallingStore::completing(1);
    tokio::select! {
        biased;
        result = session.externalize_media(&store, 0) => {
            panic!("the store never completes a second put, yet the scan ended: {result:?}")
        }
        () = store.stalled.notified() => {}
    }
}

fn exact_prefix_of(rows: &[Message]) -> crate::SessionMessageRowPrefixAccumulator {
    let rows = rows
        .iter()
        .map(serde_json::to_vec)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    crate::SessionMessageRowPrefixAccumulator::from_serialized_rows(&rows).unwrap()
}

/// Whatever the session answers for an exact row prefix or for a digest is
/// that of the rows it holds.
fn assert_answers_are_of_the_rows(session: &Session, when: &str) {
    for count in 1..=session.messages().len() {
        if let Some(answered) = session.exact_message_row_prefix_at(count as u64) {
            assert_eq!(
                answered,
                exact_prefix_of(&session.messages()[..count]),
                "{when}: the exact row prefix answered for {count} rows is not the prefix of the \
                 rows the session holds"
            );
        }
    }
    assert_eq!(
        session.transcript_content_digest().unwrap(),
        transcript_messages_digest(session.messages()).unwrap(),
        "{when}: the content digest answered is not the digest of the rows the session holds"
    );
}

/// The dropped scan changed the first row. The scan after it starts past
/// the last row and so reports no change, which keeps what the buffer knew
/// when that scan began: nothing of the rows before the dropped one.
#[tokio::test]
async fn a_scan_that_changes_nothing_after_a_dropped_one_brings_back_nothing_of_the_rows_before() {
    let mut session = Session::new();
    session.push(image_row(0));
    session.push(text_row("between the two photos"));
    session.push(image_row(1));
    let before = session.messages().to_vec();
    assert_eq!(
        session.exact_message_row_prefix_at(3),
        Some(exact_prefix_of(&before)),
        "a session built by appends knows the exact prefix of its rows"
    );
    assert_answers_are_of_the_rows(&session, "before any scan");

    externalize_and_drop_at_the_second_put(&mut session).await;
    assert!(
        names_a_blob(&session.messages()[0]),
        "the dropped scan changed the first row"
    );
    assert_eq!(
        session.messages()[2],
        before[2],
        "and was dropped before it changed the third"
    );

    session
        .externalize_media(&StallingStore::completing(0), 3)
        .await
        .expect("a scan from past the last row asks the store for nothing");

    assert_answers_are_of_the_rows(&session, "after the scan that followed the dropped one");
}

/// The first two rows are a committed boundary, and the dropped scan
/// changed the first of them. The scan after it changes the third row only,
/// which keeps a committed boundary of two rows it did not touch: not one
/// of rows the dropped scan changed.
#[tokio::test]
async fn a_scan_after_a_dropped_one_keeps_no_boundary_the_dropped_scan_changed() {
    let mut session = Session::new();
    session.push(image_row(0));
    session.push(text_row("between the two photos"));
    assert!(
        session.install_exact_message_row_prefix(exact_prefix_of(session.messages())),
        "the two rows are a committed boundary"
    );
    session.push(image_row(1));
    assert_answers_are_of_the_rows(&session, "before any scan");

    externalize_and_drop_at_the_second_put(&mut session).await;
    assert!(
        names_a_blob(&session.messages()[0]),
        "the dropped scan changed the first row, inside the committed boundary"
    );

    session
        .externalize_media(&StallingStore::completing(usize::MAX), 0)
        .await
        .expect("the store completes every put");
    assert!(
        names_a_blob(&session.messages()[2]),
        "the scan after it changed the third row"
    );

    assert_answers_are_of_the_rows(&session, "after the scan that followed the dropped one");
}
