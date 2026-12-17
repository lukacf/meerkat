//! Core owns the clock, leases and occurrences. Only the reviewed flow
//! callback is installed. No schedule tools are attached to member sessions.

use meerkat::{
    DeliveryDispatch, HostRunnable, HostRunnableRegistry, Occurrence, ScheduleDeliveryIdentity,
    ScheduleDomainError, ScheduleService, SessionId, SessionMaterializationSpec,
    SessionTargetBinding, SqliteScheduleStore, TargetProbeOutcome,
    surface::{
        NoopScheduleMobHost, ScheduleHostHandle, ScheduledEventDispatch, ScheduledPromptDispatch,
        SharedScheduleTargetAdapter, SurfaceScheduleSessionHost, spawn_schedule_host,
    },
};
use std::{
    path::Path,
    sync::{Arc, Weak},
};

pub(super) struct Host {
    pub(super) service: Arc<ScheduleService>,
    handle: ScheduleHostHandle,
    registry: Weak<HostRunnableRegistry>,
}

pub(super) async fn open(path: &Path) -> crate::Result<ScheduleService> {
    let path = path.to_owned();
    let store = tokio::task::spawn_blocking(move || SqliteScheduleStore::open(path)).await??;
    Ok(ScheduleService::new(Arc::new(store)))
}

pub(super) fn start(
    service: ScheduleService,
    runner: Arc<dyn HostRunnable>,
) -> crate::Result<Host> {
    let mut registry = HostRunnableRegistry::new();
    let name = super::name();
    registry.register(name.clone(), runner)?;
    service.reserve_host_owned_runnable(name);
    let registry = Arc::new(registry);
    let callbacks = Arc::downgrade(&registry);
    let adapter = SharedScheduleTargetAdapter::new(
        service.clone(),
        Arc::new(NoSessions),
        Arc::new(NoopScheduleMobHost::new(UNSUPPORTED)),
    )
    .with_runnable_host(registry);
    let owner = format!("portable-team-{}", uuid::Uuid::new_v4());
    let handle = spawn_schedule_host(service.clone(), Arc::new(adapter), owner);
    Ok(Host {
        service: Arc::new(service),
        handle,
        registry: callbacks,
    })
}

impl Host {
    pub(super) fn running(&self) -> bool {
        self.handle.is_running()
    }

    pub(super) async fn shutdown(self) -> crate::Result<()> {
        self.handle.shutdown().await;
        // Core can still be awaiting an already dispatched callback after
        // the supervisor stops. Do not replace its runtime underneath it.
        if self.registry.strong_count() > 0 {
            eprintln!(
                "Waiting for scheduled work. Ctrl-C stops this host and leaves any unconfirmed run for recovery."
            );
            let drain = async {
                while self.registry.strong_count() > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            };
            tokio::select! {
                () = drain => {},
                signal = tokio::signal::ctrl_c() => {
                    signal?;
                    return Err("scheduled work may still be pending. Check /schedules after restart".into());
                }
            }
        }
        Ok(())
    }
}

const UNSUPPORTED: &str = "only reviewed workflow schedules are supported";

struct NoSessions;

#[async_trait::async_trait]
impl SurfaceScheduleSessionHost for NoSessions {
    async fn probe_session_target(
        &self,
        _: &SessionTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        Ok(TargetProbeOutcome::Missing {
            detail: Some(UNSUPPORTED.into()),
        })
    }

    async fn materialize_session(
        &self,
        _: &Occurrence,
        _: &SessionMaterializationSpec,
    ) -> Result<SessionId, ScheduleDomainError> {
        Err(ScheduleDomainError::InvalidSchedule(UNSUPPORTED.into()))
    }

    async fn deliver_prompt(
        &self,
        _: &SessionId,
        _: &Occurrence,
        _: &ScheduleDeliveryIdentity,
        _: ScheduledPromptDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        Err(ScheduleDomainError::InvalidSchedule(UNSUPPORTED.into()))
    }

    async fn deliver_event(
        &self,
        _: &SessionId,
        _: &Occurrence,
        _: &ScheduleDeliveryIdentity,
        _: ScheduledEventDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        Err(ScheduleDomainError::InvalidSchedule(UNSUPPORTED.into()))
    }
}
