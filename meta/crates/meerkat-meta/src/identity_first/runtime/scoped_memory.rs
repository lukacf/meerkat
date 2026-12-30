//! Memory calls that name a scope instead of an identity: the removal of a
//! record of a shared scope.

use std::sync::Arc;

use super::IdentityRuntime;
use crate::identity_first::agent_memory::{
    AgentMemoryError, AgentMemoryForgetResult, AgentMemoryProvider, AgentMemoryRuntimeInjector,
};
use crate::memory::records::{MemoryAuthor, MemoryScope};

impl IdentityRuntime {
    /// The configured memory provider, for a call that names a scope: no
    /// identity is named, so none needs to be registered.
    pub(super) async fn scoped_agent_memory(
        &self,
    ) -> Result<Arc<dyn AgentMemoryProvider>, AgentMemoryError> {
        self.agent_memory
            .read()
            .await
            .as_ref()
            .map(AgentMemoryRuntimeInjector::provider)
            .ok_or_else(|| {
                AgentMemoryError::InvalidConfig("agent memory is not configured".to_string())
            })
    }

    /// Whether the provider can retire a record of a scope a call names.
    pub async fn agent_memory_supports_forget_in_scope(&self) -> bool {
        self.agent_memory
            .read()
            .await
            .as_ref()
            .is_some_and(|injector| injector.provider().supports_authored_writes())
    }

    /// Retire the record `memory_id` of the shared scope `scope`, as the
    /// application. `deleted` is false for an unknown id, a record of
    /// another scope, or a record already tombstoned: the call never
    /// confirms an id in a scope it was not given.
    pub async fn forget_agent_memory_in_scope(
        &self,
        scope: &MemoryScope,
        memory_id: &str,
    ) -> Result<AgentMemoryForgetResult, AgentMemoryError> {
        self.forget_agent_memory_in_scope_by(scope, memory_id, MemoryAuthor::Application)
            .await
    }

    /// [`Self::forget_agent_memory_in_scope`], recorded as done by `author`.
    pub(crate) async fn forget_agent_memory_in_scope_by(
        &self,
        scope: &MemoryScope,
        memory_id: &str,
        author: MemoryAuthor,
    ) -> Result<AgentMemoryForgetResult, AgentMemoryError> {
        self.scoped_agent_memory()
            .await?
            .forget_authored(scope, memory_id, author)
            .await
    }

    /// The promotions into shared memory that wait on a gating decision in
    /// `realm`, each with its source, as the configured provider's steward
    /// surface holds them. No identity is named, so none needs to be
    /// registered. Unsupported by a provider that keeps no such promotions.
    pub(crate) async fn waiting_memory_promotions(
        &self,
        realm: &str,
    ) -> Result<crate::memory::promotion_read::WaitingPromotions, AgentMemoryError> {
        let store = self
            .scoped_agent_memory()
            .await?
            .as_steward_store()
            .ok_or_else(|| {
                AgentMemoryError::Unsupported(
                    "provider keeps no promotions that wait on a gate".to_string(),
                )
            })?;
        crate::memory::promotion_read::waiting_promotions(
            store.as_ref(),
            realm,
            crate::memory::steward::MAX_PROPOSALS_PER_DREAM,
        )
        .await
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[allow(clippy::panic)]
mod tests {
    use super::*;
    use crate::identity_first::agent_memory::{AgentMemoryRecallRequest, AgentMemoryRecord};
    use crate::identity_first::runtime::AgentMemoryTargetError;
    use crate::memory::capabilities::MemoryPanelStore;
    use crate::memory::records::WholeMemoryRecord;

    struct OnlyScopedReads;

    #[async_trait::async_trait]
    impl AgentMemoryProvider for OnlyScopedReads {
        async fn recall(
            &self,
            _: AgentMemoryRecallRequest,
        ) -> Result<Vec<AgentMemoryRecord>, AgentMemoryError> {
            unreachable!("paired ids are not a recall")
        }

        async fn read_whole(
            &self,
            scope: &MemoryScope,
            id: &str,
        ) -> Result<Option<WholeMemoryRecord>, AgentMemoryError> {
            assert_eq!(scope.realm(), "one");
            if id == "damaged-here" {
                return Err(AgentMemoryError::Parse(
                    "unreadable local revision".to_owned(),
                ));
            }
            Ok(None)
        }

        fn as_memory_panel_store(&self) -> Option<Arc<dyn MemoryPanelStore>> {
            panic!("a scoped miss must not fetch a realm-wide body")
        }
    }

    #[tokio::test]
    async fn paired_ids_on_an_older_provider_do_not_probe_the_panel_after_a_scoped_miss() {
        let provider: Arc<dyn AgentMemoryProvider> = Arc::new(OnlyScopedReads);
        let scope = MemoryScope::Realm {
            realm: "one".to_owned(),
        };
        for id in ["absent", "in-another-scope"] {
            assert!(
                IdentityRuntime::name_one_record(&provider, &scope, id, id)
                    .await
                    .is_ok()
            );
            assert!(matches!(
                IdentityRuntime::name_one_record(&provider, &scope, id, "other").await,
                Err(AgentMemoryTargetError::Mismatch { .. })
            ));
        }
        assert!(matches!(
            IdentityRuntime::name_one_record(&provider, &scope, "damaged-here", "other").await,
            Err(AgentMemoryTargetError::Memory(AgentMemoryError::Parse(_)))
        ));
    }
}
