use super::{ApprovalFailure, ApprovalOutcome, RuntimePermissions, observe};
use kehto_firewall::{
    PermissionError, PermissionGrant, PermissionLifetime, PermissionState, create_permission_state,
    deserialize_permissions, revoke_permission_grant, serialize_permissions,
};
use serde::{Deserialize, Serialize};
use std::panic::{AssertUnwindSafe, catch_unwind};

/// Failure classes supplied to the host without exposing the stored policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionStorageFailure {
    /// The backend could not read the record.
    LoadFailed,
    /// The document or one of its grants failed validation.
    InvalidState,
    /// The document uses a different policy version.
    UnsupportedVersion,
    /// The backend could not durably replace the record.
    SaveFailed,
    /// A durable write was requested without a storage adapter.
    StorageUnavailable,
}

/// Durable approval storage. A successful write must atomically replace the old document.
///
/// Return `Ok(None)` for a new installation. An unreadable record is a failure, even
/// when the application would otherwise start with an empty policy.
pub trait PermissionPersistence: Send {
    /// Read the complete serialized grant document.
    fn load(&mut self) -> Result<Option<String>, PermissionStorageFailure>;
    /// Commit the complete document before returning success.
    fn persist(&mut self, serialized: &str) -> Result<(), PermissionStorageFailure>;
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Health {
    Ready,
    ReadFailed,
    PendingRevocation,
}

impl RuntimePermissions {
    /// Current validated approvals and refusals, including ephemeral decisions.
    pub fn grants(&self) -> &[PermissionGrant] {
        self.state.grants()
    }

    /// The gate is closed after a load or durable revocation failure.
    pub fn available(&self) -> bool {
        !self.disposed && self.health == Health::Ready
    }

    fn report_storage_failure(&mut self, failure: PermissionStorageFailure) {
        if let Some(report) = &mut self.adapter.on_storage_error {
            observe(|| report(failure));
        }
    }

    pub(super) fn load(&mut self) {
        let Some(backend) = &mut self.adapter.persistence else {
            return;
        };
        let result = catch_unwind(AssertUnwindSafe(|| backend.load()))
            .unwrap_or(Err(PermissionStorageFailure::LoadFailed))
            .and_then(|document| {
                let Some(text) = document.filter(|s| !s.is_empty()) else {
                    return Ok(create_permission_state());
                };
                deserialize_permissions(&text, &self.adapter.policy).map_err(|error| {
                    if error == PermissionError::UnsupportedVersion {
                        PermissionStorageFailure::UnsupportedVersion
                    } else {
                        PermissionStorageFailure::InvalidState
                    }
                })
            });
        match result {
            Ok(validated) => self.state = validated,
            Err(error) => {
                self.health = Health::ReadFailed;
                self.report_storage_failure(error);
            }
        }
    }

    fn save(&mut self, state: &PermissionState) -> Result<(), PermissionStorageFailure> {
        let storage = self
            .adapter
            .persistence
            .as_mut()
            .ok_or(PermissionStorageFailure::StorageUnavailable)?;
        let document =
            serialize_permissions(state).map_err(|_| PermissionStorageFailure::SaveFailed)?;
        catch_unwind(AssertUnwindSafe(|| storage.persist(&document)))
            .unwrap_or(Err(PermissionStorageFailure::SaveFailed))
    }

    pub(super) fn commit(&mut self, next: PermissionState, durable: bool) -> ApprovalOutcome<()> {
        if durable && let Err(error) = self.save(&next) {
            self.report_storage_failure(error);
            return Err(ApprovalFailure::Unavailable);
        }
        self.state = next;
        Ok(())
    }

    fn persist_revocation(&mut self) -> bool {
        match self.save(&self.state.clone()) {
            Ok(()) => {
                self.health = Health::Ready;
                true
            }
            Err(error) => {
                self.health = Health::PendingRevocation;
                self.report_storage_failure(error);
                false
            }
        }
    }

    /// Remove authority locally and cancel affected work before touching storage.
    ///
    /// A false result means the gate remains closed until [`Self::retry_persistence`]
    /// succeeds or the host explicitly clears the policy.
    pub fn revoke(&mut self, grant_id: &str) -> bool {
        let Some(grant) = self
            .grants()
            .iter()
            .find(|grant| grant.id == grant_id)
            .cloned()
        else {
            return self.available();
        };
        self.state = revoke_permission_grant(&self.state, grant_id);
        let durable = grant.lifetime == PermissionLifetime::Persistent;
        self.invalidate(|source| {
            if durable {
                grant.principal == source.principal
            } else {
                grant.session_id.as_ref() == Some(&source.session_id)
            }
        });
        !durable || self.persist_revocation()
    }

    /// Remove every decision and cancel all operations. This is the explicit
    /// recovery path after an unreadable or unsupported durable document.
    pub fn clear(&mut self) -> bool {
        self.state = create_permission_state();
        self.invalidate(|_| true);
        self.adapter.persistence.is_none() || self.persist_revocation()
    }

    /// Retry a failed revocation from the live snapshot. Never reload stale authority
    /// or overwrite a document that could not be read in the first place.
    pub fn retry_persistence(&mut self) -> bool {
        if self.health == Health::PendingRevocation {
            self.persist_revocation()
        } else {
            self.available()
        }
    }
}
