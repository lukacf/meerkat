//! The product-guidance run-start seam of the agent.
//!
//! A build matches product guidance to its session by the product's rule
//! and tells the session's document authority what it observed, and the
//! agent it makes carries what the build says of the run-start road. A
//! fresh content run starts here: before anything is resolved, the agent
//! states that road to the authority, which closes what the road closes
//! (a text due to a session that existed before, on a governed runtime or
//! without a skill engine). What the authority then still holds as due
//! (`Session::guidance_is_deferred`) the agent resolves through its skill
//! engine into one typed [`ContentBlock::SkillContext`] at the head of the
//! run's input, and once that input is in the transcript it tells the
//! authority, with the road again, which records the guidance as given. A
//! text that does not resolve is recorded as unavailable and the run goes
//! on: guidance never fails a run. Nothing is given inside a run or on a
//! resumed run, because this seam is reached only where a fresh content run
//! appends its input; that is why it states a fresh run start.
//!
//! A compaction that folded the block away, or any other rewrite of the
//! transcript that no longer holds it, is observed here too: the guidance
//! returns to deferred and the next fresh run start decides it again.

use super::state::BoxedAgentFuture;
use super::{Agent, AgentLlmClient, AgentSessionStore, AgentToolDispatcher};
use crate::event::AgentEvent;
use crate::skills::SkillKey;
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use crate::types::{ContentBlock, InstructionContentDigest};
use crate::{GuidanceRunStartOutcome, InstructionRunStart};
use tokio::sync::mpsc;

/// One guidance a fresh run start resolved, until the run's input is in the
/// transcript.
#[derive(Debug)]
pub(super) struct RunStartGuidance {
    /// The guidance's name in the session's guidance state.
    name: String,
    /// The skill whose block carries the text.
    key: SkillKey,
    /// Digest of the complete block verified in this run's input, if any.
    rendering: Option<InstructionContentDigest>,
    /// The size of the block this seam added; zero when the run's caller
    /// had referenced the skill itself, whose activation is already
    /// observed.
    injected_bytes: usize,
}

/// `None` means the caller did not reference this skill. A partial block
/// suppresses duplicate injection, but only a complete block earns a receipt.
fn caller_rendering_is_complete(
    guidance: &crate::ProductGuidance,
    key: &SkillKey,
    input_blocks: &[ContentBlock],
) -> Option<bool> {
    let mut referenced = false;
    for block in input_blocks {
        if let ContentBlock::SkillContext { skill_key, text } = block
            && skill_key == key
        {
            if guidance.matches_rendering(skill_key, text) {
                return Some(true);
            }
            referenced = true;
        }
    }
    referenced.then_some(false)
}

impl<C, T, S> Agent<C, T, S>
where
    C: AgentLlmClient + ?Sized,
    T: AgentToolDispatcher + ?Sized,
    S: AgentSessionStore + ?Sized,
{
    /// Tell the session's document authority of every guidance that was
    /// given at a run start and whose block the transcript no longer holds:
    /// it is deferred again.
    pub(super) fn observe_guidance_folds(&mut self) {
        let folded = match self.session.guidance_folded_out_of_the_transcript() {
            Ok(folded) => folded,
            Err(error) => {
                tracing::warn!(
                    session_id = %self.session.id(),
                    error = %error,
                    "the session's guidance state could not be read; no fold is observed"
                );
                return;
            }
        };
        for name in folded {
            if let Err(error) = self.session.fold_guidance(&name) {
                tracing::warn!(
                    session_id = %self.session.id(),
                    guidance = %name,
                    error = %error,
                    "the fold of a guidance could not be recorded"
                );
            }
        }
    }

    /// Resolve the guidance that is due at this fresh run start: the blocks
    /// to put at the head of the run's input, and what to tell the
    /// authority once that input is in the transcript. `input_blocks` are
    /// the skill-context blocks the run's own caller referenced: a guidance
    /// among them is in the input already and gets no second block.
    ///
    /// Built and boxed in its own frame, like
    /// [`Self::execute_turn_effects`]: the frame of the run that awaits it
    /// stays under the whole run loop, and reserves a pointer for it.
    #[inline(never)]
    pub(super) fn resolve_due_guidance<'a>(
        &'a mut self,
        input_blocks: &'a [ContentBlock],
    ) -> BoxedAgentFuture<'a, (Vec<ContentBlock>, Vec<RunStartGuidance>)> {
        Box::pin(self.resolve_due_guidance_unboxed(input_blocks))
    }

    /// [`Self::resolve_due_guidance`], awaited through its boxed form.
    async fn resolve_due_guidance_unboxed(
        &mut self,
        input_blocks: &[ContentBlock],
    ) -> (Vec<ContentBlock>, Vec<RunStartGuidance>) {
        let mut blocks = Vec::new();
        let mut resolved_guidance = Vec::new();
        if self.product_guidance.is_empty() {
            return (blocks, resolved_guidance);
        }
        self.observe_guidance_folds();
        let road = self.product_guidance_road;
        for guidance in self.product_guidance.clone() {
            // The authority decides first what this build's road closes;
            // the seam then resolves only what the authority still holds as
            // due.
            if let Err(error) = self.session.close_guidance_at_run_start(
                guidance.name(),
                InstructionRunStart::FreshRun,
                road,
            ) {
                tracing::warn!(
                    session_id = %self.session.id(),
                    guidance = guidance.name(),
                    error = %error,
                    "the run-start road of a guidance could not be recorded; nothing is given"
                );
                continue;
            }
            let due = match self.session.guidance_is_deferred(guidance.name()) {
                Ok(due) => due,
                Err(error) => {
                    tracing::warn!(
                        session_id = %self.session.id(),
                        guidance = guidance.name(),
                        error = %error,
                        "the session's guidance state could not be read; nothing is given"
                    );
                    false
                }
            };
            if !due {
                continue;
            }
            let key = guidance.skill_key();
            if let Some(complete) = caller_rendering_is_complete(&guidance, &key, input_blocks) {
                resolved_guidance.push(RunStartGuidance {
                    name: guidance.name().to_owned(),
                    key,
                    rendering: complete.then(|| guidance.rendering_digest().clone()),
                    injected_bytes: 0,
                });
                continue;
            }
            let resolved = match self.skill_engine.clone() {
                Some(engine) => match engine.resolve_and_render(std::slice::from_ref(&key)).await {
                    Ok(resolved) => resolved
                        .into_iter()
                        .find(|skill| guidance.matches_rendering(&skill.key, &skill.rendered_body)),
                    Err(error) => {
                        tracing::warn!(
                            session_id = %self.session.id(),
                            guidance = guidance.name(),
                            error = %error,
                            "the text of a guidance did not resolve; the run goes on without it"
                        );
                        None
                    }
                },
                None => None,
            };
            match resolved {
                Some(skill) => {
                    blocks.push(ContentBlock::SkillContext {
                        skill_key: skill.key.clone(),
                        text: skill.rendered_body,
                    });
                    resolved_guidance.push(RunStartGuidance {
                        name: guidance.name().to_owned(),
                        key: skill.key,
                        rendering: Some(guidance.rendering_digest().clone()),
                        injected_bytes: skill.byte_size,
                    });
                }
                None => resolved_guidance.push(RunStartGuidance {
                    name: guidance.name().to_owned(),
                    key,
                    rendering: None,
                    injected_bytes: 0,
                }),
            }
        }
        (blocks, resolved_guidance)
    }

    /// The fresh run's input is in the transcript: tell the session's
    /// document authority of each guidance its head carries, and of each
    /// one whose text did not resolve. The blocks this seam added are
    /// observed as the typed skill activation they are
    /// ([`AgentEvent::SkillsResolved`]).
    ///
    /// Built and boxed in its own frame, as
    /// [`Self::resolve_due_guidance`] is: the event it publishes is moved
    /// in a frame of this future's, not in the run's.
    #[inline(never)]
    pub(super) fn record_run_start_guidance<'a>(
        &'a mut self,
        guidance: Vec<RunStartGuidance>,
        event_tx: Option<&'a mpsc::Sender<AgentEvent>>,
    ) -> BoxedAgentFuture<'a, ()> {
        Box::pin(self.record_run_start_guidance_unboxed(guidance, event_tx))
    }

    /// [`Self::record_run_start_guidance`], awaited through its boxed form.
    async fn record_run_start_guidance_unboxed(
        &mut self,
        guidance: Vec<RunStartGuidance>,
        event_tx: Option<&mpsc::Sender<AgentEvent>>,
    ) {
        let mut given = Vec::new();
        let mut injection_bytes = 0usize;
        let road = self.product_guidance_road;
        for guidance in guidance {
            match self.session.give_guidance_at_run_start(
                &guidance.name,
                InstructionRunStart::FreshRun,
                guidance.rendering.as_ref(),
                road,
            ) {
                Ok(GuidanceRunStartOutcome::Given) if guidance.injected_bytes > 0 => {
                    injection_bytes = injection_bytes.saturating_add(guidance.injected_bytes);
                    given.push(guidance.key);
                }
                Ok(_) => {}
                Err(error) => tracing::warn!(
                    session_id = %self.session.id(),
                    guidance = %guidance.name,
                    error = %error,
                    "the run start of a guidance could not be recorded"
                ),
            }
        }
        if !given.is_empty() {
            let _ = crate::event_tap::tap_emit(
                &self.event_tap,
                event_tx,
                AgentEvent::SkillsResolved {
                    skills: given,
                    injection_bytes,
                },
            )
            .await;
        }
    }
}
