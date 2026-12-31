use super::RuntimeIntent;
use crate::engine::Result;
use crate::engine::call::slot::{CallSlot, CallSlotLease, Exclusive};
use crate::engine::error::ErrorKind;
use crate::types::Contact;
use iroh::{PublicKey, SecretKey};
use std::sync::Arc;

impl RuntimeIntent {
    pub(crate) async fn peer_id(&self) -> PublicKey {
        if let Some(keypair) = self.identity.read().await.as_ref() {
            keypair.public()
        } else {
            SecretKey::generate().public()
        }
    }

    pub(crate) async fn set_identity(
        &self,
        identity: SecretKey,
        contacts: Vec<Contact>,
        blocked: Vec<PublicKey>,
    ) {
        self.set_current_identity(identity.clone()).await;
        self.replace_desired_runtime_infallible(identity, contacts, blocked);
    }

    pub(crate) async fn set_current_identity(&self, identity: SecretKey) {
        *self.identity.write().await = Some(identity);
    }

    pub(crate) async fn prepare_switch(
        self: &Arc<Self>,
        slot: &CallSlot,
        identity: SecretKey,
        contacts: Vec<Contact>,
        blocked: Vec<PublicKey>,
    ) -> Result<PreparedIdentitySwitch> {
        let session_gate = self.identity_session_gate.clone().lock_owned().await;
        let lease = CallSlotLease::acquire(slot, Exclusive::IdentitySwitch)
            .ok_or(ErrorKind::ManagerRestartDuringCall)?;
        Ok(PreparedIdentitySwitch {
            identity,
            contacts,
            blocked,
            runtime: Arc::clone(self),
            _session_gate: session_gate,
            _lease: lease,
        })
    }
}

/// Validated target plus its exact prepared-switch lease.
pub struct PreparedIdentitySwitch {
    identity: SecretKey,
    contacts: Vec<Contact>,
    blocked: Vec<PublicKey>,
    runtime: Arc<RuntimeIntent>,
    _session_gate: tokio::sync::OwnedMutexGuard<()>,
    _lease: CallSlotLease,
}

impl PreparedIdentitySwitch {
    pub async fn commit(self) -> Result<()> {
        self.runtime.require_manager_started()?;
        let revision = self.runtime.replace_desired_runtime_infallible(
            self.identity,
            self.contacts,
            self.blocked,
        );
        self.runtime
            .await_runtime_applied(Some(revision), None)
            .await
            .map(drop)
    }
}
