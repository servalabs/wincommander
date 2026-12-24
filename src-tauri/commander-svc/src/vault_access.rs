// SPDX-License-Identifier: AGPL-3.0-or-later
//! SYSTEM-owned vault-access policy.  The request is only intent; resolved
//! principals, file identity, and ACL plans never cross the pipe boundary.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[path = "vault_access/access_directory_mutation.rs"]
mod access_directory_mutation;
#[path = "vault_access/caller_lookup.rs"]
mod caller_lookup;
#[cfg(windows)]
pub(crate) use caller_lookup::container_fault_as_caller;
pub use caller_lookup::{FileFault, TargetLookupError};
#[path = "vault_access/container_rename.rs"]
mod container_rename;
#[cfg(windows)]
pub(crate) use container_rename::{prove_rename_access_as_caller, rename_container_as_caller, target_exists_as_caller};
pub use container_rename::RenameFault;
#[path = "vault_access/display_name.rs"]
mod display_name;
pub use display_name::VaultDisplayName;
#[path = "vault_access/hidden_note.rs"]
mod hidden_note;
#[path = "vault_access/rename_records.rs"]
mod rename_records;
#[cfg(windows)]
#[path = "vault_access/local_principals.rs"]
mod local_principals;
#[cfg(windows)]
pub use local_principals::local_user_principals;

use rand::{rngs::SysRng, TryRng};
use serde::{Deserialize, Serialize};
use wincmd_shared::vault_access::{
    PersonalVaultRecord, VaultAccess, VaultAccessDirectory, VaultAccessEntry, VaultAccessPolicy,
    VaultAuthorizeMountResponse, VaultEntryResult, VaultEntryStatus, VaultMountDenial,
    VaultPolicyStatus, VaultPresentation, VaultValidationState,
    VAULT_ACCESS_DIRECTORY_SCHEMA_VERSION, VAULT_ACCESS_SCHEMA_VERSION,
};

#[cfg(windows)]
use wincmd_shared::vault_access::VaultKnownPrincipal;

const POLICY_FILE: &str = "vault-access-v1.json";
const ACTIVE_MOUNTS_FILE: &str = "vault-active-mounts-v1.json";
const PERSONAL_VAULTS_FILE: &str = "vault-personal-v1.json";
const ACCESS_DIRECTORY_FILE: &str = "vault-access-directory-v1.json";
/// Builtin Users. An unmanaged encrypted container is intentionally usable by
/// every local account; its password/PIM/keyfile, rather than a retired Vault
/// policy ACL, remains the access boundary.
const BUILTIN_USERS_SID: &str = "S-1-5-32-545";
const MAX_ENTRIES: usize = 64;
const MAX_GRANTS: usize = 32;
const PERSONAL_CREATION_TTL_SECS: i64 = 10 * 60;

// Access-directory reconciliation bounds.
// Mirrors the MAX_ENTRIES / MAX_GRANTS style above: bounded batch and
// per-group member counts so an admin-authored request can't be used to
// exhaust the service.
const MAX_RECONCILE_GROUPS: usize = 64;
const MAX_RECONCILE_GROUP_MEMBERS: usize = 512;
const MAX_GROUP_NAME_LEN: usize = 64;
/// Case-insensitive prefix reserved for deterministic service-owned groups
/// (see [`managed_group_name`]). An admin-authored group must never collide
/// with it: internal reconciliation creates-if-absent and syncs
/// membership, so a colliding name would let an admin request silently
/// absorb (and later have its membership overwritten by) a policy-owned
/// group, or vice versa.
const RESERVED_GROUP_PREFIX: &str = "wc-vault-";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultError {
    Validation,
    Forbidden,
    Mounted,
    GroupInUse,
    GroupNameConflict,
    /// A live Fleet policy reserves this exact normalized container filename.
    /// This is deliberately distinct from ordinary validation so callers can
    /// tell an administrator to retarget or remove the policy, while siblings
    /// in the same directory remain valid personal-container targets.
    PolicyPathReserved,
    /// A personal Vault creation named a path where a file or folder already
    /// exists. Distinct from `Validation` so the UI can say the name is taken
    /// instead of reporting an unrecorded owner.
    PersonalTargetExists,
    VersionConflict,
    /// The rejected principal or Windows local-group name, exactly as the
    /// admin supplied it (a grant/owner account name, or a managed/admin
    /// local-group name). Never a SID, container path, or ACL/SDDL detail —
    /// this payload is echoed straight into an `ErrorReply.message` by
    /// `pipe.rs`'s `vault_error_message`, and only the admin-typed name is
    /// in scope for that (see this crate's vault privacy boundary).
    PrincipalResolution(String),
    ContainerIdentity,
    AclApply,
    AclReadback,
    Persistence,
    RollbackUnverified,
    CommitUnconfirmed,
}

pub trait VaultFs: Send + Sync {
    /// Read-only attestation of the service-owned policy directory. Test
    /// filesystems model this boundary in memory; production checks its DACL.
    fn verify_policy_storage(&self, _dir: &Path) -> Result<(), VaultError> {
        Ok(())
    }
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>>;
    fn atomic_write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()>;
    fn remove(&self, _path: &Path) -> std::io::Result<()> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    }
    fn stable_file_identity(&self, path: &Path) -> Result<String, VaultError>;
    /// Normalize an already-existing container before it becomes policy
    /// state. This is separate from personal *creation* normalization: an
    /// existing container may have any extension, but must resolve to one
    /// stable, non-directory path before ACL work or persistence.
    fn normalize_existing_container_path(&self, path: &Path) -> Result<PathBuf, VaultError> {
        if !valid_creation_path(path) {
            return Err(VaultError::Validation);
        }
        Ok(path.components().collect())
    }
    fn normalize_personal_creation_path(&self, path: &Path) -> Result<PathBuf, VaultError>;
    fn personal_creation_target_exists(&self, path: &Path) -> Result<bool, VaultError>;
    fn personal_creation_target_identity(&self, path: &Path) -> Result<String, VaultError> {
        self.stable_file_identity(path)
    }
    #[allow(dead_code)]
    fn validate_dedicated_parent(&self, parent: &Path, container: &Path) -> Result<(), VaultError>;
}

pub trait PrincipalResolver: Send + Sync {
    fn resolve_sid(&self, name: &str) -> Result<String, VaultError>;
    fn resolve_principal(&self, name: &str) -> Result<ResolvedPrincipal, VaultError> {
        Ok(ResolvedPrincipal {
            sid: self.resolve_sid(name)?,
            kind: PrincipalKind::User,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrincipalKind {
    User,
    Group,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPrincipal {
    pub sid: String,
    pub kind: PrincipalKind,
}

/// Reconciles only deterministic service-owned per-entry groups. Existing
/// policy group principals are kept as ACL principals and are never nested.
pub trait LocalGroupReconciler: Send + Sync {
    fn reconcile_exact_members(
        &self,
        group: &str,
        member_sids: &[String],
    ) -> Result<(), VaultError>;
    fn snapshot(
        &self,
        plans: &[GroupMembershipPlan],
    ) -> Result<Vec<GroupMembershipSnapshot>, VaultError>;
    /// Remove a deterministic service-owned group and prove that it is gone.
    /// Callers must only use this for the reserved `WC-Vault-*` namespace;
    /// administrator-authored Access Control groups are intentionally never
    /// deleted as a side effect of a Vault-policy edit.
    fn delete_service_owned_group(&self, group: &str) -> Result<(), VaultError>;
    fn restore(&self, snapshots: &[GroupMembershipSnapshot]) -> Result<(), VaultError>;
}

#[cfg_attr(windows, allow(dead_code))]
struct NoopLocalGroupReconciler;
impl LocalGroupReconciler for NoopLocalGroupReconciler {
    fn reconcile_exact_members(&self, _: &str, _: &[String]) -> Result<(), VaultError> {
        Ok(())
    }
    fn snapshot(
        &self,
        plans: &[GroupMembershipPlan],
    ) -> Result<Vec<GroupMembershipSnapshot>, VaultError> {
        Ok(plans
            .iter()
            .map(|plan| GroupMembershipSnapshot {
                group: plan.group.clone(),
                members: plan.members.clone(),
                existed: true,
            })
            .collect())
    }
    fn delete_service_owned_group(&self, _: &str) -> Result<(), VaultError> {
        Ok(())
    }
    fn restore(&self, _: &[GroupMembershipSnapshot]) -> Result<(), VaultError> {
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupMembershipPlan {
    pub group: String,
    pub members: Vec<String>,
    pub access: VaultAccess,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupMembershipSnapshot {
    pub group: String,
    pub members: Vec<String>,
    pub existed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedGrant {
    pub sid: String,
    pub access: VaultAccess,
}

fn merge_grant(grants: &mut Vec<ResolvedGrant>, sid: String, access: VaultAccess) {
    if let Some(existing) = grants.iter_mut().find(|existing| existing.sid == sid) {
        if access == VaultAccess::Write {
            existing.access = VaultAccess::Write;
        }
    } else {
        grants.push(ResolvedGrant { sid, access });
    }
}

fn personal_key(path: &str) -> String {
    path.trim().replace('/', "\\").to_ascii_lowercase()
}

/// Paths have already been filesystem-normalized before this key is used for
/// a policy apply. Keep this lightweight spelling key as a second defensive
/// comparison for persisted records from earlier releases.
fn container_policy_key(path: &str) -> String {
    path.trim()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// Does the currently active Fleet policy claim this exact file name?  Policy
/// ownership is file-scoped: this comparison must never consider a common
/// parent directory as a conflict.
fn active_policy_claims_creation_path(active: &PersistedPolicy, path: &Path) -> bool {
    let key = container_policy_key(&path.to_string_lossy());
    let alias = container_policy_key(&personal_key_alias(&key));
    active.policy.entries.iter().any(|entry| {
        let entry_key = container_policy_key(&entry.container_path);
        let entry_alias = container_policy_key(&personal_key_alias(&entry_key));
        entry_key == key || entry_key == alias || entry_alias == key
    })
}

fn personal_key_alias(key: &str) -> String {
    if let Some(unc) = key.strip_prefix(r"\\?\unc\") {
        format!(r"\\{unc}")
    } else if let Some(dos) = key.strip_prefix(r"\\?\") {
        dos.to_owned()
    } else if let Some(unc) = key.strip_prefix(r"\\") {
        format!(r"\\?\unc\{unc}")
    } else {
        format!(r"\\?\{key}")
    }
}

fn contains_personal_key<T>(records: &HashMap<String, T>, key: &str) -> bool {
    records.contains_key(key) || records.contains_key(&personal_key_alias(key))
}

fn valid_creation_path(path: &Path) -> bool {
    path.is_absolute()
        && path.file_name().is_some()
        && !path.components().any(|component| {
            matches!(
                component,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        })
}

#[cfg(test)]
fn lexical_normalize_creation_path(path: &Path) -> Result<PathBuf, VaultError> {
    if !valid_creation_path(path) {
        return Err(VaultError::Validation);
    }
    Ok(path.components().collect())
}

fn valid_personal_record(record: &PersonalVaultRecord) -> bool {
    record.scope == VaultPresentation::PerUser
        && !record.owner_sid.is_empty()
        && !record.container_identity.is_empty()
        && Path::new(&record.container_path).is_absolute()
        && record.created_by_session != 0
}

/// Kept local to the service: the renderer may display a SID, but only this
/// protected store decides whether it is structurally safe to persist as a
/// Vault owner identity.
fn valid_windows_sid(value: &str) -> bool {
    let parts = value.split('-').collect::<Vec<_>>();
    value.len() <= 184
        && (3..=18).contains(&parts.len())
        && parts.first() == Some(&"S")
        && parts.get(1) == Some(&"1")
        && parts[2..]
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

fn valid_pending_personal(pending: &PendingPersonalVault) -> bool {
    !pending.owner_sid.is_empty()
        && valid_creation_path(Path::new(&pending.container_path))
        && pending.created_by_session != 0
        && pending.client_pid != 0
        && pending.operation_id != 0
        && pending.reservation_nonce.len() == 32
        && pending.reservation_nonce.iter().any(|byte| *byte != 0)
        && pending.reserved_at > 0
        && pending.expires_at
            == pending
                .reserved_at
                .saturating_add(PERSONAL_CREATION_TTL_SECS)
}

fn valid_legacy_recovery(recovery: &LegacyRecoveryRecord) -> bool {
    valid_personal_record(&recovery.record)
        && !recovery.snapshots.is_empty()
        && recovery
            .snapshots
            .iter()
            .all(|snapshot| snapshot.path == Path::new(&recovery.record.container_path))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultAclPlan {
    /// Retained as a lexical companion of `container` for mount and legacy
    /// recovery planning. Fleet policy ACLs deliberately never modify this
    /// directory: a policy belongs to one container file, not to every file
    /// that happens to share its folder.
    pub parent: PathBuf,
    pub container: PathBuf,
    pub grants: Vec<ResolvedGrant>,
    /// Current direct users and explicitly selected groups eligible to mount.
    /// Generated group membership in an old token never confers access.
    pub authorization_grants: Vec<ResolvedGrant>,
    pub managed_groups: Vec<GroupMembershipPlan>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AclSnapshot {
    pub path: PathBuf,
    pub descriptor: Vec<u8>,
    pub dacl_protected: bool,
}

#[cfg(test)]
pub struct LegacyAclPreparation {
    container: PathBuf,
    identity: String,
    snapshots: Vec<AclSnapshot>,
    #[cfg(windows)]
    _lock: Option<std::fs::File>,
}

#[cfg(test)]
pub struct LegacyPersonalMountPreparation {
    record: PersonalVaultRecord,
    acl: LegacyAclPreparation,
}

/// An implementation must leave neither a broad inherited DACL nor an
/// unverified ACL behind.  A failed implementation returns a bounded error;
/// it must not report a successful policy apply.
pub trait AclApplier: Send + Sync {
    fn apply_and_verify(&self, plan: &VaultAclPlan) -> Result<(), VaultError>;
    fn snapshot(&self, plan: &VaultAclPlan) -> Result<Vec<AclSnapshot>, VaultError>;
    /// Capture the old DACL and its authorized identity as one operation.
    /// Production retains a no-delete lease until the policy operation ends.
    fn capture_policy_snapshot(
        &self,
        plan: &VaultAclPlan,
        expected_identity: &str,
    ) -> Result<PolicyAclSnapshotCapture, VaultError> {
        let snapshots = self.snapshot(plan)?;
        if snapshots
            .iter()
            .any(|snapshot| snapshot.path != plan.container)
        {
            return Err(VaultError::ContainerIdentity);
        }
        let identities = snapshots
            .iter()
            .map(|snapshot| (snapshot.path.clone(), expected_identity.to_owned()))
            .collect();
        Ok(PolicyAclSnapshotCapture {
            snapshots,
            identities,
            #[cfg(windows)]
            _pins: Vec::new(),
        })
    }
    fn restore(&self, snapshots: &[AclSnapshot]) -> Result<(), VaultError>;
    /// In-memory implementations model an atomic identity-bound restore.
    /// Windows overrides this to pin and verify the actual file object before
    /// applying its saved DACL, rather than reopening a reusable filename.
    fn restore_verified(
        &self,
        snapshots: &[AclSnapshot],
        _identities: &[(PathBuf, String)],
    ) -> Result<(), VaultError> {
        self.restore(snapshots)
    }
    /// Returning success from a Windows write is insufficient rollback proof.
    /// Implementations must read back every touched target, including targets
    /// introduced by the rejected edit. Unsupported verification fails closed.
    fn verify_restored(&self, _snapshots: &[AclSnapshot]) -> Result<(), VaultError> {
        Err(VaultError::AclReadback)
    }
    fn restore_legacy_recovery(
        &self,
        _record: &PersonalVaultRecord,
        snapshots: &[AclSnapshot],
    ) -> Result<(), VaultError> {
        self.restore(snapshots)
    }
    #[cfg(test)]
    fn inspect_legacy_personal(
        &self,
        _container: &Path,
        _caller_sid: &str,
        _caller_token: windows_sys::Win32::Foundation::HANDLE,
    ) -> Result<LegacyAclPreparation, VaultError> {
        Err(VaultError::AclReadback)
    }
    #[cfg(test)]
    fn apply_legacy_personal(
        &self,
        _preparation: &LegacyAclPreparation,
        _caller_sid: &str,
    ) -> Result<(), VaultError> {
        Err(VaultError::AclApply)
    }
    /// Verify and restrict surviving targets as one operation. Production
    /// holds each target open without delete sharing so a path cannot be
    /// swapped between identity/ACL verification and revocation.
    fn decommission_and_snapshot(
        &self,
        plan: &VaultAclPlan,
        _expected_container_identity: &str,
    ) -> Result<Vec<AclSnapshot>, VaultError> {
        let snapshots = self.snapshot(plan)?;
        let mut restricted = plan.clone();
        restricted.grants.clear();
        restricted.authorization_grants.clear();
        restricted.managed_groups.clear();
        self.apply_and_verify(&restricted)?;
        Ok(snapshots)
    }
    /// Personal containers inherit from arbitrary user-selected parents.  Only
    /// the container file is hardened; changing the parent would alter an
    /// unrelated folder such as D:\ for every account.
    fn apply_container_and_verify(
        &self,
        _container: &Path,
        _grants: &[ResolvedGrant],
    ) -> Result<(), VaultError> {
        Err(VaultError::AclApply)
    }
    /// Production implementations must compare protected DACL ACE identity,
    /// mask, order and count; a protected bit alone is not evidence.
    fn verify_exact(&self, plan: &VaultAclPlan) -> Result<(), VaultError> {
        if self
            .snapshot(plan)?
            .iter()
            .any(|snapshot| !snapshot.dacl_protected)
        {
            Err(VaultError::AclReadback)
        } else {
            Ok(())
        }
    }
}

pub struct PolicyAclSnapshotCapture {
    snapshots: Vec<AclSnapshot>,
    identities: Vec<(PathBuf, String)>,
    #[cfg(windows)]
    _pins: Vec<std::fs::File>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PersistedPolicy {
    policy: VaultAccessPolicy,
    resolved: Vec<ResolvedEntry>,
    applied_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolvedEntry {
    id: String,
    identity: String,
    grants: Vec<ResolvedGrantRecord>,
    #[serde(default)]
    authorization_grants: Vec<ResolvedGrantRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolvedGrantRecord {
    sid: String,
    access: VaultAccess,
}

fn policy_entry_plan_unchanged(
    active: Option<&PersistedPolicy>,
    policy: &VaultAccessPolicy,
    entry: &VaultAccessEntry,
    plan: &VaultAclPlan,
) -> bool {
    active.is_some_and(|active| {
        active.policy.entries.iter().any(|old| {
            policy
                .entries
                .iter()
                .any(|incoming| incoming == old && incoming.id == entry.id)
        }) && active.resolved.iter().any(|old| {
            old.id == entry.id
                && Some(old.identity.as_str()) == entry.container_identity.as_deref()
                && old
                    .grants
                    .iter()
                    .map(|grant| (&grant.sid, grant.access))
                    .eq(plan.grants.iter().map(|grant| (&grant.sid, grant.access)))
                && old
                    .authorization_grants
                    .iter()
                    .map(|grant| (&grant.sid, grant.access))
                    .eq(plan
                        .authorization_grants
                        .iter()
                        .map(|grant| (&grant.sid, grant.access)))
        })
    })
}

#[derive(Clone)]
struct PolicyRollbackCheckpoint {
    policy_bytes: Option<Vec<u8>>,
    directory_bytes: Option<Vec<u8>>,
}

struct PolicyRollbackCapture {
    checkpoint: Option<PolicyRollbackCheckpoint>,
    target_identities: Vec<(PathBuf, String)>,
}

struct PolicyRollbackRecovery {
    checkpoint: PolicyRollbackCheckpoint,
    snapshots: Vec<AclSnapshot>,
    group_snapshots: Vec<GroupMembershipSnapshot>,
    target_identities: Vec<(PathBuf, String)>,
}

struct State {
    active: Option<PersistedPolicy>,
    status: VaultPolicyStatus,
    personal: HashMap<String, PersonalVaultRecord>,
    personal_pending: HashMap<String, PendingPersonalVault>,
    legacy_recoveries: HashMap<String, LegacyRecoveryRecord>,
    personal_registry_healthy: bool,
    personal_names: display_name::PersonalVaultNames,
    hidden_parts: hidden_note::HiddenPartNotes,
    access_directory: VaultAccessDirectory,
    access_directory_healthy: bool,
    rollback_recovery: Option<PolicyRollbackRecovery>,
}

fn empty_access_directory() -> VaultAccessDirectory {
    VaultAccessDirectory {
        schema_version: VAULT_ACCESS_DIRECTORY_SCHEMA_VERSION,
        users: vec![],
        groups: vec![],
    }
}

fn valid_access_directory(directory: &VaultAccessDirectory) -> bool {
    if directory.schema_version != VAULT_ACCESS_DIRECTORY_SCHEMA_VERSION
        || directory.groups.len() > MAX_RECONCILE_GROUPS
        || directory.users.len() > MAX_RECONCILE_GROUP_MEMBERS
    {
        return false;
    }
    let mut user_sids = HashSet::new();
    if directory.users.iter().any(|user| {
        user.sid.trim().is_empty()
            || user.sid.len() > 184
            || !user
                .sid
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            || user.username.trim().is_empty()
            || user.username.len() > 256
            || user
                .display_name
                .as_ref()
                .is_some_and(|name| name.len() > 256)
            || !user_sids.insert(user.sid.to_ascii_lowercase())
    }) {
        return false;
    }
    let mut ids = HashSet::new();
    let mut local_groups = HashSet::new();
    directory.groups.iter().all(|group| {
        !group.id.trim().is_empty()
            && group.id.len() <= 128
            && group
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            && ids.insert(group.id.to_ascii_lowercase())
            && !group.name.trim().is_empty()
            && group.name.len() <= 128
            && valid_admin_group_name(&group.local_group)
            && local_groups.insert(group.local_group.to_ascii_lowercase())
            && group.member_sids.len() <= MAX_RECONCILE_GROUP_MEMBERS
            && {
                let mut members = HashSet::new();
                group.member_sids.iter().all(|sid| {
                    user_sids.contains(&sid.to_ascii_lowercase())
                        && members.insert(sid.to_ascii_lowercase())
                })
            }
    })
}

/// A Fleet access-control group is service-owned membership data, not a
/// durable authorization token.  Windows only refreshes a user's local-group
/// SIDs when that user signs in, so using its group SID directly in a Vault
/// DACL would leave a removed, already-signed-in user authorized until their
/// next logon.  Expand only groups from the protected access directory into
/// their current individual members when creating a Vault access plan.
fn access_directory_group_members<'a>(
    directory: &'a VaultAccessDirectory,
    principal_name: &str,
) -> Option<&'a [String]> {
    let local_name = principal_name.rsplit('\\').next().unwrap_or(principal_name);
    directory
        .groups
        .iter()
        .find(|group| group.local_group.eq_ignore_ascii_case(local_name))
        .map(|group| group.member_sids.as_slice())
}

fn fleet_group_member_sids<'a>(
    entry: &VaultAccessEntry,
    directory: &'a VaultAccessDirectory,
) -> Option<HashSet<&'a str>> {
    if entry.mount.presentation != VaultPresentation::Machine {
        return None;
    }
    let groups = std::iter::once(entry.owner_account.as_str())
        .chain(
            entry
                .grants
                .iter()
                .map(|grant| grant.principal_name.as_str()),
        )
        .filter_map(|name| access_directory_group_members(directory, name))
        .collect::<Vec<_>>();
    (!groups.is_empty()).then(|| groups.into_iter().flatten().map(String::as_str).collect())
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyRecoveryRecord {
    record: PersonalVaultRecord,
    snapshots: Vec<AclSnapshot>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingPersonalVault {
    container_path: String,
    owner_sid: String,
    created_by_session: u32,
    #[serde(default)]
    client_pid: u32,
    #[serde(default)]
    authentication_id_high: u32,
    #[serde(default)]
    authentication_id_low: i32,
    #[serde(default)]
    operation_id: u64,
    #[serde(default)]
    reservation_nonce: Vec<u8>,
    #[serde(default)]
    reserved_at: i64,
    #[serde(default)]
    expires_at: i64,
    #[serde(default)]
    lifecycle: PersonalCreationLifecycle,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PersonalCreationLifecycle {
    #[default]
    Reserved,
    BrokerCreated {
        container_identity: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PersonalVaultRegistry {
    #[serde(default)]
    records: Vec<PersonalVaultRecord>,
    #[serde(default)]
    pending: Vec<PendingPersonalVault>,
    #[serde(default)]
    legacy_recoveries: Vec<LegacyRecoveryRecord>,
}

fn personal_registry_bytes(
    records: &HashMap<String, PersonalVaultRecord>,
    pending: &HashMap<String, PendingPersonalVault>,
    legacy_recoveries: &HashMap<String, LegacyRecoveryRecord>,
) -> Result<Vec<u8>, VaultError> {
    serde_json::to_vec(&PersonalVaultRegistry {
        records: records.values().cloned().collect(),
        pending: pending.values().cloned().collect(),
        legacy_recoveries: legacy_recoveries.values().cloned().collect(),
    })
    .map_err(|_| VaultError::Persistence)
}

#[derive(Clone)]
pub struct PersonalCreationReservation {
    normalized_path: String,
    owner_sid: String,
    created_by_session: u32,
    client_pid: u32,
    authentication_id: (u32, i32),
    operation_id: u64,
    reservation_nonce: [u8; 32],
}

impl PersonalCreationReservation {
    pub fn normalized_path(&self) -> &str {
        &self.normalized_path
    }
}

pub(crate) struct PersonalCreationCaller<'a> {
    pub owner_sid: &'a str,
    pub session_id: u32,
    pub client_pid: u32,
    pub authentication_id: (u32, i32),
}

fn reservation_matches_without_time(
    pending: &PendingPersonalVault,
    reservation: &PersonalCreationReservation,
) -> bool {
    pending.container_path == reservation.normalized_path
        && pending.owner_sid == reservation.owner_sid
        && pending.created_by_session == reservation.created_by_session
        && pending.client_pid == reservation.client_pid
        && pending.authentication_id_high == reservation.authentication_id.0
        && pending.authentication_id_low == reservation.authentication_id.1
        && pending.operation_id == reservation.operation_id
        && pending.reservation_nonce.as_slice() == reservation.reservation_nonce.as_slice()
}

fn reservation_matches(
    pending: &PendingPersonalVault,
    reservation: &PersonalCreationReservation,
    now: i64,
) -> bool {
    now >= pending.reserved_at
        && now < pending.expires_at
        && reservation_matches_without_time(pending, reservation)
}

pub(crate) fn unix_time_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

pub struct VaultAccessStore {
    fs: Box<dyn VaultFs>,
    principals: Box<dyn PrincipalResolver>,
    acls: Box<dyn AclApplier>,
    groups: Box<dyn LocalGroupReconciler>,
    path: PathBuf,
    personal_path: PathBuf,
    access_directory_path: PathBuf,
    state: Mutex<State>,
}

/// Bounded personal-container registration state for the authenticated caller.
/// It deliberately reveals no owner SID, ACL, or credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonalVaultRegistrationState {
    CallerOwned,
    RegisteredElsewhere,
    IdentityChanged,
    Unregistered,
}

/// The service-owned decision for an ordinary file picked in Secure Storage.
/// A managed file never falls through to the ordinary path: its resolved
/// policy identity remains the authorization boundary. All other files use a
/// short-lived per-user record and rely on normal Windows file access plus the
/// container credentials; selecting one does not create an ownership policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectedContainerMountRoute {
    Managed { entry_id: String },
    Unmanaged { record: PersonalVaultRecord },
}

/// The service-resolved container a password change may rewrite. A policy
/// Vault names its entry so the caller's grant is checked against it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordChangeTarget {
    pub container_path: String,
    pub container_identity: String,
    pub entry_id: Option<String>,
    pub caller_owns_entry: bool,
}

impl VaultAccessStore {
    #[cfg_attr(windows, allow(dead_code))]
    pub fn open(
        fs: Box<dyn VaultFs>,
        principals: Box<dyn PrincipalResolver>,
        acls: Box<dyn AclApplier>,
        dir: PathBuf,
    ) -> Self {
        Self::open_with_groups(
            fs,
            principals,
            acls,
            Box::new(NoopLocalGroupReconciler),
            dir,
        )
    }

    pub fn open_with_groups(
        fs: Box<dyn VaultFs>,
        principals: Box<dyn PrincipalResolver>,
        acls: Box<dyn AclApplier>,
        groups: Box<dyn LocalGroupReconciler>,
        dir: PathBuf,
    ) -> Self {
        Self {
            fs,
            principals,
            acls,
            groups,
            path: dir.join(POLICY_FILE),
            personal_path: dir.join(PERSONAL_VAULTS_FILE),
            access_directory_path: dir.join(ACCESS_DIRECTORY_FILE),
            state: Mutex::new(State {
                active: None,
                status: empty_status(),
                personal: HashMap::new(),
                personal_pending: HashMap::new(),
                legacy_recoveries: HashMap::new(),
                personal_registry_healthy: true,
                personal_names: display_name::PersonalVaultNames::default(),
                hidden_parts: hidden_note::HiddenPartNotes::default(),
                access_directory: empty_access_directory(),
                access_directory_healthy: true,
                rollback_recovery: None,
            }),
        }
    }

    #[cfg_attr(windows, allow(dead_code))]
    pub fn load_at_startup(&self) {
        self.load_at_startup_after_mount_cleanup(&HashSet::new());
    }

    pub fn load_at_startup_after_mount_cleanup(
        &self,
        recovered_mount_identities: &HashSet<String>,
    ) {
        self.load_access_directory_at_startup();
        self.load_personal_names_at_startup();
        self.load_hidden_parts_at_startup();
        let mut loaded: Option<PersistedPolicy> = self
            .fs
            .read(&self.path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        let revalidated: Result<Option<()>, VaultError> = loaded
            .as_mut()
            .filter(|policy| policy.policy.schema_version == VAULT_ACCESS_SCHEMA_VERSION)
            .map(|policy| {
                // Older records may predate canonical existing-container
                // paths. Rewrite only after the same identity/ACL readback
                // succeeds, so startup never turns an unreadable path into a
                // misleadingly healthy policy.
                let normalized = self.normalize_policy_paths(&mut policy.policy)?;
                let migrated = self.migrate_authorization_grants(policy)?;
                let owner_migrated = self.migrate_primary_owner_sids(policy)?;
                self.revalidate_persisted_policy(policy)?;
                if normalized || migrated || owner_migrated {
                    let bytes = serde_json::to_vec(policy).map_err(|_| VaultError::Persistence)?;
                    self.fs
                        .atomic_write(&self.path, &bytes)
                        .map_err(|_| VaultError::Persistence)?;
                }
                Ok(())
            })
            .transpose();
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        match loaded {
            Some(policy) if revalidated == Ok(Some(())) => {
                state.status = status_for(
                    &policy,
                    VaultValidationState::Current,
                    VaultEntryResult::Applied,
                );
                state.active = Some(policy);
            }
            Some(policy) => {
                let failure = revalidated
                    .as_ref()
                    .err()
                    .map(startup_validation_result)
                    // A malformed persisted record has no safe, specific
                    // entry diagnosis. Keep the conservative ACL wording in
                    // that defensive fallback rather than claiming a file is
                    // missing when it may not be.
                    .unwrap_or(VaultEntryResult::AclReadbackFailed);
                state.status = status_for(&policy, VaultValidationState::Degraded, failure);
                state.active = Some(policy);
            }
            None => {}
        }
        drop(state);
        let bytes = match self.fs.read(&self.personal_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => {
                self.state
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .personal_registry_healthy = false;
                return;
            }
        };
        let registry = serde_json::from_slice::<PersonalVaultRegistry>(&bytes).or_else(|_| {
            serde_json::from_slice::<Vec<PersonalVaultRecord>>(&bytes).map(|records| {
                PersonalVaultRegistry {
                    records,
                    pending: vec![],
                    legacy_recoveries: vec![],
                }
            })
        });
        let Ok(registry) = registry else {
            self.state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .personal_registry_healthy = false;
            return;
        };
        let recovery_count = registry.legacy_recoveries.len();
        let mut recovery_keys = HashSet::new();
        if registry.legacy_recoveries.iter().any(|recovery| {
            !valid_legacy_recovery(recovery)
                || !recovery_keys.insert(personal_key(&recovery.record.container_path))
        }) {
            // A recovery journal is security state, not best-effort cache data.
            // Never silently discard or rewrite a semantically invalid or
            // duplicate record: preserve the bytes for diagnosis and block
            // personal-vault operations until an operator repairs the state.
            self.state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .personal_registry_healthy = false;
            return;
        }
        let mut legacy_recoveries = registry
            .legacy_recoveries
            .into_iter()
            .map(|recovery| (personal_key(&recovery.record.container_path), recovery))
            .collect::<HashMap<_, _>>();
        legacy_recoveries.retain(|_, recovery| {
            !recovered_mount_identities.contains(&recovery.record.container_identity)
                || self
                    .acls
                    .restore_legacy_recovery(&recovery.record, &recovery.snapshots)
                    .is_err()
        });
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        state.personal = registry
            .records
            .into_iter()
            .filter(valid_personal_record)
            .map(|record| (personal_key(&record.container_path), record))
            .collect();
        state.personal_pending = registry
            .pending
            .into_iter()
            .filter(valid_pending_personal)
            .filter(|pending| pending.expires_at > unix_time_seconds())
            .filter(|pending| {
                !state
                    .personal
                    .contains_key(&personal_key(&pending.container_path))
            })
            .map(|pending| (personal_key(&pending.container_path), pending))
            .collect();
        state.legacy_recoveries = legacy_recoveries;
        state.personal_registry_healthy = state.legacy_recoveries.is_empty();
        if recovery_count != 0
            && self
                .persist_personal(
                    &state.personal,
                    &state.personal_pending,
                    &state.legacy_recoveries,
                )
                .is_err()
        {
            state.personal_registry_healthy = false;
        }
    }

    /// Loads the reusable Fleet access directory separately from any Vault
    /// policy. A malformed protected record is never replaced with an empty
    /// directory: that would make durable groups appear deleted. Instead the
    /// access-directory APIs fail closed until an administrator repairs it.
    fn load_access_directory_at_startup(&self) {
        let loaded = match self.fs.read(&self.access_directory_path) {
            Ok(bytes) => serde_json::from_slice::<VaultAccessDirectory>(&bytes)
                .ok()
                .filter(valid_access_directory),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Some(empty_access_directory())
            }
            Err(_) => None,
        };
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        match loaded {
            Some(directory) => {
                state.access_directory = directory;
                state.access_directory_healthy = true;
            }
            None => state.access_directory_healthy = false,
        }
    }

    /// Returns the protected, service-owned source of truth for the Access
    /// control tab. The caller's pipe authorization keeps account SIDs and
    /// membership data from leaking to ordinary Vault users.
    pub fn access_directory(&self) -> Result<VaultAccessDirectory, VaultError> {
        let state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        if !state.access_directory_healthy {
            return Err(VaultError::Persistence);
        }
        Ok(state.access_directory.clone())
    }

    /// Durably save the directory before reconciling Windows local groups.
    /// A per-group reconcile error remains visible in the result, but does not
    /// discard the administrator's durable configuration. On the next save
    /// it is retried from that configuration rather than browser storage.
    #[cfg(test)]
    pub fn save_access_directory(
        &self,
        directory: VaultAccessDirectory,
    ) -> Result<
        (
            VaultAccessDirectory,
            Vec<wincmd_shared::vault_access::VaultAccessGroupResult>,
        ),
        VaultError,
    > {
        self.save_access_directory_before_change(directory, || Ok(()))
    }

    /// Internal directory reconciliation seam. Pipe callers must use the
    /// authenticated save path, which rejects changes while Vaults are mounted.
    #[cfg(test)]
    pub fn save_access_directory_before_change<F>(
        &self,
        directory: VaultAccessDirectory,
        before_change: F,
    ) -> Result<
        (
            VaultAccessDirectory,
            Vec<wincmd_shared::vault_access::VaultAccessGroupResult>,
        ),
        VaultError,
    >
    where
        F: FnMut() -> Result<(), VaultError>,
    {
        if !valid_access_directory(&directory) {
            return Err(VaultError::Validation);
        }
        let bytes = serde_json::to_vec(&directory).map_err(|_| VaultError::Persistence)?;
        {
            let mut state = self.state.lock().map_err(|_| VaultError::Persistence)?;
            self.fs
                .atomic_write(&self.access_directory_path, &bytes)
                .map_err(|_| VaultError::Persistence)?;
            state.access_directory = directory.clone();
            state.access_directory_healthy = true;
        }
        let requests = directory
            .groups
            .iter()
            .map(|group| wincmd_shared::vault_access::VaultAccessGroupInput {
                local_group: group.local_group.clone(),
                member_sids: group.member_sids.clone(),
            })
            .collect::<Vec<_>>();
        let results = self.reconcile_access_groups_before_change(&requests, before_change)?;
        Ok((directory, results))
    }

    /// Reserves durable service-owned registration before the caller-session
    /// engine is allowed to create the file. This prevents a later ACL or
    /// persistence failure from leaving an untracked container behind.
    #[cfg(test)]
    pub fn begin_personal_registration(
        &self,
        container_path: &str,
        caller: PersonalCreationCaller<'_>,
        operation_id: u64,
        now: i64,
    ) -> Result<PersonalCreationReservation, VaultError> {
        if caller.owner_sid.is_empty()
            || caller.session_id == 0
            || caller.client_pid == 0
            || operation_id == 0
            || now <= 0
            || !valid_creation_path(Path::new(container_path))
        {
            return Err(VaultError::Validation);
        }
        if !self
            .state
            .lock()
            .map_err(|_| VaultError::Persistence)?
            .personal_registry_healthy
        {
            return Err(VaultError::Persistence);
        }
        let normalized = self
            .fs
            .normalize_personal_creation_path(Path::new(container_path))?;
        if !valid_creation_path(&normalized) {
            return Err(VaultError::Validation);
        }
        // The ordinary, non-brokered entry point is retained for tests and
        // callers that deliberately run as the destination owner.
        if self.fs.personal_creation_target_exists(&normalized)? {
            return Err(VaultError::PersonalTargetExists);
        }
        self.reserve_personal_registration(normalized, caller, operation_id, now)
    }

    /// Reserve a file-container name using the authenticated interactive
    /// user's filesystem access. A selected folder can be intentionally
    /// private to that user; checking it as SYSTEM would reject a safe new
    /// filename before the caller-session formatter is even invoked.
    #[cfg(windows)]
    pub fn begin_personal_registration_as_caller(
        &self,
        container_path: &str,
        caller: PersonalCreationCaller<'_>,
        caller_token: windows_sys::Win32::Foundation::HANDLE,
        operation_id: u64,
        now: i64,
    ) -> Result<PersonalCreationReservation, VaultError> {
        if caller.owner_sid.is_empty()
            || caller.session_id == 0
            || caller.client_pid == 0
            || operation_id == 0
            || now <= 0
            || !valid_creation_path(Path::new(container_path))
        {
            return Err(VaultError::Validation);
        }
        let normalized = with_caller_impersonation(caller_token, || {
            let normalized = self
                .fs
                .normalize_personal_creation_path(Path::new(container_path))?;
            if !valid_creation_path(&normalized) {
                return Err(VaultError::Validation);
            }
            if self.fs.personal_creation_target_exists(&normalized)? {
                return Err(VaultError::PersonalTargetExists);
            }
            Ok(normalized)
        })?;
        self.reserve_personal_registration(normalized, caller, operation_id, now)
    }

    fn reserve_personal_registration(
        &self,
        normalized: PathBuf,
        caller: PersonalCreationCaller<'_>,
        operation_id: u64,
        now: i64,
    ) -> Result<PersonalCreationReservation, VaultError> {
        // The caller-owned missing-target observation was completed before
        // this durable reservation. A completed personal record reserves the
        // identity of the file it created, not its filename forever: if the
        // file was deleted, the original owner may reuse the name.
        let normalized_path = normalized.to_string_lossy().into_owned();
        let mut reservation_nonce = [0u8; 32];
        SysRng
            .try_fill_bytes(&mut reservation_nonce)
            .map_err(|_| VaultError::Persistence)?;
        let pending = PendingPersonalVault {
            container_path: normalized_path.clone(),
            owner_sid: caller.owner_sid.to_string(),
            created_by_session: caller.session_id,
            client_pid: caller.client_pid,
            authentication_id_high: caller.authentication_id.0,
            authentication_id_low: caller.authentication_id.1,
            operation_id,
            reservation_nonce: reservation_nonce.to_vec(),
            reserved_at: now,
            expires_at: now.saturating_add(PERSONAL_CREATION_TTL_SECS),
            lifecycle: PersonalCreationLifecycle::Reserved,
        };
        let mut state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        if state
            .active
            .as_ref()
            .is_some_and(|active| active_policy_claims_creation_path(active, &normalized))
        {
            return Err(VaultError::PolicyPathReserved);
        }
        let key = personal_key(&pending.container_path);
        // A recovery journal can still need to restore ACL state.  It is not
        // a stale-name cache, so creation must never discard it merely
        // because the target currently does not exist.
        if contains_personal_key(&state.legacy_recoveries, &key) {
            return Err(VaultError::Validation);
        }
        // A registry written by an older release may use either DOS or
        // verbatim spelling.  Reclaim exactly one completed record only when
        // the filesystem probe above proved that its target is gone.  Two
        // matching entries are ambiguous persisted state and remain blocked
        // rather than silently choosing which ownership record to discard.
        let matching_record_keys = [key.clone(), personal_key_alias(&key)]
            .into_iter()
            .filter(|candidate| state.personal.contains_key(candidate))
            .collect::<Vec<_>>();
        if matching_record_keys.len() > 1 {
            return Err(VaultError::Validation);
        }
        if [&key, &personal_key_alias(&key)].iter().any(|candidate| {
            state
                .personal_pending
                .get(*candidate)
                .is_some_and(|existing| existing.expires_at > now)
        }) {
            return Err(VaultError::Validation);
        }
        if state.personal_pending.values().any(|existing| {
            existing.expires_at > now
                && existing.owner_sid == caller.owner_sid
                && existing.created_by_session == caller.session_id
                && existing.client_pid == caller.client_pid
                && existing.authentication_id_high == caller.authentication_id.0
                && existing.authentication_id_low == caller.authentication_id.1
                && existing.operation_id == operation_id
        }) {
            return Err(VaultError::Validation);
        }
        let reclaimed_record = matching_record_keys.first().and_then(|candidate| {
            state
                .personal
                .remove(candidate)
                .map(|record| (candidate.clone(), record))
        });
        state.personal_pending.remove(&key);
        state.personal_pending.remove(&personal_key_alias(&key));
        state.personal_pending.insert(key.clone(), pending);
        if self
            .persist_personal(
                &state.personal,
                &state.personal_pending,
                &state.legacy_recoveries,
            )
            .is_err()
        {
            state.personal_pending.remove(&key);
            if let Some((record_key, record)) = reclaimed_record {
                // The registry write did not commit, so preserve the prior
                // durable ownership state in memory as well.
                state.personal.insert(record_key, record);
            }
            return Err(VaultError::Persistence);
        }
        Ok(PersonalCreationReservation {
            normalized_path,
            owner_sid: caller.owner_sid.to_string(),
            created_by_session: caller.session_id,
            client_pid: caller.client_pid,
            authentication_id: caller.authentication_id,
            operation_id,
            reservation_nonce,
        })
    }

    #[cfg(test)]
    pub fn record_personal_broker_completion(
        &self,
        reservation: &PersonalCreationReservation,
        broker_path: &str,
        now: i64,
    ) -> Result<(), VaultError> {
        let normalized_broker_path = self
            .fs
            .normalize_personal_creation_path(Path::new(broker_path))?;
        if personal_key(&normalized_broker_path.to_string_lossy())
            != personal_key(&reservation.normalized_path)
        {
            return Err(VaultError::Validation);
        }
        let container = PathBuf::from(&reservation.normalized_path);
        let identity = self.fs.personal_creation_target_identity(&container)?;
        self.record_personal_broker_completion_with_identity(reservation, identity, now)
    }

    /// The formatter deliberately runs in the interactive caller's session.
    /// A selected parent directory may grant that user access without granting
    /// SYSTEM inherited access to the newly-created file.  Bind its identity
    /// through the authenticated caller token before hardening the DACL.
    #[cfg(windows)]
    pub fn record_personal_broker_completion_as_caller(
        &self,
        reservation: &PersonalCreationReservation,
        broker_path: &str,
        caller_token: windows_sys::Win32::Foundation::HANDLE,
        now: i64,
    ) -> Result<(), VaultError> {
        let container = PathBuf::from(&reservation.normalized_path);
        let identity = with_caller_impersonation(caller_token, || {
            // The formatter and this validation must observe the selected
            // path under the same authenticated user.  The parent directory
            // may be intentionally private to that user, in which case a
            // SYSTEM canonicalization would fail even though the formatter
            // has just created the requested file safely.
            let normalized_broker_path = self
                .fs
                .normalize_personal_creation_path(Path::new(broker_path))?;
            if personal_key(&normalized_broker_path.to_string_lossy())
                != personal_key(&reservation.normalized_path)
            {
                return Err(VaultError::Validation);
            }
            self.fs.personal_creation_target_identity(&container)
        })?;
        self.record_personal_broker_completion_with_identity(reservation, identity, now)
    }

    fn record_personal_broker_completion_with_identity(
        &self,
        reservation: &PersonalCreationReservation,
        identity: String,
        now: i64,
    ) -> Result<(), VaultError> {
        let key = personal_key(&reservation.normalized_path);
        let mut state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        let pending = state
            .personal_pending
            .get_mut(&key)
            .ok_or(VaultError::Validation)?;
        if !reservation_matches(pending, reservation, now)
            || pending.lifecycle != PersonalCreationLifecycle::Reserved
        {
            return Err(VaultError::Validation);
        }
        pending.lifecycle = PersonalCreationLifecycle::BrokerCreated {
            container_identity: identity,
        };
        if self
            .persist_personal(
                &state.personal,
                &state.personal_pending,
                &state.legacy_recoveries,
            )
            .is_err()
        {
            if let Some(pending) = state.personal_pending.get_mut(&key) {
                pending.lifecycle = PersonalCreationLifecycle::Reserved;
            }
            return Err(VaultError::Persistence);
        }
        Ok(())
    }

    /// Promotes only the exact live reservation whose broker-created file was
    /// identity-bound by [`record_personal_broker_completion`].
    #[cfg(test)]
    pub fn complete_personal_registration(
        &self,
        reservation: &PersonalCreationReservation,
        now: i64,
    ) -> Result<PersonalVaultRecord, VaultError> {
        let key = personal_key(&reservation.normalized_path);
        let mut state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        let pending = state
            .personal_pending
            .get(&key)
            .cloned()
            .ok_or(VaultError::Validation)?;
        if !reservation_matches(&pending, reservation, now) {
            return Err(VaultError::Validation);
        }
        let PersonalCreationLifecycle::BrokerCreated { container_identity } = &pending.lifecycle
        else {
            return Err(VaultError::Validation);
        };
        let container = PathBuf::from(&pending.container_path);
        if self.fs.personal_creation_target_identity(&container)? != *container_identity {
            return Err(VaultError::ContainerIdentity);
        }
        let grants = vec![ResolvedGrant {
            sid: pending.owner_sid.clone(),
            access: VaultAccess::Write,
        }];
        let acl_plan = VaultAclPlan {
            parent: container
                .parent()
                .ok_or(VaultError::Validation)?
                .to_path_buf(),
            container: container.clone(),
            grants: grants.clone(),
            authorization_grants: Vec::new(),
            managed_groups: Vec::new(),
        };
        let snapshots = self.acls.snapshot(&acl_plan)?;
        if let Err(error) = self.acls.apply_container_and_verify(&container, &grants) {
            let _ = self.acls.restore(&snapshots);
            return Err(error);
        }
        if self
            .fs
            .personal_creation_target_identity(&container)
            .ok()
            .as_deref()
            != Some(container_identity.as_str())
        {
            let _ = self.acls.restore(&snapshots);
            return Err(VaultError::ContainerIdentity);
        }
        let record = PersonalVaultRecord {
            container_path: pending.container_path.clone(),
            container_identity: container_identity.clone(),
            owner_sid: pending.owner_sid.clone(),
            scope: VaultPresentation::PerUser,
            created_by_session: pending.created_by_session,
            syncthing_opt_in: Some(false),
        };
        state.personal_pending.remove(&key);
        state.personal.insert(key.clone(), record.clone());
        if self
            .persist_personal(
                &state.personal,
                &state.personal_pending,
                &state.legacy_recoveries,
            )
            .is_err()
        {
            state.personal.remove(&key);
            state.personal_pending.insert(key, pending);
            let _ = self.acls.restore(&snapshots);
            return Err(VaultError::Persistence);
        }
        Ok(record)
    }

    /// Finish the first ACL transition under the authenticated creator when
    /// the parent grants only that user inherited permissions.  Immediately
    /// afterwards SYSTEM re-reads the identity and exact ACL, so this does
    /// not weaken the service-owned final state.
    #[cfg(windows)]
    pub fn complete_personal_registration_as_caller(
        &self,
        reservation: &PersonalCreationReservation,
        caller_token: windows_sys::Win32::Foundation::HANDLE,
        now: i64,
    ) -> Result<PersonalVaultRecord, VaultError> {
        let key = personal_key(&reservation.normalized_path);
        let mut state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        let pending = state
            .personal_pending
            .get(&key)
            .cloned()
            .ok_or(VaultError::Validation)?;
        if !reservation_matches(&pending, reservation, now) {
            return Err(VaultError::Validation);
        }
        let PersonalCreationLifecycle::BrokerCreated { container_identity } = &pending.lifecycle
        else {
            return Err(VaultError::Validation);
        };
        let container = PathBuf::from(&pending.container_path);
        let grants = vec![ResolvedGrant {
            sid: pending.owner_sid.clone(),
            access: VaultAccess::Write,
        }];
        let acl_plan = VaultAclPlan {
            parent: container
                .parent()
                .ok_or(VaultError::Validation)?
                .to_path_buf(),
            container: container.clone(),
            grants: grants.clone(),
            authorization_grants: Vec::new(),
            managed_groups: Vec::new(),
        };
        let snapshots = with_caller_impersonation(caller_token, || self.acls.snapshot(&acl_plan))?;
        if let Err(error) = with_caller_impersonation(caller_token, || {
            self.acls.apply_container_and_verify(&container, &grants)
        }) {
            let _ = with_caller_impersonation(caller_token, || self.acls.restore(&snapshots));
            return Err(error);
        }
        // The new protected ACL must now make the same checks succeed as SYSTEM.
        if self
            .fs
            .personal_creation_target_identity(&container)
            .ok()
            .as_deref()
            != Some(container_identity.as_str())
        {
            let _ = self.acls.restore(&snapshots);
            return Err(VaultError::ContainerIdentity);
        }
        if verify_one_acl(&container, &grants).is_err() {
            let _ = self.acls.restore(&snapshots);
            return Err(VaultError::AclReadback);
        }
        let record = PersonalVaultRecord {
            container_path: pending.container_path.clone(),
            container_identity: container_identity.clone(),
            owner_sid: pending.owner_sid.clone(),
            scope: VaultPresentation::PerUser,
            created_by_session: pending.created_by_session,
            syncthing_opt_in: Some(false),
        };
        state.personal_pending.remove(&key);
        state.personal.insert(key.clone(), record.clone());
        if self
            .persist_personal(
                &state.personal,
                &state.personal_pending,
                &state.legacy_recoveries,
            )
            .is_err()
        {
            state.personal.remove(&key);
            state.personal_pending.insert(key, pending);
            let _ = self.acls.restore(&snapshots);
            return Err(VaultError::Persistence);
        }
        Ok(record)
    }

    pub fn cancel_personal_registration(&self, reservation: &PersonalCreationReservation) {
        let key = personal_key(&reservation.normalized_path);
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let Some(pending) = state.personal_pending.get(&key) else {
            return;
        };
        if !reservation_matches_without_time(pending, reservation) {
            return;
        }
        let pending = state.personal_pending.remove(&key);
        if self
            .persist_personal(
                &state.personal,
                &state.personal_pending,
                &state.legacy_recoveries,
            )
            .is_err()
        {
            if let Some(pending) = pending {
                state.personal_pending.insert(key, pending);
            }
        }
    }

    /// Resolve persisted DOS, verbatim and short-name paths through the same
    /// filesystem normalization as requests. Ambiguous aliases fail closed.
    fn personal_record_for_path(
        &self,
        container_path: &str,
    ) -> Result<Option<PersonalVaultRecord>, VaultError> {
        let normalized = self
            .fs
            .normalize_personal_creation_path(Path::new(container_path))?;
        let normalized_key = personal_key(&normalized.to_string_lossy());
        let requested_key = personal_key(container_path);
        let state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        if !state.personal_registry_healthy {
            return Err(VaultError::Persistence);
        }
        let mut found = None;
        for (key, record) in &state.personal {
            let direct = key == &normalized_key
                || key == &requested_key
                || key == &personal_key_alias(&normalized_key)
                || key == &personal_key_alias(&requested_key);
            // Expanding an 8.3 parent or a junction requires filesystem
            // normalization, not just removal of the verbatim prefix.
            let alias = || {
                self.fs
                    .normalize_personal_creation_path(Path::new(&record.container_path))
                    .map(|path| personal_key(&path.to_string_lossy()) == normalized_key)
                    .unwrap_or(false)
            };
            if direct || alias() {
                if found.is_some() {
                    return Err(VaultError::Persistence);
                }
                found = Some(record.clone());
            }
        }
        Ok(found)
    }

    /// Returns only a caller-owned, identity-stable personal container. The
    /// service never accepts an owner SID or scope supplied by the renderer.
    #[cfg(test)]
    pub fn personal_for_owner(
        &self,
        container_path: &str,
        caller_sid: &str,
    ) -> Result<Option<PersonalVaultRecord>, VaultError> {
        let record = self.personal_record_for_path(container_path)?;
        let Some(record) = record else {
            return Ok(None);
        };
        if record.owner_sid != caller_sid || record.scope != VaultPresentation::PerUser {
            return Ok(None);
        }
        let identity = self
            .fs
            .stable_file_identity(Path::new(&record.container_path))?;
        Ok((identity == record.container_identity).then_some(record))
    }

    /// Diagnose why a caller-selected personal container cannot proceed to a
    /// mount. This is read-only and bounded so the UI/support path can
    /// distinguish a lost registration from an intentionally different owner.
    pub fn personal_registration_state(
        &self,
        container_path: &str,
        caller_sid: &str,
    ) -> Result<PersonalVaultRegistrationState, VaultError> {
        let record = self.personal_record_for_path(container_path)?;
        let Some(record) = record else {
            return Ok(PersonalVaultRegistrationState::Unregistered);
        };
        if record.owner_sid != caller_sid || record.scope != VaultPresentation::PerUser {
            return Ok(PersonalVaultRegistrationState::RegisteredElsewhere);
        }
        let identity = self
            .fs
            .stable_file_identity(Path::new(&record.container_path))?;
        Ok(if identity == record.container_identity {
            PersonalVaultRegistrationState::CallerOwned
        } else {
            PersonalVaultRegistrationState::IdentityChanged
        })
    }

    /// Reads consent only for the exact registered container identity owned by
    /// the caller. A missing value belongs to a record created before consent
    /// was introduced and is lifecycle-recovery-only.
    pub(crate) fn personal_syncthing_opt_in(
        &self,
        container_path: &str,
        container_identity: &str,
        owner_sid: &str,
    ) -> Result<Option<bool>, VaultError> {
        let state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        if !state.personal_registry_healthy {
            return Err(VaultError::Persistence);
        }
        let record = state
            .personal
            .values()
            .find(|record| record.container_path == container_path)
            .ok_or(VaultError::Forbidden)?;
        if record.container_identity != container_identity || record.owner_sid != owner_sid {
            return Err(VaultError::Forbidden);
        }
        Ok(record.syncthing_opt_in)
    }

    /// Makes standalone Syncthing consent durable before any private helper
    /// work. The caller facts come from the active service-owned mount, never
    /// from the renderer.
    pub(crate) fn set_personal_syncthing_opt_in(
        &self,
        container_path: &str,
        container_identity: &str,
        owner_sid: &str,
        opt_in: Option<bool>,
    ) -> Result<(), VaultError> {
        let mut state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        if !state.personal_registry_healthy {
            return Err(VaultError::Persistence);
        }
        let key = state
            .personal
            .iter()
            .find_map(|(key, record)| {
                (record.container_path == container_path).then(|| key.clone())
            })
            .ok_or(VaultError::Forbidden)?;
        let original = state
            .personal
            .get(&key)
            .cloned()
            .ok_or(VaultError::Persistence)?;
        if original.container_identity != container_identity || original.owner_sid != owner_sid {
            return Err(VaultError::Forbidden);
        }
        let mut updated = original.clone();
        updated.syncthing_opt_in = opt_in;
        state.personal.insert(key.clone(), updated);
        if self
            .persist_personal(
                &state.personal,
                &state.personal_pending,
                &state.legacy_recoveries,
            )
            .is_err()
        {
            state.personal.insert(key, original);
            return Err(VaultError::Persistence);
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn insert_personal_record_for_test(&self, record: PersonalVaultRecord) {
        self.state
            .lock()
            .unwrap()
            .personal
            .insert(personal_key(&record.container_path), record);
    }

    /// Classify an ordinary picker selection before any personal ownership
    /// lookup. Native VeraCrypt partition paths are always unmanaged device
    /// targets because Fleet Vault permissions apply only to filesystem
    /// container files. For files, a current policy wins by normalized path
    /// *and* stable file identity, so an old personal record cannot block an
    /// unmanaged file and a replaced policy container cannot bypass its policy.
    pub fn selected_container_mount_route(
        &self,
        container_path: &str,
        caller_sid: &str,
        caller_session: u32,
    ) -> Result<SelectedContainerMountRoute, VaultError> {
        if caller_sid.is_empty() || caller_session == 0 {
            return Err(VaultError::Validation);
        }

        // A VeraCrypt partition/device selection is not a file container.
        // Fleet Vault permissions are file-ACL policy and cannot govern an NT
        // device namespace target. Trying to normalize/stable-file-identify
        // \\Device\\HarddiskN\\PartitionN turns a normal external encrypted
        // partition into a misleading "vault_policy_unavailable" failure.
        //
        // Keep this path service-owned and narrowly validated. The ephemeral
        // identity is sufficient for same-session mount de-duplication; the
        // actual encryption password/PIM/keyfiles remain the unlock boundary.
        if wincmd_shared::vault_access::is_supported_vault_device_path(container_path) {
            let normalized_path = container_path.trim().replace('/', "\\");
            return Ok(SelectedContainerMountRoute::Unmanaged {
                record: PersonalVaultRecord {
                    container_identity: format!(
                        "raw-device:{}",
                        normalized_path.to_ascii_lowercase()
                    ),
                    container_path: normalized_path,
                    owner_sid: caller_sid.to_owned(),
                    scope: VaultPresentation::Machine,
                    created_by_session: caller_session,
                    syncthing_opt_in: Some(false),
                },
            });
        }

        let normalized = self
            .fs
            .normalize_existing_container_path(Path::new(container_path))?;
        let normalized_path = normalized.to_string_lossy().into_owned();
        let selected_key = container_policy_key(&normalized_path);
        let selected_alias = container_policy_key(&personal_key_alias(&selected_key));
        let identity = self.fs.stable_file_identity(&normalized)?;
        let managed = {
            let state = self.state.lock().map_err(|_| VaultError::Persistence)?;
            match state.active.as_ref() {
                Some(active) => active.policy.entries.iter().find_map(|entry| {
                    let entry_key = container_policy_key(&entry.container_path);
                    let entry_alias = container_policy_key(&personal_key_alias(&entry_key));
                    ((entry_key == selected_key)
                        || (entry_key == selected_alias)
                        || (entry_alias == selected_key))
                        .then(|| {
                            let expected_identity = active
                                .resolved
                                .iter()
                                .find(|resolved| resolved.id == entry.id)
                                .map(|resolved| resolved.identity.clone());
                            (
                                state.status.validation_state.clone(),
                                entry.id.clone(),
                                expected_identity,
                            )
                        })
                }),
                None => None,
            }
        };
        if let Some((validation_state, entry_id, expected_identity)) = managed {
            if validation_state != VaultValidationState::Current {
                return Err(VaultError::AclReadback);
            }
            if expected_identity.as_deref() != Some(identity.as_str()) {
                return Err(VaultError::ContainerIdentity);
            }
            return Ok(SelectedContainerMountRoute::Managed { entry_id });
        }
        Ok(SelectedContainerMountRoute::Unmanaged {
            record: PersonalVaultRecord {
                container_path: normalized_path,
                container_identity: identity,
                owner_sid: caller_sid.to_owned(),
                scope: VaultPresentation::Machine,
                created_by_session: caller_session,
                syncthing_opt_in: Some(false),
            },
        })
    }

    /// Resolve a password-change target. A registered personal container must
    /// belong to the caller and still be the registered file; an unregistered
    /// one relies, like an ordinary mount, on the caller's own Windows access
    /// and the current credentials. A policy Vault is authorized by the caller.
    pub fn password_change_target(
        &self,
        container_path: &str,
        caller_sid: &str,
        caller_session: u32,
    ) -> Result<PasswordChangeTarget, VaultError> {
        match self.selected_container_mount_route(container_path, caller_sid, caller_session)? {
            SelectedContainerMountRoute::Unmanaged { record } => {
                if !wincmd_shared::vault_access::is_supported_vault_device_path(&record.container_path) {
                    if let Some(personal) = self.personal_record_for_path(&record.container_path)? {
                        if personal.container_identity != record.container_identity {
                            return Err(VaultError::ContainerIdentity);
                        }
                        if personal.owner_sid != caller_sid {
                            return Err(VaultError::Forbidden);
                        }
                    }
                }
                Ok(PasswordChangeTarget {
                    container_path: record.container_path,
                    container_identity: record.container_identity,
                    entry_id: None,
                    caller_owns_entry: false,
                })
            }
            SelectedContainerMountRoute::Managed { entry_id } => {
                let normalized = self
                    .fs
                    .normalize_existing_container_path(Path::new(container_path))?;
                let container_identity = self.fs.stable_file_identity(&normalized)?;
                let caller_owns_entry = {
                    let state = self.state.lock().map_err(|_| VaultError::Persistence)?;
                    state.active.as_ref().is_some_and(|active| {
                        active.policy.entries.iter().any(|entry| {
                            entry.id == entry_id
                                && entry.primary_owner_sid.as_deref() == Some(caller_sid)
                        })
                    })
                };
                Ok(PasswordChangeTarget {
                    container_path: normalized.to_string_lossy().into_owned(),
                    container_identity,
                    entry_id: Some(entry_id),
                    caller_owns_entry,
                })
            }
        }
    }

    /// Prepares an existing, unregistered container for one-time adoption.
    /// The ACL implementation proves access through the authenticated caller
    /// token and retains a no-delete-share handle until commit or rollback.
    #[cfg(test)]
    pub fn prepare_legacy_personal_mount(
        &self,
        container_path: &str,
        caller_sid: &str,
        caller_session: u32,
        caller_token: windows_sys::Win32::Foundation::HANDLE,
    ) -> Result<LegacyPersonalMountPreparation, VaultError> {
        if caller_sid.is_empty()
            || caller_session == 0
            || !valid_creation_path(Path::new(container_path))
        {
            return Err(VaultError::Validation);
        }
        if self.personal_record_for_path(container_path)?.is_some() {
            return Err(VaultError::Validation);
        }
        let normalized = self
            .fs
            .normalize_personal_creation_path(Path::new(container_path))?;
        let normalized_path = normalized.to_string_lossy().into_owned();
        let key = personal_key(&normalized_path);
        {
            let state = self.state.lock().map_err(|_| VaultError::Persistence)?;
            if !state.personal_registry_healthy {
                return Err(VaultError::Persistence);
            }
            if contains_personal_key(&state.personal, &key)
                || contains_personal_key(&state.personal_pending, &key)
                || contains_personal_key(&state.legacy_recoveries, &key)
            {
                return Err(VaultError::Validation);
            }
        }
        let acl = self
            .acls
            .inspect_legacy_personal(&normalized, caller_sid, caller_token)?;
        match self.fs.personal_creation_target_identity(&normalized) {
            Ok(identity) if identity == acl.identity => {}
            Ok(_) | Err(_) => return Err(VaultError::ContainerIdentity),
        }
        let preparation = LegacyPersonalMountPreparation {
            record: PersonalVaultRecord {
                container_path: normalized_path,
                container_identity: acl.identity.clone(),
                owner_sid: caller_sid.to_owned(),
                scope: VaultPresentation::PerUser,
                created_by_session: caller_session,
                syncthing_opt_in: None,
            },
            acl,
        };
        {
            let mut state = self.state.lock().map_err(|_| VaultError::Persistence)?;
            if !state.personal_registry_healthy {
                return Err(VaultError::Persistence);
            }
            if contains_personal_key(&state.personal, &key)
                || contains_personal_key(&state.personal_pending, &key)
                || contains_personal_key(&state.legacy_recoveries, &key)
            {
                return Err(VaultError::Validation);
            }
            state.legacy_recoveries.insert(
                key.clone(),
                LegacyRecoveryRecord {
                    record: preparation.record.clone(),
                    snapshots: preparation.acl.snapshots.clone(),
                },
            );
            if self
                .persist_personal(
                    &state.personal,
                    &state.personal_pending,
                    &state.legacy_recoveries,
                )
                .is_err()
            {
                state.legacy_recoveries.remove(&key);
                return Err(VaultError::Persistence);
            }
        }
        if let Err(error) = self
            .acls
            .apply_legacy_personal(&preparation.acl, caller_sid)
        {
            return match self.restore_legacy_personal_mount(preparation) {
                Ok(()) => Err(error),
                Err(_) => Err(VaultError::AclReadback),
            };
        }
        match self.fs.personal_creation_target_identity(&normalized) {
            Ok(identity) if identity == preparation.acl.identity => Ok(preparation),
            Ok(_) | Err(_) => match self.restore_legacy_personal_mount(preparation) {
                Ok(()) => Err(VaultError::ContainerIdentity),
                Err(_) => Err(VaultError::AclReadback),
            },
        }
    }

    #[cfg(test)]
    pub fn commit_legacy_personal_mount(
        &self,
        preparation: &LegacyPersonalMountPreparation,
        caller_sid: &str,
        caller_session: u32,
    ) -> Result<PersonalVaultRecord, VaultError> {
        let record = &preparation.record;
        if record.owner_sid != caller_sid
            || record.created_by_session != caller_session
            || record.container_identity != preparation.acl.identity
            || self
                .fs
                .personal_creation_target_identity(Path::new(&record.container_path))?
                != record.container_identity
        {
            return Err(VaultError::ContainerIdentity);
        }
        let key = personal_key(&record.container_path);
        let mut state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        if !state.personal_registry_healthy {
            return Err(VaultError::Persistence);
        }
        if state.personal.contains_key(&key)
            || state.personal_pending.contains_key(&key)
            || state
                .legacy_recoveries
                .get(&key)
                .map(|recovery| &recovery.record)
                != Some(record)
        {
            return Err(VaultError::Validation);
        }
        let recovery = state
            .legacy_recoveries
            .remove(&key)
            .ok_or(VaultError::Validation)?;
        state.personal.insert(key.clone(), record.clone());
        if self
            .persist_personal(
                &state.personal,
                &state.personal_pending,
                &state.legacy_recoveries,
            )
            .is_err()
        {
            state.personal.remove(&key);
            state.legacy_recoveries.insert(key, recovery);
            return Err(VaultError::Persistence);
        }
        Ok(record.clone())
    }

    #[cfg(test)]
    pub fn restore_legacy_personal_mount(
        &self,
        preparation: LegacyPersonalMountPreparation,
    ) -> Result<(), VaultError> {
        self.acls.restore(&preparation.acl.snapshots)?;
        let key = personal_key(&preparation.record.container_path);
        let mut state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        let recovery = state.legacy_recoveries.remove(&key);
        if self
            .persist_personal(
                &state.personal,
                &state.personal_pending,
                &state.legacy_recoveries,
            )
            .is_err()
        {
            if let Some(recovery) = recovery {
                state.legacy_recoveries.insert(key, recovery);
            }
            return Err(VaultError::Persistence);
        }
        Ok(())
    }

    fn persist_personal(
        &self,
        records: &HashMap<String, PersonalVaultRecord>,
        pending: &HashMap<String, PendingPersonalVault>,
        legacy_recoveries: &HashMap<String, LegacyRecoveryRecord>,
    ) -> Result<(), VaultError> {
        let bytes = personal_registry_bytes(records, pending, legacy_recoveries)?;
        self.fs
            .atomic_write(&self.personal_path, &bytes)
            .map_err(|_| VaultError::Persistence)
    }

    /// Upgrade only known legacy authorization sets; identity, ACL and group
    /// readback must still succeed before the migrated policy is persisted.
    fn migrate_authorization_grants(
        &self,
        persisted: &mut PersistedPolicy,
    ) -> Result<bool, VaultError> {
        let plans = self.resolve_and_plan(&persisted.policy)?;
        if plans.len() != persisted.resolved.len() {
            return Err(VaultError::Validation);
        }
        let mut migrated = false;
        for (entry, plan) in &plans {
            let stored = persisted
                .resolved
                .iter_mut()
                .find(|stored| stored.id == entry.id)
                .ok_or(VaultError::Validation)?;
            let mut current = plan.authorization_grants.clone();
            current.sort_by(|left, right| left.sid.cmp(&right.sid));
            let mut legacy = current.clone();
            for group in &plan.managed_groups {
                merge_grant(
                    &mut legacy,
                    self.principals.resolve_sid(&group.group)?,
                    group.access,
                );
            }
            legacy.sort_by(|left, right| left.sid.cmp(&right.sid));
            let mut stored_authorization = stored
                .authorization_grants
                .iter()
                .map(|grant| ResolvedGrant {
                    sid: grant.sid.clone(),
                    access: grant.access,
                })
                .collect::<Vec<_>>();
            stored_authorization.sort_by(|left, right| left.sid.cmp(&right.sid));
            if stored.authorization_grants.is_empty()
                || (stored_authorization == legacy && legacy != current)
            {
                stored.authorization_grants = plan
                    .authorization_grants
                    .iter()
                    .map(|grant| ResolvedGrantRecord {
                        sid: grant.sid.clone(),
                        access: grant.access,
                    })
                    .collect();
                migrated = true;
            }
        }
        Ok(migrated)
    }

    /// Re-derive every durable identity and principal mapping on boot.  ACL
    /// snapshots must at least remain protected; the broker makes the mounted
    /// root exact before it is presented. Any failed check leaves policy
    /// degraded and denies mounts rather than trusting stale on-disk state.
    fn revalidate_persisted_policy(&self, persisted: &PersistedPolicy) -> Result<(), VaultError> {
        let directory = self.access_directory()?;
        self.revalidate_persisted_policy_with_directory(persisted, &directory)
    }

    fn revalidate_persisted_policy_with_directory(
        &self,
        persisted: &PersistedPolicy,
        directory: &VaultAccessDirectory,
    ) -> Result<(), VaultError> {
        validate_policy(&persisted.policy)?;
        let plans = self.resolve_and_plan_with_access_directory(&persisted.policy, directory)?;
        if plans.len() != persisted.resolved.len() {
            return Err(VaultError::Validation);
        }
        for (entry, plan) in plans {
            let stored = persisted
                .resolved
                .iter()
                .find(|stored| stored.id == entry.id)
                .ok_or(VaultError::Validation)?;
            let identity = self
                .fs
                .stable_file_identity(Path::new(&entry.container_path))?;
            if identity != stored.identity {
                return Err(VaultError::ContainerIdentity);
            }
            let group_snapshots = self.groups.snapshot(&plan.managed_groups)?;
            // The specific drifted group (if any) makes a better admin-facing
            // name than the entry id; fall back to the entry id only in the
            // defensive length-mismatch case where no single group snapshot
            // can be blamed.
            let drifted_group = group_snapshots
                .iter()
                .find(|snapshot| {
                    plan.managed_groups
                        .iter()
                        .find(|plan| plan.group == snapshot.group)
                        .map(|plan| plan.members.as_slice() == snapshot.members.as_slice())
                        != Some(true)
                })
                .map(|snapshot| snapshot.group.clone());
            if group_snapshots.len() != plan.managed_groups.len() || drifted_group.is_some() {
                let name = drifted_group.unwrap_or_else(|| entry.id.clone());
                return Err(VaultError::PrincipalResolution(name));
            }
            let mut derived = plan
                .grants
                .iter()
                .map(|grant| (&grant.sid, grant.access))
                .collect::<Vec<_>>();
            let mut stored_grants = stored
                .grants
                .iter()
                .map(|grant| (&grant.sid, grant.access))
                .collect::<Vec<_>>();
            derived.sort_by(|left, right| left.0.cmp(right.0));
            stored_grants.sort_by(|left, right| left.0.cmp(right.0));
            if derived != stored_grants {
                // Older generated-group ACLs require an administrator to save
                // the policy again; startup never silently rewrites file permissions.
                return Err(VaultError::AclReadback);
            }
            let mut derived_authorization = plan
                .authorization_grants
                .iter()
                .map(|grant| (&grant.sid, grant.access))
                .collect::<Vec<_>>();
            let mut stored_authorization = stored
                .authorization_grants
                .iter()
                .map(|grant| (&grant.sid, grant.access))
                .collect::<Vec<_>>();
            derived_authorization.sort_by(|left, right| left.0.cmp(right.0));
            stored_authorization.sort_by(|left, right| left.0.cmp(right.0));
            if derived_authorization != stored_authorization {
                return Err(VaultError::PrincipalResolution(entry.id.clone()));
            }
            self.acls.verify_exact(&plan)?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn status(&self) -> VaultPolicyStatus {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .status
            .clone()
    }

    pub fn caller_status(&self, caller_sid: &str, caller_privileged: bool) -> VaultPolicyStatus {
        if !valid_windows_sid(caller_sid) {
            return empty_status();
        }
        let Ok(state) = self.state.lock() else {
            return empty_status();
        };
        let mut status = state.status.clone();
        if caller_privileged {
            return status;
        }
        if !state.access_directory_healthy
            || status.validation_state != VaultValidationState::Current
        {
            return empty_status();
        }
        let owned = state
            .active
            .iter()
            .flat_map(|active| &active.policy.entries)
            .filter(|entry| {
                entry.primary_owner_sid.as_deref() == Some(caller_sid)
                    && fleet_group_member_sids(entry, &state.access_directory)
                        .is_none_or(|members| members.contains(caller_sid))
            })
            .map(|entry| entry.id.as_str())
            .collect::<HashSet<_>>();
        status
            .entries
            .retain(|entry| owned.contains(entry.id.as_str()));
        status
    }

    /// Unavailable protected state is not an empty/deleted policy. Privileged
    /// callers retain the existing degraded-policy repair projection; owners
    /// receive a bounded read failure rather than losing their draft revision.
    pub(crate) fn ensure_policy_read_available(
        &self,
        caller_privileged: bool,
    ) -> Result<(), VaultError> {
        let mut state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        self.verify_pending_rollback_recovery(&mut state);
        if !state.access_directory_healthy
            || (state.status.validation_state == VaultValidationState::Degraded
                && (!caller_privileged || state.active.is_none()))
        {
            return Err(VaultError::Persistence);
        }
        Ok(())
    }

    pub fn policy(&self) -> Option<VaultAccessPolicy> {
        self.state
            .lock()
            .ok()?
            .active
            .as_ref()
            .map(|p| p.policy.clone())
    }

    /// Only an owner-only, per-user policy Vault may have a per-user
    /// Syncthing binding. Shared policies deliberately fail this check: two
    /// local profiles must never independently control one folder's sync
    /// state.
    pub(crate) fn is_exclusive_per_user_policy_owner(
        &self,
        entry_id: &str,
        owner_sid: &str,
    ) -> bool {
        if !valid_windows_sid(owner_sid) {
            return false;
        }
        let Ok(state) = self.state.lock() else {
            return false;
        };
        if !state.access_directory_healthy
            || state.status.validation_state != VaultValidationState::Current
        {
            return false;
        }
        let Some(active) = state.active.as_ref() else {
            return false;
        };
        let Some(entry) = active
            .policy
            .entries
            .iter()
            .find(|entry| entry.id == entry_id)
        else {
            return false;
        };
        let Some(resolved) = active
            .resolved
            .iter()
            .find(|resolved| resolved.id == entry_id)
        else {
            return false;
        };
        exclusive_per_user_policy_owner(entry, resolved, owner_sid)
    }

    /// Classification only: the caller must already hold this entry's current
    /// token-based grant. Custom/legacy shared policies may use per-user drive
    /// visibility without granting another account private-owner authority.
    pub(crate) fn is_shared_per_user_policy_for_authorized_caller(
        &self,
        entry_id: &str,
        container_identity: Option<&str>,
        caller_sid: &str,
    ) -> bool {
        if container_identity.is_some_and(str::is_empty) || !valid_windows_sid(caller_sid) {
            return false;
        }
        let Ok(state) = self.state.lock() else {
            return false;
        };
        if !state.access_directory_healthy
            || state.status.validation_state != VaultValidationState::Current
        {
            return false;
        }
        let Some(active) = state.active.as_ref() else {
            return false;
        };
        let Some(entry) = active
            .policy
            .entries
            .iter()
            .find(|entry| entry.id == entry_id)
        else {
            return false;
        };
        let Some(resolved) = active.resolved.iter().find(|entry| entry.id == entry_id) else {
            return false;
        };
        if entry.mount.presentation != VaultPresentation::PerUser
            || entry.access_pattern.is_some()
            || resolved.identity.is_empty()
            || container_identity.is_some_and(|identity| resolved.identity != identity)
            || entry
                .container_identity
                .as_deref()
                .is_some_and(|identity| resolved.identity != identity)
            || resolved.authorization_grants.is_empty()
            || resolved
                .authorization_grants
                .iter()
                .any(|grant| !valid_windows_sid(&grant.sid))
        {
            return false;
        }
        if let Some(owner_sid) = &entry.primary_owner_sid {
            return valid_windows_sid(owner_sid)
                && !exclusive_per_user_policy_owner(entry, resolved, owner_sid)
                && resolved
                    .authorization_grants
                    .iter()
                    .any(|grant| grant.sid != *owner_sid);
        }
        // Old group-owner records have no immutable primary-user SID. An
        // authorized token whose user SID is absent from the grants necessarily
        // used a granted group SID; directory groups also retain explicit type.
        access_directory_group_members(&state.access_directory, &entry.owner_account).is_some()
            || resolved.authorization_grants.len() > 1
            || resolved
                .authorization_grants
                .iter()
                .all(|grant| grant.sid != caller_sid)
    }

    /// Only explicit consent permits owner-session Syncthing lifecycle work.
    /// A policy from before the opt-in control is inert until its owner uses
    /// the cloud button, so mounting an older personal Vault cannot create a
    /// private Syncthing folder or group.
    pub(crate) fn syncthing_lifecycle_allowed_for_exclusive_per_user_policy_owner(
        &self,
        entry_id: &str,
        owner_sid: &str,
    ) -> bool {
        if !valid_windows_sid(owner_sid) {
            return false;
        }
        let Ok(state) = self.state.lock() else {
            return false;
        };
        if !state.access_directory_healthy
            || state.status.validation_state != VaultValidationState::Current
        {
            return false;
        }
        let Some(active) = state.active.as_ref() else {
            return false;
        };
        let Some(entry) = active
            .policy
            .entries
            .iter()
            .find(|entry| entry.id == entry_id)
        else {
            return false;
        };
        let Some(resolved) = active
            .resolved
            .iter()
            .find(|resolved| resolved.id == entry_id)
        else {
            return false;
        };
        exclusive_per_user_policy_owner(entry, resolved, owner_sid)
            && syncthing_lifecycle_allowed(entry.syncthing_opt_in)
    }

    /// Opening or modifying sync is new consent. Unlike lifecycle recovery,
    /// an older missing preference is not consent and must be saved as `true`
    /// through the Vault policy editor before this path can call the adapter.
    pub(crate) fn syncthing_management_enabled_for_exclusive_per_user_policy_owner(
        &self,
        entry_id: &str,
        owner_sid: &str,
    ) -> bool {
        if !valid_windows_sid(owner_sid) {
            return false;
        }
        let Ok(state) = self.state.lock() else {
            return false;
        };
        if !state.access_directory_healthy
            || state.status.validation_state != VaultValidationState::Current
        {
            return false;
        }
        let Some(active) = state.active.as_ref() else {
            return false;
        };
        let Some(entry) = active
            .policy
            .entries
            .iter()
            .find(|entry| entry.id == entry_id)
        else {
            return false;
        };
        let Some(resolved) = active
            .resolved
            .iter()
            .find(|resolved| resolved.id == entry_id)
        else {
            return false;
        };
        exclusive_per_user_policy_owner(entry, resolved, owner_sid)
            && syncthing_management_enabled(entry.syncthing_opt_in)
    }

    /// A caller-scoped policy view.  The service never projects another
    /// owner's label, path, letter, grants, or SID to a normal Fleet user.
    pub fn caller_projection(
        &self,
        caller_sid: &str,
    ) -> wincmd_shared::vault_access::VaultOwnerPolicyFragment {
        if !valid_windows_sid(caller_sid) {
            return self.empty_policy_projection();
        }
        let Ok(directory) = self.access_directory() else {
            return self.empty_policy_projection();
        };
        self.policy_projection_for(false, |entry| {
            entry.primary_owner_sid.as_deref() == Some(caller_sid)
                && fleet_group_member_sids(entry, &directory)
                    .is_none_or(|members| members.contains(caller_sid))
        })
    }

    /// An actual local administrator may inspect the single service-owned
    /// policy in order to perform the narrow administrative recovery actions
    /// (for example, removing an unmounted record).  The pipe dispatcher is
    /// responsible for establishing that the caller has a real administrator
    /// token before using this projection.  It does not grant mount, data,
    /// dismount, or owner-edit authority.
    pub fn administrator_projection(
        &self,
    ) -> wincmd_shared::vault_access::VaultOwnerPolicyFragment {
        self.policy_projection_for(true, |_| true)
    }

    pub fn fleet_group_access(
        &self,
        entry: &VaultAccessEntry,
        caller_sid: &str,
    ) -> Result<Option<bool>, VaultError> {
        let state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        if !state.access_directory_healthy {
            return Err(VaultError::Persistence);
        }
        Ok(fleet_group_member_sids(entry, &state.access_directory)
            .map(|members| members.contains(caller_sid)))
    }

    fn policy_projection_for(
        &self,
        allow_degraded_recovery: bool,
        include: impl Fn(&VaultAccessEntry) -> bool,
    ) -> wincmd_shared::vault_access::VaultOwnerPolicyFragment {
        use wincmd_shared::vault_access::{
            VaultContainerPathState, VaultOwnedPolicyEntry, VaultOwnerPolicyFragment,
        };

        let empty = || VaultOwnerPolicyFragment {
            schema_version: VAULT_ACCESS_SCHEMA_VERSION,
            policy_id: None,
            version: 0,
            expected_previous_version: 0,
            entries: Vec::new(),
            remove_entry_ids: Vec::new(),
        };
        let Ok(state) = self.state.lock() else {
            return empty();
        };
        // Recovery needs the retained revision; an empty response creates permanently stale drafts.
        if state.status.validation_state != VaultValidationState::Current
            && !(allow_degraded_recovery
                && state.status.validation_state == VaultValidationState::Degraded)
        {
            return empty();
        }
        let Some(active) = state.active.as_ref() else {
            return empty();
        };
        let entries = active
            .policy
            .entries
            .iter()
            .filter(|entry| include(entry))
            .map(|entry| {
                let available = self
                    .fs
                    .stable_file_identity(Path::new(&entry.container_path))
                    .is_ok();
                VaultOwnedPolicyEntry {
                    can_edit_policy: false,
                    can_remove_policy: false,
                    entry: entry.clone(),
                    container_path_state: if available {
                        VaultContainerPathState::Available
                    } else {
                        VaultContainerPathState::Unavailable
                    },
                    canonical_container_path: available.then(|| entry.container_path.clone()),
                }
            })
            .collect();
        VaultOwnerPolicyFragment {
            schema_version: active.policy.schema_version,
            policy_id: Some(active.policy.policy_id.clone()),
            version: active.policy.version,
            expected_previous_version: active.policy.version,
            entries,
            remove_entry_ids: Vec::new(),
        }
    }

    fn empty_policy_projection(&self) -> wincmd_shared::vault_access::VaultOwnerPolicyFragment {
        wincmd_shared::vault_access::VaultOwnerPolicyFragment {
            schema_version: VAULT_ACCESS_SCHEMA_VERSION,
            policy_id: None,
            version: 0,
            expected_previous_version: 0,
            entries: Vec::new(),
            remove_entry_ids: Vec::new(),
        }
    }

    /// Return service-only mount facts after the pipe caller has already been
    /// authorized. These paths and resolved SIDs must never be serialized onto
    /// the UI wire.
    pub fn mount_plan(
        &self,
        entry_id: &str,
    ) -> Option<(
        VaultAclPlan,
        VaultPresentation,
        Option<String>,
        String,
        wincmd_shared::vault_access::VaultContainerKind,
    )> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let active = state.active.as_ref()?;
        if state.status.validation_state != VaultValidationState::Current
            || !state.access_directory_healthy
        {
            return None;
        }
        let entry = active
            .policy
            .entries
            .iter()
            .find(|entry| entry.id == entry_id)?;
        let resolved = active
            .resolved
            .iter()
            .find(|resolved| resolved.id == entry_id)?;
        let container = PathBuf::from(&entry.container_path);
        // Generated group SIDs can outlive a membership change in a signed-in
        // token. Mount authorization and the mounted root use only the current
        // direct users and explicitly selected groups, never generated groups.
        let group_members = fleet_group_member_sids(entry, &state.access_directory);
        let mounted_root_grants = resolved
            .authorization_grants
            .iter()
            .filter(|grant| {
                group_members
                    .as_ref()
                    .is_none_or(|members| members.contains(grant.sid.as_str()))
            })
            .map(|grant| ResolvedGrant {
                sid: grant.sid.clone(),
                access: grant.access,
            })
            .collect::<Vec<_>>();
        Some((
            VaultAclPlan {
                parent: container.parent()?.to_path_buf(),
                container,
                grants: mounted_root_grants,
                authorization_grants: Vec::new(),
                managed_groups: Vec::new(),
            },
            entry.mount.presentation,
            entry.mount.preferred_letter.clone(),
            resolved.identity.clone(),
            entry.container_kind,
        ))
    }

    /// Bounded internal lookup used to construct a caller-specific projection.
    /// It intentionally returns no container, grants, SID, or ACL detail.
    pub fn entry_summaries(
        &self,
    ) -> Vec<(
        String,
        String,
        wincmd_shared::vault_access::VaultContainerKind,
        Option<String>,
    )> {
        self.state
            .lock()
            .ok()
            .and_then(|state| {
                (state.status.validation_state == VaultValidationState::Current)
                    .then(|| {
                        state.active.as_ref().map(|active| {
                            active
                                .policy
                                .entries
                                .iter()
                                .map(|entry| {
                                    (
                                        entry.id.clone(),
                                        entry.label.clone(),
                                        entry.container_kind,
                                        entry.mount.preferred_letter.clone(),
                                    )
                                })
                                .collect()
                        })
                    })
                    .flatten()
            })
            .unwrap_or_default()
    }

    /// True when a saved Vault permission entry resolves to this exact file,
    /// whatever path spelling selected it. A hard link has its own path but
    /// the same identity, so path routing alone would call it unmanaged.
    pub fn policy_claims_container_identity(&self, container_identity: &str) -> bool {
        let Ok(state) = self.state.lock() else {
            return true;
        };
        !container_identity.is_empty()
            && state.active.as_ref().is_some_and(|active| {
                active
                    .resolved
                    .iter()
                    .any(|resolved| resolved.identity == container_identity)
            })
    }

    /// Returns only whether a preferred letter is reserved by a *different*
    /// managed container. The caller never receives the reserving Vault's
    /// owner, path, label, or letter list.
    pub fn reserved_letter_conflicts_with_container(
        &self,
        preferred_letter: &str,
        container_identity: &str,
    ) -> bool {
        let requested = preferred_letter.trim().trim_end_matches(':');
        let Ok(state) = self.state.lock() else {
            return true;
        };
        let Some(active) = state.active.as_ref() else {
            return false;
        };
        active.policy.entries.iter().any(|entry| {
            entry
                .mount
                .preferred_letter
                .as_deref()
                .is_some_and(|letter| {
                    letter.eq_ignore_ascii_case(requested)
                        && !active.resolved.iter().any(|resolved| {
                            resolved.id == entry.id
                                && !resolved.identity.is_empty()
                                && resolved.identity == container_identity
                        })
                })
        })
    }

    /// Pick from the engine's ordinary high-to-low letter range while
    /// excluding every durable Fleet reservation.  Availability is still
    /// confirmed by the native engine at mount time; this helper's security
    /// job is solely to ensure auto-selection cannot consume a saved Vault's
    /// letter.
    pub fn auto_pick_unreserved_letter(&self, occupied: &HashSet<String>) -> Option<String> {
        let state = self.state.lock().ok()?;
        let reserved = state
            .active
            .as_ref()
            .map(|active| {
                active
                    .policy
                    .entries
                    .iter()
                    .filter_map(|entry| entry.mount.preferred_letter.as_deref())
                    .map(|letter| letter.to_ascii_uppercase())
                    .collect::<HashSet<_>>()
            })
            .unwrap_or_default();
        first_unreserved_letter(&reserved, occupied)
    }

    pub(crate) fn reserved_letters(
        &self,
        exclude_entry_id: Option<&str>,
    ) -> Result<HashSet<String>, VaultError> {
        let state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        Ok(state
            .active
            .as_ref()
            .map(|active| {
                active
                    .policy
                    .entries
                    .iter()
                    .filter(|entry| Some(entry.id.as_str()) != exclude_entry_id)
                    .filter_map(|entry| entry.mount.preferred_letter.as_ref())
                    .map(|letter| letter.to_ascii_uppercase())
                    .collect()
            })
            .unwrap_or_default())
    }

    pub(crate) fn reservation_assignments(
        &self,
        caller_sid: &str,
        caller_is_administrator: bool,
    ) -> HashMap<String, (bool, Option<String>)> {
        let Ok(state) = self.state.lock() else {
            return HashMap::new();
        };
        if !state.access_directory_healthy
            || state.status.validation_state != VaultValidationState::Current
        {
            return HashMap::new();
        }
        let mut assignments = HashMap::new();
        let mut ambiguous = HashSet::new();
        for entry in state.active.iter().flat_map(|active| &active.policy.entries) {
            let Some(letter) = &entry.mount.preferred_letter else {
                continue;
            };
            let key = letter.to_ascii_uppercase();
            if ambiguous.contains(&key) {
                continue;
            }
            if assignments.remove(&key).is_some() {
                ambiguous.insert(key);
                continue;
            }
            // Keep an unknown-owner entry in the map so a duplicate is still ambiguous.
            let owner = entry.primary_owner_sid.as_deref().filter(|sid| valid_windows_sid(sid));
            let assignment = owner.map(|sid| {
                let is_caller = sid == caller_sid;
                let name = (caller_is_administrator && !is_caller)
                    .then_some(entry.owner_account.as_str())
                    .filter(|name| {
                        !name.trim().is_empty()
                            && name.len() <= 256
                            && !name.chars().any(char::is_control)
                    })
                    .map(str::to_string);
                (is_caller, name)
            });
            assignments.insert(key, assignment);
        }
        assignments
            .into_iter()
            .filter_map(|(letter, assignment)| assignment.map(|assignment| (letter, assignment)))
            .collect()
    }

    /// The policy directory is already created and ACL-verified by the
    /// SYSTEM policy store. Active-mount state therefore uses the same atomic
    /// filesystem seam rather than an ad-hoc user-writable registry.
    pub fn read_active_mounts(&self) -> std::io::Result<Vec<u8>> {
        self.fs.read(&self.path.with_file_name(ACTIVE_MOUNTS_FILE))
    }

    pub fn write_active_mounts(&self, bytes: &[u8]) -> std::io::Result<()> {
        self.fs
            .atomic_write(&self.path.with_file_name(ACTIVE_MOUNTS_FILE), bytes)
    }

    /// Service-only policy identity copied into protected active-mount state.
    /// It is deliberately not part of any renderer/status projection.
    pub fn active_policy_identity(&self) -> Option<(String, u64)> {
        let state = self.state.lock().ok()?;
        let active = state.active.as_ref()?;
        (state.status.validation_state == VaultValidationState::Current)
            .then(|| (active.policy.policy_id.clone(), active.policy.version))
    }

    /// Read-only policy validation used before the pipe handler disrupts live
    /// mounts for a replacement. This catches missing/reparse container
    /// targets and unresolved accounts in addition to the renderer's cheap
    /// shape checks. `apply` repeats every check under its own state lock;
    /// this is solely an availability guard, never an authorization boundary.
    pub fn preflight_apply(&self, mut policy: VaultAccessPolicy) -> Result<(), VaultError> {
        let previous = self
            .state
            .lock()
            .map_err(|_| VaultError::Persistence)?
            .active
            .as_ref()
            .map(|active| active.policy.version)
            .unwrap_or(0);
        if policy.expected_previous_version != previous
            || policy.version != previous.saturating_add(1)
        {
            return Err(VaultError::VersionConflict);
        }
        if policy.entries.is_empty() {
            return Ok(());
        }
        self.normalize_policy_paths(&mut policy)?;
        validate_policy(&policy)?;
        self.resolve_and_plan(&policy)?;
        Ok(())
    }

    pub(crate) fn reject_removed_entry_reidentification(
        &self,
        requested: &VaultAccessPolicy,
        protected_removals: &HashSet<String>,
    ) -> Result<(), VaultError> {
        if protected_removals.is_empty() {
            return Ok(());
        }
        let state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        let Some(active) = state.active.as_ref() else {
            return Ok(());
        };
        let mut protected_identities = HashSet::new();
        for entry in active
            .policy
            .entries
            .iter()
            .filter(|entry| protected_removals.contains(&entry.id))
        {
            if let Some(resolved) = active
                .resolved
                .iter()
                .find(|resolved| resolved.id == entry.id)
            {
                protected_identities.insert(resolved.identity.clone());
            }
            if let Ok(identity) = self
                .fs
                .stable_file_identity(Path::new(&entry.container_path))
            {
                protected_identities.insert(identity);
            }
        }
        for entry in requested
            .entries
            .iter()
            .filter(|entry| active.policy.entries.iter().all(|old| old.id != entry.id))
        {
            let identity = self
                .fs
                .stable_file_identity(Path::new(&entry.container_path))?;
            if protected_identities.contains(&identity) {
                return Err(VaultError::Forbidden);
            }
        }
        Ok(())
    }

    pub(crate) fn policy_removal_targets(
        &self,
        entry_id: &str,
    ) -> Result<(HashSet<String>, HashSet<String>), VaultError> {
        let state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        let active = state.active.as_ref().ok_or(VaultError::Validation)?;
        let entry = active
            .policy
            .entries
            .iter()
            .find(|entry| entry.id == entry_id)
            .ok_or(VaultError::Validation)?;
        let mut identities = active
            .resolved
            .iter()
            .filter(|entry| entry.id == entry_id)
            .map(|entry| entry.identity.clone())
            .collect::<HashSet<_>>();
        if let Ok(identity) = self
            .fs
            .stable_file_identity(Path::new(&entry.container_path))
        {
            identities.insert(identity);
        }
        Ok((HashSet::from([entry_id.to_owned()]), identities))
    }

    pub(crate) fn policy_change_targets(
        &self,
        requested: &VaultAccessPolicy,
    ) -> Result<(HashSet<String>, HashSet<String>), VaultError> {
        let state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        let previous = state.active.as_ref();
        let resolved = if requested.entries.is_empty() {
            Vec::new()
        } else {
            self.resolve_and_plan_with_access_directory(requested, &state.access_directory)?
        };
        let mut ids = HashSet::new();
        let mut identities = HashSet::new();
        for old in previous
            .into_iter()
            .flat_map(|active| &active.policy.entries)
        {
            if resolved.iter().any(|(entry, plan)| {
                entry.id == old.id && policy_entry_plan_unchanged(previous, requested, entry, plan)
            }) {
                continue;
            }
            ids.insert(old.id.clone());
            if let Some(resolved) =
                previous.and_then(|active| active.resolved.iter().find(|entry| entry.id == old.id))
            {
                identities.insert(resolved.identity.clone());
            }
            if let Ok(identity) = self.fs.stable_file_identity(Path::new(&old.container_path)) {
                identities.insert(identity);
            }
        }
        for (entry, plan) in &resolved {
            if policy_entry_plan_unchanged(previous, requested, entry, plan) {
                continue;
            }
            ids.insert(entry.id.clone());
            // A renderer-supplied identity is never used to authorize an edit.
            identities.insert(
                entry
                    .container_identity
                    .clone()
                    .ok_or(VaultError::ContainerIdentity)?,
            );
        }
        Ok((ids, identities))
    }

    pub fn apply(
        &self,
        mut policy: VaultAccessPolicy,
        applied_at: i64,
    ) -> Result<VaultPolicyStatus, VaultError> {
        let mut state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        let previous = state.active.as_ref().map(|p| p.policy.version).unwrap_or(0);
        if policy.expected_previous_version != previous
            || policy.version != previous.saturating_add(1)
        {
            return Err(VaultError::VersionConflict);
        }
        self.normalize_policy_paths(&mut policy)?;
        validate_policy(&policy)?;
        let access_directory = state.access_directory.clone();
        let resolved = self.resolve_and_plan_with_access_directory(&policy, &access_directory)?;
        let changed_ids = resolved
            .iter()
            .filter(|(entry, plan)| {
                !policy_entry_plan_unchanged(state.active.as_ref(), &policy, entry, plan)
            })
            .map(|(entry, _)| entry.id.clone())
            .collect::<HashSet<_>>();
        let removed = state
            .active
            .as_ref()
            .map(|active| self.removed_entry_plans(active, &resolved))
            .transpose()?
            .unwrap_or_default();
        let mut snapshot_captures = Vec::new();
        for (entry, plan) in resolved
            .iter()
            .filter(|(entry, _)| changed_ids.contains(&entry.id))
        {
            snapshot_captures.push(
                self.acls.capture_policy_snapshot(
                    plan,
                    entry
                        .container_identity
                        .as_deref()
                        .ok_or(VaultError::ContainerIdentity)?,
                )?,
            );
        }
        // Keep every capture lease alive through mutation, commit or rollback.
        let mut snapshots = snapshot_captures
            .iter()
            .flat_map(|capture| capture.snapshots.iter().cloned())
            .collect::<Vec<_>>();
        let target_identities = snapshot_captures
            .iter()
            .flat_map(|capture| capture.identities.iter().cloned())
            .collect::<Vec<_>>();
        let group_plans = resolved
            .iter()
            .filter(|(entry, _)| changed_ids.contains(&entry.id))
            .flat_map(|(_, plan)| plan.managed_groups.clone())
            .collect::<Vec<_>>();
        let retained_groups = resolved
            .iter()
            .flat_map(|(_, plan)| &plan.managed_groups)
            .collect::<Vec<_>>();
        let retained_group_names = retained_groups
            .iter()
            .map(|group| group.group.as_str())
            .collect::<HashSet<_>>();
        let removed_group_plans = removed
            .iter()
            .flat_map(|(plan, _)| plan.managed_groups.clone())
            // A path edit keeps the entry ID, and therefore its deterministic
            // group names. The new container still needs those memberships;
            // revoke only old groups that no replacement entry owns.
            .filter(|group| !retained_group_names.contains(group.group.as_str()))
            .collect::<Vec<_>>();
        let mut all_group_plans = group_plans.clone();
        all_group_plans.extend(removed_group_plans.iter().cloned());
        let group_snapshots = self.groups.snapshot(&all_group_plans)?;
        let capture =
            self.policy_rollback_checkpoint_for_mutation(&state, false, &target_identities)?;
        for group in &group_plans {
            if let Err(error) = self
                .groups
                .reconcile_exact_members(&group.group, &group.members)
            {
                self.rollback_after_apply(&mut state, &snapshots, &group_snapshots, &capture);
                return Err(Self::policy_rollback_error(&state, error));
            }
        }
        for (_, plan) in resolved
            .iter()
            .filter(|(entry, _)| changed_ids.contains(&entry.id))
        {
            if let Err(error) = self.acls.apply_and_verify(plan) {
                // JSON replacement has not happened.  Restore every target
                // already touched before returning the bounded failure.
                self.rollback_after_apply(&mut state, &snapshots, &group_snapshots, &capture);
                return Err(Self::policy_rollback_error(&state, error));
            }
        }
        // Applying a non-empty replacement policy used to leave ACLs and
        // deterministic local groups behind for entries the administrator had
        // removed. Decommission those retired entries before replacing the
        // durable JSON; every step below can still roll back to the snapshots
        // above, so a failed edit never reports partial access revocation as a
        // successful save.
        for (plan, expected_identity) in &removed {
            match self.acls.decommission_and_snapshot(plan, expected_identity) {
                Ok(retired_snapshots) => snapshots.extend(retired_snapshots),
                Err(error) => {
                    self.rollback_after_apply(&mut state, &snapshots, &group_snapshots, &capture);
                    return Err(Self::policy_rollback_error(&state, error));
                }
            }
        }
        for group in &removed_group_plans {
            // Do not create an unused deterministic group merely to remove
            // it. Only groups proven to have existed in the pre-edit
            // snapshot are service-owned Windows policy state to delete.
            let existed = group_snapshots
                .iter()
                .find(|snapshot| snapshot.group == group.group)
                .is_some_and(|snapshot| snapshot.existed);
            if existed {
                if let Err(error) = self.groups.delete_service_owned_group(&group.group) {
                    self.rollback_after_apply(&mut state, &snapshots, &group_snapshots, &capture);
                    return Err(Self::policy_rollback_error(&state, error));
                }
            }
        }
        let persisted = PersistedPolicy {
            policy,
            resolved: resolved
                .into_iter()
                .map(|(entry, plan)| ResolvedEntry {
                    id: entry.id.clone(),
                    identity: entry.container_identity.clone().unwrap_or_default(),
                    grants: plan
                        .grants
                        .into_iter()
                        .map(|g| ResolvedGrantRecord {
                            sid: g.sid,
                            access: g.access,
                        })
                        .collect(),
                    authorization_grants: plan
                        .authorization_grants
                        .into_iter()
                        .map(|g| ResolvedGrantRecord {
                            sid: g.sid,
                            access: g.access,
                        })
                        .collect(),
                })
                .collect(),
            applied_at,
        };
        let bytes = match serde_json::to_vec(&persisted) {
            Ok(bytes) => bytes,
            Err(_) => {
                self.rollback_after_apply(&mut state, &snapshots, &group_snapshots, &capture);
                return Err(Self::policy_rollback_error(&state, VaultError::Persistence));
            }
        };
        if self.fs.atomic_write(&self.path, &bytes).is_err() {
            let commit_unconfirmed = capture.checkpoint.as_ref().is_none_or(|prior| {
                !self.policy_bytes_match(prior.policy_bytes.as_deref())
            });
            self.rollback_after_apply(&mut state, &snapshots, &group_snapshots, &capture);
            if commit_unconfirmed {
                return Err(VaultError::CommitUnconfirmed);
            }
            return Err(Self::policy_rollback_error(&state, VaultError::Persistence));
        }
        // Host/container ACLs are proven here.  Mounted-root enforcement is
        // deliberately pending until a broker can make mount+ACL atomic.
        let status = status_for(
            &persisted,
            VaultValidationState::Current,
            VaultEntryResult::Applied,
        );
        state.rollback_recovery = None;
        state.active = Some(persisted);
        state.status = status.clone();
        Ok(status)
    }

    /// Decommission the one service-owned shared-Vault policy. Existing
    /// mounts are dismounted by the pipe handler before this runs. Revoke the
    /// policy's container access before removing its durable record; failure
    /// restores the previous ACL and group membership snapshots.
    pub fn clear(&self, requested: VaultAccessPolicy) -> Result<VaultPolicyStatus, VaultError> {
        let mut state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        let active = state.active.clone().ok_or(VaultError::VersionConflict)?;
        if requested.schema_version != VAULT_ACCESS_SCHEMA_VERSION
            || requested.policy_id != active.policy.policy_id
            || requested.expected_previous_version != active.policy.version
            || requested.version != active.policy.version.saturating_add(1)
            || !requested.entries.is_empty()
        {
            return Err(VaultError::Validation);
        }

        // Decommission from the trusted data persisted at apply time. A stale
        // Windows account or a deleted container must not make its old policy
        // impossible to remove by forcing fresh principal/path resolution.
        let plans = active
            .policy
            .entries
            .iter()
            .map(|entry| {
                let resolved = active
                    .resolved
                    .iter()
                    .find(|resolved| resolved.id == entry.id)
                    .ok_or(VaultError::Validation)?;
                let container = PathBuf::from(&entry.container_path);
                let parent = container
                    .parent()
                    .ok_or(VaultError::Validation)?
                    .to_path_buf();
                Ok((
                    VaultAclPlan {
                        parent,
                        container,
                        grants: resolved
                            .grants
                            .iter()
                            .map(|grant| ResolvedGrant {
                                sid: grant.sid.clone(),
                                access: grant.access,
                            })
                            .collect(),
                        authorization_grants: Vec::new(),
                        // Both deterministic names are safe candidates. The
                        // group snapshot tells us which ones actually exist.
                        managed_groups: [VaultAccess::Read, VaultAccess::Write]
                            .into_iter()
                            .map(|access| GroupMembershipPlan {
                                group: managed_group_name(&entry.id, access),
                                members: Vec::new(),
                                access,
                            })
                            .collect(),
                    },
                    resolved.identity.clone(),
                ))
            })
            .collect::<Result<Vec<_>, VaultError>>()?;
        let group_plans = plans
            .iter()
            .flat_map(|(plan, _)| plan.managed_groups.clone())
            .collect::<Vec<_>>();
        let group_snapshots = self.groups.snapshot(&group_plans)?;
        if group_snapshots.len() != group_plans.len() {
            return Err(VaultError::Persistence);
        }

        let capture = self.policy_rollback_checkpoint_for_mutation(&state, true, &[])?;

        let mut snapshots = Vec::new();
        for (plan, expected_identity) in &plans {
            match self.acls.decommission_and_snapshot(plan, expected_identity) {
                Ok(applied) => snapshots.extend(applied),
                Err(error) => {
                    self.rollback_after_apply(&mut state, &snapshots, &group_snapshots, &capture);
                    return Err(Self::policy_rollback_error(&state, error));
                }
            }
        }
        for group in group_snapshots.iter().filter(|group| group.existed) {
            if let Err(error) = self.groups.delete_service_owned_group(&group.group) {
                self.rollback_after_apply(&mut state, &snapshots, &group_snapshots, &capture);
                return Err(Self::policy_rollback_error(&state, error));
            }
        }
        if let Err(error) = self.fs.remove(&self.path) {
            if error.kind() != std::io::ErrorKind::NotFound {
                let commit_unconfirmed = capture.checkpoint.as_ref().is_none_or(|prior| {
                    !self.policy_bytes_match(prior.policy_bytes.as_deref())
                });
                self.rollback_after_apply(&mut state, &snapshots, &group_snapshots, &capture);
                if commit_unconfirmed {
                    return Err(VaultError::CommitUnconfirmed);
                }
                return Err(Self::policy_rollback_error(&state, VaultError::Persistence));
            }
        }
        state.rollback_recovery = None;
        state.active = None;
        state.status = empty_status();
        Ok(state.status.clone())
    }

    /// Forget one entry from a degraded policy without changing its Windows
    /// ACL or deterministic local groups. This is an explicit recovery
    /// operation, not an alternate implementation of [`Self::clear`].
    ///
    /// The exact policy identity and version make stale UI state fail closed;
    /// a healthy policy must use [`Self::clear`], which revokes access it can
    /// prove it owns. Restricting this escape hatch to `Degraded` keeps an
    /// administrator from silently bypassing that guarantee.
    pub fn forget_entry_policy_only(
        &self,
        entry_id: &str,
        expected_policy_id: &str,
        expected_version: u64,
    ) -> Result<VaultPolicyStatus, VaultError> {
        let mut state = self.state.lock().map_err(|_| VaultError::Persistence)?;
        let active = state.active.as_ref().ok_or(VaultError::VersionConflict)?;
        if state.status.validation_state != VaultValidationState::Degraded
            || expected_policy_id != active.policy.policy_id
            || expected_version != active.policy.version
            || entry_id.is_empty()
        {
            return Err(VaultError::Validation);
        }
        let entry_exists = active
            .policy
            .entries
            .iter()
            .any(|entry| entry.id == entry_id);
        let resolved_exists = active.resolved.iter().any(|entry| entry.id == entry_id);
        if !entry_exists || !resolved_exists {
            return Err(VaultError::Validation);
        }

        // Do not snapshot, inspect, modify, or delete any ACL/local group.
        // The entire point of this recovery is that ACL ownership cannot be
        // proven. If durable-record deletion fails, preserve the in-memory
        // policy too so the service never reports a false success.
        let mut replacement = active.clone();
        replacement
            .policy
            .entries
            .retain(|entry| entry.id != entry_id);
        replacement.resolved.retain(|entry| entry.id != entry_id);
        replacement.policy.expected_previous_version = active.policy.version;
        replacement.policy.version = active.policy.version.saturating_add(1);

        if replacement.policy.entries.is_empty() {
            if let Err(error) = self.fs.remove(&self.path) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    return Err(VaultError::Persistence);
                }
            }
            state.rollback_recovery = None;
            state.active = None;
            state.status = empty_status();
            return Ok(state.status.clone());
        }

        let bytes = serde_json::to_vec(&replacement).map_err(|_| VaultError::Persistence)?;
        self.fs
            .atomic_write(&self.path, &bytes)
            .map_err(|_| VaultError::Persistence)?;
        let status = status_for(
            &replacement,
            VaultValidationState::Degraded,
            VaultEntryResult::AclReadbackFailed,
        );
        state.rollback_recovery = None;
        state.active = Some(replacement);
        state.status = status.clone();
        Ok(status)
    }

    /// Authorization is caller-token based.  Eligibility intentionally never
    /// becomes a launch authorization until a closed mount broker exists.
    pub fn authorize_mount(
        &self,
        entry_id: &str,
        caller_sids: &[String],
    ) -> VaultAuthorizeMountResponse {
        let state = match self.state.lock() {
            Ok(s) => s,
            Err(_) => return denied(VaultMountDenial::NotAuthorized),
        };
        if state.status.validation_state != VaultValidationState::Current {
            return denied(VaultMountDenial::NotAuthorized);
        }
        let Some(active) = state.active.as_ref() else {
            return denied(VaultMountDenial::NotAuthorized);
        };
        let Some(entry) = active
            .policy
            .entries
            .iter()
            .find(|entry| entry.id == entry_id)
        else {
            return denied(VaultMountDenial::NotAuthorized);
        };
        let Some(resolved) = active
            .resolved
            .iter()
            .find(|resolved| resolved.id == entry.id)
        else {
            return denied(VaultMountDenial::NotAuthorized);
        };
        if !state.access_directory_healthy
            || fleet_group_member_sids(entry, &state.access_directory).is_some_and(|members| {
                !caller_sids.iter().any(|sid| members.contains(sid.as_str()))
            })
        {
            return denied(VaultMountDenial::NotAuthorized);
        }
        if !self
            .fs
            .stable_file_identity(Path::new(&entry.container_path))
            .map(|identity| identity == resolved.identity)
            .unwrap_or(false)
        {
            return denied(VaultMountDenial::NotAuthorized);
        }
        let allowed = resolved
            .authorization_grants
            .iter()
            .filter(|grant| caller_sids.iter().any(|sid| sid == &grant.sid))
            .map(|grant| grant.access)
            .max_by_key(|access| matches!(access, VaultAccess::Write));
        match allowed {
            Some(access) => VaultAuthorizeMountResponse {
                allowed: true,
                launch_ready: true,
                denial_reason: None,
                mode: Some(access),
                presentation: Some(entry.mount.presentation),
                preferred_letter: entry.mount.preferred_letter.clone(),
            },
            None => denied(VaultMountDenial::NotAuthorized),
        }
    }

    fn resolve_and_plan(
        &self,
        policy: &VaultAccessPolicy,
    ) -> Result<Vec<(VaultAccessEntry, VaultAclPlan)>, VaultError> {
        let access_directory = self
            .state
            .lock()
            .map_err(|_| VaultError::Persistence)?
            .access_directory
            .clone();
        self.resolve_and_plan_with_access_directory(policy, &access_directory)
    }

    fn resolve_and_plan_with_access_directory(
        &self,
        policy: &VaultAccessPolicy,
        access_directory: &VaultAccessDirectory,
    ) -> Result<Vec<(VaultAccessEntry, VaultAclPlan)>, VaultError> {
        let resolved = policy
            .entries
            .iter()
            .map(|entry| {
                let container = PathBuf::from(&entry.container_path);
                let identity = self.fs.stable_file_identity(&container)?;
                if let Some(expected) = &entry.container_identity {
                    if expected != &identity {
                        return Err(VaultError::ContainerIdentity);
                    }
                }
                // Keep compatibility group memberships synchronized, but grant
                // file access to exact current users so old tokens cannot retain it.
                let mut grants = Vec::new();
                let mut authorization_grants = Vec::new();
                let mut read_members = Vec::new();
                let mut write_members = Vec::new();
                let mut managed_groups = Vec::new();
                if let Some(members) =
                    access_directory_group_members(access_directory, &entry.owner_account)
                {
                    for member_sid in members {
                        merge_grant(&mut grants, member_sid.clone(), VaultAccess::Write);
                        merge_grant(
                            &mut authorization_grants,
                            member_sid.clone(),
                            VaultAccess::Write,
                        );
                    }
                } else {
                    let owner = self.principals.resolve_principal(&entry.owner_account)?;
                    match owner.kind {
                        PrincipalKind::User
                            if entry.primary_owner_sid.is_none()
                                || entry.primary_owner_sid.as_deref()
                                    == Some(owner.sid.as_str()) =>
                        {
                            write_members.push(owner.sid.clone());
                            merge_grant(&mut grants, owner.sid.clone(), VaultAccess::Write);
                            merge_grant(&mut authorization_grants, owner.sid, VaultAccess::Write);
                        }
                        // Legacy policy records did not carry an immutable
                        // primary-owner SID. Keep them mount-compatible until
                        // their owner saves them once; new records with a SID
                        // may never nominate a group or a mismatched user.
                        PrincipalKind::Group if entry.primary_owner_sid.is_none() => {
                            merge_grant(&mut grants, owner.sid.clone(), VaultAccess::Write);
                            merge_grant(&mut authorization_grants, owner.sid, VaultAccess::Write);
                        }
                        _ => return Err(VaultError::Validation),
                    }
                }
                for grant in &entry.grants {
                    if let Some(members) =
                        access_directory_group_members(access_directory, &grant.principal_name)
                    {
                        // Do not retain the local-group SID in the container
                        // or mounted-root DACL. An existing Windows session
                        // can carry that SID after the member was removed.
                        // Exact member SIDs make the removal effective as
                        // soon as this plan is applied, without a logoff.
                        for member_sid in members {
                            merge_grant(&mut grants, member_sid.clone(), grant.access);
                            merge_grant(
                                &mut authorization_grants,
                                member_sid.clone(),
                                grant.access,
                            );
                        }
                        continue;
                    }
                    let principal = self.principals.resolve_principal(&grant.principal_name)?;
                    if principal.kind == PrincipalKind::User {
                        merge_grant(&mut grants, principal.sid.clone(), grant.access);
                        merge_grant(
                            &mut authorization_grants,
                            principal.sid.clone(),
                            grant.access,
                        );
                        match grant.access {
                            VaultAccess::Read => read_members.push(principal.sid),
                            VaultAccess::Write => write_members.push(principal.sid),
                        }
                        continue;
                    }
                    let sid = principal.sid;
                    merge_grant(&mut grants, sid.clone(), grant.access);
                    merge_grant(&mut authorization_grants, sid, grant.access);
                }
                if let Some(members) = fleet_group_member_sids(entry, access_directory) {
                    grants.retain(|grant| members.contains(grant.sid.as_str()));
                    authorization_grants.retain(|grant| members.contains(grant.sid.as_str()));
                    read_members.retain(|sid| members.contains(sid.as_str()));
                    write_members.retain(|sid| members.contains(sid.as_str()));
                }
                for (access, members) in [
                    (VaultAccess::Read, &mut read_members),
                    (VaultAccess::Write, &mut write_members),
                ] {
                    members.sort();
                    members.dedup();
                    if members.is_empty() {
                        continue;
                    }
                    let group = managed_group_name(&entry.id, access);
                    managed_groups.push(GroupMembershipPlan {
                        group,
                        members: members.clone(),
                        access,
                    });
                }
                let mut entry = entry.clone();
                entry.container_identity = Some(identity);
                let parent = container
                    .parent()
                    .ok_or(VaultError::Validation)?
                    .to_path_buf();
                Ok((
                    entry,
                    VaultAclPlan {
                        parent,
                        container,
                        grants,
                        authorization_grants,
                        managed_groups,
                    },
                ))
            })
            .collect::<Result<Vec<_>, VaultError>>()?;
        let mut identities = HashSet::new();
        if resolved.iter().any(|(entry, _)| {
            !identities.insert(entry.container_identity.as_deref().unwrap_or_default())
        }) {
            return Err(VaultError::Validation);
        }
        Ok(resolved)
    }

    /// Re-materialize active Fleet policies after an access-directory group
    /// changed. This increments the protected policy version and replaces the
    /// backing-file ACL with exact current member SIDs. Active Vaults must
    /// already be dismounted by the caller before invoking this method.
    pub fn refresh_active_policy_for_access_directory_change(
        &self,
        applied_at: i64,
    ) -> Result<VaultPolicyStatus, VaultError> {
        let mut policy = {
            let state = self.state.lock().map_err(|_| VaultError::Persistence)?;
            let Some(active) = state.active.as_ref() else {
                return Ok(state.status.clone());
            };
            active.policy.clone()
        };
        policy.expected_previous_version = policy.version;
        policy.version = policy
            .version
            .checked_add(1)
            .ok_or(VaultError::Validation)?;
        self.apply(policy, applied_at)
    }

    /// Reports whether the active policy names a service-managed Access
    /// control group. This also lets a no-op Save Group migrate an older
    /// group-SID policy to exact user-SID ACLs once, without asking an
    /// administrator to artificially add and remove a member.
    pub fn active_policy_uses_access_directory_group(&self) -> bool {
        let Ok(state) = self.state.lock() else {
            return false;
        };
        let Some(active) = state.active.as_ref() else {
            return false;
        };
        let group_names = state
            .access_directory
            .groups
            .iter()
            .map(|group| group.local_group.as_str())
            .collect::<Vec<_>>();
        active.policy.entries.iter().any(|entry| {
            std::iter::once(entry.owner_account.as_str())
                .chain(
                    entry
                        .grants
                        .iter()
                        .map(|grant| grant.principal_name.as_str()),
                )
                .any(|principal| {
                    let local_name = principal.rsplit('\\').next().unwrap_or(principal);
                    group_names
                        .iter()
                        .any(|group| group.eq_ignore_ascii_case(local_name))
                })
        })
    }

    /// The policy file is the authoritative registry for both backend-created
    /// and manually selected containers. Normalize every supplied existing
    /// path before validation and persistence so `D:\\Vault\\sales`, a
    /// differently-cased spelling, and an extended-path spelling cannot form
    /// stale duplicate registrations. No filename extension is consulted:
    /// engine format validation happens at unlock time because it may require
    /// credentials, while this service verifies safe file identity and ACL
    /// readback before accepting a policy.
    fn normalize_policy_paths(&self, policy: &mut VaultAccessPolicy) -> Result<bool, VaultError> {
        let mut changed = false;
        for entry in &mut policy.entries {
            let normalized = self
                .fs
                .normalize_existing_container_path(Path::new(&entry.container_path))?;
            let normalized = normalized.to_string_lossy().into_owned();
            if entry.container_path != normalized {
                entry.container_path = normalized;
                changed = true;
            }
        }
        Ok(changed)
    }

    /// Upgrade legacy records to the immutable owner SID without trusting a
    /// WebView profile.  A non-Windows/unit-test resolver may intentionally
    /// use synthetic IDs, so only a real SID is persisted; unsupported legacy
    /// records stay usable by their old grant policy until an explicit save.
    fn migrate_primary_owner_sids(
        &self,
        persisted: &mut PersistedPolicy,
    ) -> Result<bool, VaultError> {
        let mut changed = false;
        for entry in &mut persisted.policy.entries {
            if entry.primary_owner_sid.is_some() {
                continue;
            }
            let owner = self.principals.resolve_principal(&entry.owner_account)?;
            if owner.kind == PrincipalKind::User && valid_windows_sid(&owner.sid) {
                entry.primary_owner_sid = Some(owner.sid);
                changed = true;
            }
        }
        Ok(changed)
    }

    /// Build revoke plans solely from previously persisted, resolved facts.
    /// A removed principal or deleted container must not prevent an
    /// administrator from removing a different entry from the same policy.
    fn removed_entry_plans(
        &self,
        active: &PersistedPolicy,
        replacement: &[(VaultAccessEntry, VaultAclPlan)],
    ) -> Result<Vec<(VaultAclPlan, String)>, VaultError> {
        let retained_ids = replacement
            .iter()
            .map(|(entry, _)| entry.id.as_str())
            .collect::<HashSet<_>>();
        let retained_identities = replacement
            .iter()
            .filter_map(|(entry, _)| entry.container_identity.as_deref())
            .collect::<HashSet<_>>();
        active
            .policy
            .entries
            .iter()
            .filter(|entry| {
                let replacement_entry = replacement
                    .iter()
                    .find(|(candidate, _)| candidate.id == entry.id)
                    .map(|(candidate, _)| candidate);
                let active_identity = active
                    .resolved
                    .iter()
                    .find(|resolved| resolved.id == entry.id)
                    .map(|resolved| resolved.identity.as_str());
                // Retaining an ID only retains its former ACL when the entry
                // still names the same backing container. An Edit that moves
                // a Vault to another file must revoke the old file just like
                // an explicit Remove does.
                (!retained_ids.contains(entry.id.as_str())
                    || replacement_entry.is_some_and(|candidate| {
                        container_policy_key(&candidate.container_path)
                            != container_policy_key(&entry.container_path)
                    }))
                    // A hard-link, canonical spelling, or other filesystem
                    // alias may change the path while retaining the exact
                    // same backing file. The replacement just applied its
                    // ACL; decommissioning the old spelling would revoke it.
                    && !active_identity.is_some_and(|identity| retained_identities.contains(identity))
            })
            .map(|entry| {
                let resolved = active
                    .resolved
                    .iter()
                    .find(|resolved| resolved.id == entry.id)
                    .ok_or(VaultError::Validation)?;
                let container = PathBuf::from(&entry.container_path);
                let parent = container
                    .parent()
                    .ok_or(VaultError::Validation)?
                    .to_path_buf();
                Ok((
                    VaultAclPlan {
                        parent,
                        container,
                        grants: resolved
                            .grants
                            .iter()
                            .map(|grant| ResolvedGrant {
                                sid: grant.sid.clone(),
                                access: grant.access,
                            })
                            .collect(),
                        authorization_grants: Vec::new(),
                        managed_groups: [VaultAccess::Read, VaultAccess::Write]
                            .into_iter()
                            .map(|access| GroupMembershipPlan {
                                group: managed_group_name(&entry.id, access),
                                members: Vec::new(),
                                access,
                            })
                            .collect(),
                    },
                    resolved.identity.clone(),
                ))
            })
            .collect()
    }

    /// Internal bounded group reconciliation; the legacy raw RPC is retired.
    /// Runtime callers authorize against the protected directory first.
    /// Per-group failures remain in-band for the verified save path to roll back.
    #[cfg(test)]
    pub fn reconcile_access_groups(
        &self,
        groups: &[wincmd_shared::vault_access::VaultAccessGroupInput],
    ) -> Result<Vec<wincmd_shared::vault_access::VaultAccessGroupResult>, VaultError> {
        self.reconcile_access_groups_before_change(groups, || Ok(()))
    }

    /// Calls the mutation guard before the first membership change. The
    /// authenticated directory save checks mounted state before reaching this.
    pub fn reconcile_access_groups_before_change<F>(
        &self,
        groups: &[wincmd_shared::vault_access::VaultAccessGroupInput],
        mut before_change: F,
    ) -> Result<Vec<wincmd_shared::vault_access::VaultAccessGroupResult>, VaultError>
    where
        F: FnMut() -> Result<(), VaultError>,
    {
        if groups.len() > MAX_RECONCILE_GROUPS {
            return Err(VaultError::Validation);
        }
        let mut checked_for_change = false;
        groups
            .iter()
            .map(|group| {
                self.reconcile_one_access_group(group, &mut checked_for_change, &mut before_change)
            })
            .collect()
    }

    fn reconcile_one_access_group<F>(
        &self,
        group: &wincmd_shared::vault_access::VaultAccessGroupInput,
        checked_for_change: &mut bool,
        before_change: &mut F,
    ) -> Result<wincmd_shared::vault_access::VaultAccessGroupResult, VaultError>
    where
        F: FnMut() -> Result<(), VaultError>,
    {
        use wincmd_shared::vault_access::{VaultAccessGroupResult, VaultAccessGroupState};

        if !valid_admin_group_name(&group.local_group) {
            return Ok(VaultAccessGroupResult {
                local_group: group.local_group.clone(),
                state: VaultAccessGroupState::Failed,
                error: Some("invalid local group name".to_string()),
            });
        }
        if group.member_sids.len() > MAX_RECONCILE_GROUP_MEMBERS {
            return Ok(VaultAccessGroupResult {
                local_group: group.local_group.clone(),
                state: VaultAccessGroupState::Failed,
                error: Some("too many members".to_string()),
            });
        }

        let mut members = group.member_sids.clone();
        members.sort();
        members.dedup();

        // A before-snapshot is the only way to tell "just created" and
        // "already exact" apart from "membership changed" — reconciliation
        // alone only proves the post-state is exact.
        let plan = GroupMembershipPlan {
            group: group.local_group.clone(),
            members: members.clone(),
            // `access` is unused by the snapshot/reconcile seam below (it
            // only matters for the vault-policy managed-group path); this
            // admin-group batch has no read/write concept of its own.
            access: VaultAccess::Read,
        };
        let before = match self.groups.snapshot(std::slice::from_ref(&plan)) {
            Ok(snapshots) => snapshots.into_iter().next(),
            Err(error) => {
                return Ok(VaultAccessGroupResult {
                    local_group: group.local_group.clone(),
                    state: VaultAccessGroupState::Failed,
                    error: Some(group_error_reason(error)),
                });
            }
        };

        let changed = match &before {
            Some(snapshot) => {
                !snapshot.existed || {
                    let mut before_members = snapshot.members.clone();
                    before_members.sort();
                    before_members != members
                }
            }
            // The snapshot contract is one entry per plan. If an adapter
            // breaks that contract, run the mutation guard before proceeding.
            None => true,
        };
        if changed && !*checked_for_change {
            before_change()?;
            *checked_for_change = true;
        }

        if let Err(error) = self
            .groups
            .reconcile_exact_members(&group.local_group, &members)
        {
            return Ok(VaultAccessGroupResult {
                local_group: group.local_group.clone(),
                state: VaultAccessGroupState::Failed,
                error: Some(group_error_reason(error)),
            });
        }

        let state = match before {
            Some(snapshot) if !snapshot.existed => VaultAccessGroupState::Created,
            Some(_) if !changed => VaultAccessGroupState::Unchanged,
            // Defensive: `snapshot()` returns one entry per plan by
            // contract, so this should be unreachable in practice.
            Some(_) | None => VaultAccessGroupState::Updated,
        };

        Ok(VaultAccessGroupResult {
            local_group: group.local_group.clone(),
            state,
            error: None,
        })
    }

    fn policy_rollback_error(state: &State, original: VaultError) -> VaultError {
        if state.status.validation_state == VaultValidationState::Degraded
            && state.rollback_recovery.is_none()
        {
            VaultError::RollbackUnverified
        } else {
            original
        }
    }

    fn policy_rollback_checkpoint_for_mutation(
        &self,
        state: &State,
        clearing: bool,
        captured_identities: &[(PathBuf, String)],
    ) -> Result<PolicyRollbackCapture, VaultError> {
        // Identity guards are required even when an explicitly authorized
        // repair has no trustworthy durable rollback checkpoint.
        let mut target_identities = captured_identities.to_vec();
        for active in state.active.iter() {
            for entry in &active.policy.entries {
                let path = PathBuf::from(&entry.container_path);
                if target_identities
                    .iter()
                    .any(|(existing, _)| existing == &path)
                {
                    continue;
                }
                let resolved = active
                    .resolved
                    .iter()
                    .find(|resolved| resolved.id == entry.id)
                    .ok_or(VaultError::ContainerIdentity)?;
                target_identities.push((path, resolved.identity.clone()));
            }
        }
        self.fs
            .verify_policy_storage(self.path.parent().ok_or(VaultError::Persistence)?)?;
        let checkpoint = match self.policy_rollback_checkpoint(state) {
            Ok(checkpoint) => checkpoint,
            // Existing explicit administrative repair may have migrated cached
            // grants differing from its legacy durable record. It receives no
            // automatic-recovery proof, but retains every target identity guard.
            Err(_)
                if state.status.validation_state == VaultValidationState::Degraded
                    && state.rollback_recovery.is_none()
                    && state.access_directory_healthy =>
            {
                None
            }
            // Existing authorized full revocation remains idempotent when its
            // record is already absent. Never reconstruct it automatically.
            Err(_)
                if clearing
                    && self
                        .fs
                        .read(&self.path)
                        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
            {
                None
            }
            Err(error) => return Err(error),
        };
        Ok(PolicyRollbackCapture {
            checkpoint,
            target_identities,
        })
    }
    fn policy_rollback_checkpoint(
        &self,
        state: &State,
    ) -> Result<Option<PolicyRollbackCheckpoint>, VaultError> {
        if !state.access_directory_healthy {
            return Err(VaultError::Persistence);
        }
        self.fs
            .verify_policy_storage(self.path.parent().ok_or(VaultError::Persistence)?)?;
        let policy_bytes = match self.fs.read(&self.path) {
            Ok(bytes) => {
                let active = state.active.as_ref().ok_or(VaultError::Persistence)?;
                let persisted: PersistedPolicy =
                    serde_json::from_slice(&bytes).map_err(|_| VaultError::Persistence)?;
                if serde_json::to_value(&persisted).map_err(|_| VaultError::Persistence)?
                    != serde_json::to_value(active).map_err(|_| VaultError::Persistence)?
                {
                    return Err(VaultError::Persistence);
                }
                Some(bytes)
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound && state.active.is_none() =>
            {
                None
            }
            Err(_) => return Err(VaultError::Persistence),
        };
        let directory_bytes = match self.fs.read(&self.access_directory_path) {
            Ok(bytes) => {
                let directory: VaultAccessDirectory =
                    serde_json::from_slice(&bytes).map_err(|_| VaultError::Persistence)?;
                if !valid_access_directory(&directory)
                    || serde_json::to_value(&directory).map_err(|_| VaultError::Persistence)?
                        != serde_json::to_value(&state.access_directory)
                            .map_err(|_| VaultError::Persistence)?
                {
                    return Err(VaultError::Persistence);
                }
                Some(bytes)
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && state.access_directory == empty_access_directory() =>
            {
                None
            }
            Err(_) => return Err(VaultError::Persistence),
        };
        Ok(Some(PolicyRollbackCheckpoint {
            policy_bytes,
            directory_bytes,
        }))
    }

    fn policy_bytes_match(&self, expected: Option<&[u8]>) -> bool {
        match (self.fs.read(&self.path), expected) {
            (Ok(current), Some(expected)) => current == expected,
            (Err(error), None) => error.kind() == std::io::ErrorKind::NotFound,
            _ => false,
        }
    }

    fn rollback_after_apply(
        &self,
        state: &mut State,
        snapshots: &[AclSnapshot],
        group_snapshots: &[GroupMembershipSnapshot],
        capture: &PolicyRollbackCapture,
    ) {
        state.rollback_recovery = None;
        let targets_match = snapshots.iter().all(|snapshot| {
            capture
                .target_identities
                .iter()
                .find(|(path, _)| path == &snapshot.path)
                .is_some_and(|(path, identity)| {
                    self.fs
                        .stable_file_identity(path)
                        .is_ok_and(|current| current == *identity)
                })
        });
        // Never restore a path that now identifies a different file. Keep the
        // failure explicit rather than applying an old DACL to a replacement.
        let result = if targets_match {
            self.acls
                .restore_verified(snapshots, &capture.target_identities)
        } else {
            Err(VaultError::ContainerIdentity)
        };
        let groups_restored = self.groups.restore(group_snapshots);
        state.status = match state.active.as_ref() {
            Some(active) => status_for(
                active,
                VaultValidationState::Degraded,
                if result.is_ok() {
                    VaultEntryResult::AclApplyFailed
                } else {
                    VaultEntryResult::AclReadbackFailed
                },
            ),
            None => VaultPolicyStatus {
                validation_state: VaultValidationState::Degraded,
                ..empty_status()
            },
        };
        // A rejected edit may have restored a completely valid prior policy.
        // Recover only that exact durable state, without replay, migrations,
        // native operations, ACL repair, or an unconditional healthy reset.
        if result.is_err() || groups_restored.is_err() {
            return;
        }
        let Some(checkpoint) = capture.checkpoint.as_ref() else {
            return;
        };
        state.rollback_recovery = Some(PolicyRollbackRecovery {
            checkpoint: checkpoint.clone(),
            snapshots: snapshots.to_vec(),
            group_snapshots: group_snapshots.to_vec(),
            target_identities: capture.target_identities.clone(),
        });
        self.verify_pending_rollback_recovery(state);
    }

    /// Called with the state lock held (and the broker writer lock on the
    /// service read path). A later refresh may retry verification, never the
    /// original mutation or the ACL/group restoration.
    fn verify_pending_rollback_recovery(&self, state: &mut State) {
        if state.status.validation_state != VaultValidationState::Degraded {
            return;
        }
        let Some(recovery) = state.rollback_recovery.as_ref() else {
            return;
        };
        let verified = (|| {
            let current = self
                .policy_rollback_checkpoint(state)?
                .ok_or(VaultError::Persistence)?;
            if current.policy_bytes != recovery.checkpoint.policy_bytes
                || current.directory_bytes != recovery.checkpoint.directory_bytes
            {
                return Err(VaultError::Persistence);
            }
            for (path, expected_identity) in &recovery.target_identities {
                if self.fs.stable_file_identity(path)? != *expected_identity {
                    return Err(VaultError::ContainerIdentity);
                }
            }
            self.acls.verify_restored(&recovery.snapshots)?;
            let plans = recovery
                .group_snapshots
                .iter()
                .map(|group| GroupMembershipPlan {
                    group: group.group.clone(),
                    members: group.members.clone(),
                    access: VaultAccess::Write,
                })
                .collect::<Vec<_>>();
            let readback = self.groups.snapshot(&plans)?;
            if readback.len() != recovery.group_snapshots.len()
                || readback
                    .iter()
                    .zip(&recovery.group_snapshots)
                    .any(|(actual, expected)| {
                        actual.group != expected.group
                            || actual.existed != expected.existed
                            || actual.members != expected.members
                    })
            {
                return Err(VaultError::AclReadback);
            }
            if let Some(active) = state.active.as_ref() {
                self.revalidate_persisted_policy_with_directory(active, &state.access_directory)?;
            }
            Ok::<(), VaultError>(())
        })();
        if verified.is_ok() {
            if let Some(active) = state.active.as_ref() {
                state.status = status_for(
                    active,
                    VaultValidationState::Current,
                    VaultEntryResult::Applied,
                );
            } else {
                // Verified absence is the existing never-applied state, not
                // a fabricated empty/deleted projection from degradation.
                state.status = empty_status();
            }
            state.rollback_recovery = None;
        }
    }
}

fn exclusive_per_user_policy_owner(
    entry: &VaultAccessEntry,
    resolved: &ResolvedEntry,
    owner_sid: &str,
) -> bool {
    entry.mount.presentation == VaultPresentation::PerUser
        && entry.primary_owner_sid.as_deref() == Some(owner_sid)
        && resolved.authorization_grants.len() == 1
        && resolved.authorization_grants[0].sid == owner_sid
}

fn syncthing_lifecycle_allowed(opt_in: Option<bool>) -> bool {
    // Missing is not consent.  The cloud button must write `Some(true)`
    // before the service can contact Syncthing for this Vault.
    opt_in == Some(true)
}

fn syncthing_management_enabled(opt_in: Option<bool>) -> bool {
    opt_in == Some(true)
}

#[cfg(windows)]
pub struct WindowsVaultFs;

#[cfg(windows)]
impl VaultFs for WindowsVaultFs {
    fn verify_policy_storage(&self, dir: &Path) -> Result<(), VaultError> {
        use std::os::windows::fs::MetadataExt;
        let metadata = std::fs::symlink_metadata(dir).map_err(|_| VaultError::Persistence)?;
        if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 {
            return Err(VaultError::Persistence);
        }
        verify_one_acl(dir, &[])
    }
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        std::fs::read(path)
    }
    fn atomic_write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        use std::sync::atomic::{AtomicU64, Ordering};
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);
        let parent = path
            .parent()
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        std::fs::create_dir_all(parent)?;
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        let temp = parent.join(format!(
            ".{name}.{}.{}.tmp",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&temp, bytes)?;
        let moved = unsafe {
            MoveFileExW(
                wide(temp.as_os_str()).as_ptr(),
                wide(path.as_os_str()).as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if moved == 0 {
            let error = std::io::Error::last_os_error();
            let _ = std::fs::remove_file(&temp);
            return Err(error);
        }
        Ok(())
    }
    fn remove(&self, path: &Path) -> std::io::Result<()> {
        std::fs::remove_file(path)
    }
    fn stable_file_identity(&self, path: &Path) -> Result<String, VaultError> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        };
        let file = std::fs::File::open(path).map_err(|_| VaultError::ContainerIdentity)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0 {
            return Err(VaultError::ContainerIdentity);
        }
        Ok(format!(
            "v:{}:i:{}",
            info.dwVolumeSerialNumber,
            ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64
        ))
    }
    fn normalize_existing_container_path(&self, path: &Path) -> Result<PathBuf, VaultError> {
        use std::os::windows::fs::MetadataExt;

        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if !valid_creation_path(path) {
            return Err(VaultError::Validation);
        }
        let metadata =
            std::fs::symlink_metadata(path).map_err(|_| VaultError::ContainerIdentity)?;
        if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(VaultError::ContainerIdentity);
        }
        std::fs::canonicalize(path).map_err(|_| VaultError::ContainerIdentity)
    }
    fn normalize_personal_creation_path(&self, path: &Path) -> Result<PathBuf, VaultError> {
        if !valid_creation_path(path) {
            return Err(VaultError::Validation);
        }
        let parent = path.parent().ok_or(VaultError::Validation)?;
        let parent = std::fs::canonicalize(parent).map_err(|_| VaultError::Validation)?;
        let file_name = path.file_name().ok_or(VaultError::Validation)?;
        if file_name.to_string_lossy().contains(':') {
            return Err(VaultError::Validation);
        }
        Ok(parent.join(file_name))
    }
    fn personal_creation_target_exists(&self, path: &Path) -> Result<bool, VaultError> {
        match std::fs::symlink_metadata(path) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err(VaultError::Validation),
        }
    }
    fn personal_creation_target_identity(&self, path: &Path) -> Result<String, VaultError> {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

        let metadata =
            std::fs::symlink_metadata(path).map_err(|_| VaultError::ContainerIdentity)?;
        if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(VaultError::ContainerIdentity);
        }
        self.stable_file_identity(path)
    }
    fn validate_dedicated_parent(&self, parent: &Path, container: &Path) -> Result<(), VaultError> {
        let parent = std::fs::canonicalize(parent).map_err(|_| VaultError::Validation)?;
        let container = std::fs::canonicalize(container).map_err(|_| VaultError::Validation)?;
        if parent.parent().is_none() {
            return Err(VaultError::Validation);
        }
        let mut entries = std::fs::read_dir(&parent).map_err(|_| VaultError::Validation)?;
        let only_entry = entries
            .next()
            .transpose()
            .map_err(|_| VaultError::Validation)?
            .ok_or(VaultError::Validation)?
            .path();
        if entries.next().is_some()
            || std::fs::canonicalize(only_entry).map_err(|_| VaultError::Validation)? != container
        {
            return Err(VaultError::Validation);
        }
        Ok(())
    }
}

#[cfg(windows)]
pub struct WindowsPrincipalResolver;

#[cfg(windows)]
impl PrincipalResolver for WindowsPrincipalResolver {
    fn resolve_sid(&self, name: &str) -> Result<String, VaultError> {
        lookup_account_sid(name)
    }
    fn resolve_principal(&self, name: &str) -> Result<ResolvedPrincipal, VaultError> {
        let (sid, use_type) = lookup_account(name)?;
        // Users (including computer/service accounts) are safe managed-group
        // members. Groups/aliases/well-known groups stay direct ACL grants.
        let kind = if use_type == 1 || use_type == 9 {
            PrincipalKind::User
        } else {
            PrincipalKind::Group
        };
        Ok(ResolvedPrincipal { sid, kind })
    }
}

#[cfg(windows)]
fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    value.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn lookup_account_sid(name: &str) -> Result<String, VaultError> {
    lookup_account(name).map(|(sid, _)| sid)
}

#[cfg(windows)]
fn lookup_account(
    name: &str,
) -> Result<(String, windows_sys::Win32::Security::SID_NAME_USE), VaultError> {
    use windows_sys::Win32::Security::{LookupAccountNameW, PSID, SID_NAME_USE};
    let original_name = name.to_string();
    let name = wide(std::ffi::OsStr::new(name));
    let mut sid_len = 0u32;
    let mut domain_len = 0u32;
    let mut use_type = 0i32 as SID_NAME_USE;
    unsafe {
        LookupAccountNameW(
            std::ptr::null(),
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut sid_len,
            std::ptr::null_mut(),
            &mut domain_len,
            &mut use_type,
        );
    }
    if sid_len == 0 {
        return Err(VaultError::PrincipalResolution(original_name));
    }
    let mut sid = vec![0u8; sid_len as usize];
    let mut domain = vec![0u16; domain_len as usize + 1];
    if unsafe {
        LookupAccountNameW(
            std::ptr::null(),
            name.as_ptr(),
            sid.as_mut_ptr() as PSID,
            &mut sid_len,
            domain.as_mut_ptr(),
            &mut domain_len,
            &mut use_type,
        )
    } == 0
    {
        return Err(VaultError::PrincipalResolution(original_name));
    }
    sid_to_string(sid.as_mut_ptr() as PSID)
        .map(|sid| (sid, use_type))
        .ok_or(VaultError::PrincipalResolution(original_name))
}

/// Resolve a durable SID into a Windows account label without accepting a
/// renderer-provided name. The domain prefix keeps same-named local and domain
/// accounts distinguishable in the primary-owner picker.
#[cfg(windows)]
pub fn account_label_for_sid(sid_text: &str) -> Option<String> {
    lookup_account_by_sid(sid_text).map(|account| account.display_name)
}

#[cfg(windows)]
struct SidAccount {
    display_name: String,
    kind: PrincipalKind,
}

#[cfg(windows)]
fn lookup_account_by_sid(sid_text: &str) -> Option<SidAccount> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
    use windows_sys::Win32::Security::{LookupAccountSidW, PSID, SID_NAME_USE};

    let sid_text = wide(std::ffi::OsStr::new(sid_text));
    let mut sid: PSID = std::ptr::null_mut();
    if unsafe { ConvertStringSidToSidW(sid_text.as_ptr(), &mut sid) } == 0 || sid.is_null() {
        return None;
    }
    struct LocalSid(PSID);
    impl Drop for LocalSid {
        fn drop(&mut self) {
            unsafe { LocalFree(self.0 as _) };
        }
    }
    let _sid = LocalSid(sid);
    let mut name_len = 0u32;
    let mut domain_len = 0u32;
    let mut use_type = 0i32 as SID_NAME_USE;
    unsafe {
        LookupAccountSidW(
            std::ptr::null(),
            sid,
            std::ptr::null_mut(),
            &mut name_len,
            std::ptr::null_mut(),
            &mut domain_len,
            &mut use_type,
        );
    }
    if name_len == 0 {
        return None;
    }
    let mut name = vec![0u16; name_len as usize + 1];
    let mut domain = vec![0u16; domain_len as usize + 1];
    if unsafe {
        LookupAccountSidW(
            std::ptr::null(),
            sid,
            name.as_mut_ptr(),
            &mut name_len,
            domain.as_mut_ptr(),
            &mut domain_len,
            &mut use_type,
        )
    } == 0
    {
        return None;
    }
    let name = String::from_utf16_lossy(&name[..name_len as usize]);
    let domain = String::from_utf16_lossy(&domain[..domain_len as usize]);
    if name.trim().is_empty() {
        return None;
    }
    let display_name = if domain.trim().is_empty() {
        name
    } else {
        format!("{domain}\\{name}")
    };
    let kind = if use_type == 1 || use_type == 9 {
        PrincipalKind::User
    } else {
        PrincipalKind::Group
    };
    Some(SidAccount { display_name, kind })
}

/// List direct local Administrators members as safe private-Vault primary
/// owners. The built-in group is identified by SID first, so this works on
/// Windows installations where the group has been localized or renamed.
#[cfg(windows)]
pub fn local_administrator_principals() -> Result<Vec<VaultKnownPrincipal>, VaultError> {
    const BUILTIN_ADMINISTRATORS_SID: &str = "S-1-5-32-544";
    let group = lookup_account_by_sid(BUILTIN_ADMINISTRATORS_SID)
        .ok_or_else(|| VaultError::PrincipalResolution("local administrators".to_owned()))?;
    // NetLocalGroupGetMembers needs the local alias, not DOMAIN\alias.
    let group_name = group
        .display_name
        .rsplit('\\')
        .next()
        .unwrap_or(&group.display_name);
    let members = local_group_members(group_name)?
        .ok_or_else(|| VaultError::PrincipalResolution("local administrators".to_owned()))?;
    let mut principals = members
        .into_iter()
        .filter_map(|sid| {
            let account = lookup_account_by_sid(&sid)?;
            (account.kind == PrincipalKind::User).then_some(VaultKnownPrincipal {
                sid,
                display_name: account.display_name,
                is_local_administrator: true,
            })
        })
        .collect::<Vec<_>>();
    principals.sort_by(|left, right| left.display_name.cmp(&right.display_name));
    Ok(principals)
}

/// `NetLocalGroupAdd` reports an existing *local* group as
/// `ERROR_ALIAS_EXISTS`; `NERR_GroupExists` is what the *global* group API
/// returns. Both mean "already there", which is success for us: the caller
/// owns the group — a deterministic `WC-Vault-*` name or an
/// administrator-authored access group — and its membership is exactly
/// reconciled immediately afterwards.
///
/// Accepting only `NERR_GroupExists` made every reconcile after the very
/// first one fail and leave membership silently unchanged, which unit tests
/// could not catch because they run against a fake reconciler. Kept as a
/// pure function so that regression stays covered.
const ERROR_ALIAS_EXISTS: u32 = 1379;
const NERR_GROUP_EXISTS: u32 = 2223;

fn local_group_add_status_is_ok(status: u32) -> bool {
    status == 0 || status == ERROR_ALIAS_EXISTS || status == NERR_GROUP_EXISTS
}

#[cfg(windows)]
pub struct WindowsLocalGroupReconciler;

#[cfg(windows)]
impl LocalGroupReconciler for WindowsLocalGroupReconciler {
    fn reconcile_exact_members(
        &self,
        group: &str,
        member_sids: &[String],
    ) -> Result<(), VaultError> {
        ensure_local_group(group)?;
        let current = local_group_members(group)?
            .ok_or_else(|| VaultError::PrincipalResolution(group.to_string()))?;
        let desired: std::collections::HashSet<_> = member_sids.iter().cloned().collect();
        let remove = current.difference(&desired).cloned().collect::<Vec<_>>();
        let add = desired.difference(&current).cloned().collect::<Vec<_>>();
        if !remove.is_empty() {
            set_local_group_members(group, &remove, false)?;
        }
        if !add.is_empty() {
            set_local_group_members(group, &add, true)?;
        }
        if local_group_members(group)? != Some(desired) {
            return Err(VaultError::PrincipalResolution(group.to_string()));
        }
        Ok(())
    }
    fn snapshot(
        &self,
        plans: &[GroupMembershipPlan],
    ) -> Result<Vec<GroupMembershipSnapshot>, VaultError> {
        let mut seen = std::collections::HashSet::new();
        plans
            .iter()
            .filter(|plan| seen.insert(plan.group.clone()))
            .map(|plan| {
                let Some(current) = local_group_members(&plan.group)? else {
                    return Ok(GroupMembershipSnapshot {
                        group: plan.group.clone(),
                        members: vec![],
                        existed: false,
                    });
                };
                let mut members = current.into_iter().collect::<Vec<_>>();
                members.sort();
                Ok(GroupMembershipSnapshot {
                    group: plan.group.clone(),
                    members,
                    existed: true,
                })
            })
            .collect()
    }
    fn delete_service_owned_group(&self, group: &str) -> Result<(), VaultError> {
        delete_local_group(group)?;
        if local_group_members(group)?.is_some() {
            return Err(VaultError::PrincipalResolution(group.to_string()));
        }
        Ok(())
    }
    fn restore(&self, snapshots: &[GroupMembershipSnapshot]) -> Result<(), VaultError> {
        for snapshot in snapshots {
            if snapshot.existed {
                self.reconcile_exact_members(&snapshot.group, &snapshot.members)?;
            } else {
                delete_local_group(&snapshot.group)?;
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
fn ensure_local_group(group: &str) -> Result<(), VaultError> {
    use windows_sys::Win32::NetworkManagement::NetManagement::{
        NetLocalGroupAdd, LOCALGROUP_INFO_1,
    };
    let mut name = wide(std::ffi::OsStr::new(group));
    let info = LOCALGROUP_INFO_1 {
        lgrpi1_name: name.as_mut_ptr(),
        lgrpi1_comment: std::ptr::null_mut(),
    };
    let status = unsafe {
        NetLocalGroupAdd(
            std::ptr::null(),
            1,
            &info as *const _ as *const u8,
            std::ptr::null_mut(),
        )
    };
    if local_group_add_status_is_ok(status) {
        Ok(())
    } else {
        Err(VaultError::PrincipalResolution(group.to_string()))
    }
}

#[cfg(windows)]
fn local_group_members(
    group: &str,
) -> Result<Option<std::collections::HashSet<String>>, VaultError> {
    use windows_sys::Win32::NetworkManagement::NetManagement::{
        NetApiBufferFree, NetLocalGroupGetMembers, LOCALGROUP_MEMBERS_INFO_0, MAX_PREFERRED_LENGTH,
    };
    let name = wide(std::ffi::OsStr::new(group));
    let mut buffer: *mut u8 = std::ptr::null_mut();
    let mut read = 0u32;
    let mut total = 0u32;
    let status = unsafe {
        NetLocalGroupGetMembers(
            std::ptr::null(),
            name.as_ptr(),
            0,
            &mut buffer,
            MAX_PREFERRED_LENGTH,
            &mut read,
            &mut total,
            std::ptr::null_mut(),
        )
    };
    // NERR_GroupNotFound: caller may be taking a pre-create transaction
    // snapshot; this is represented explicitly so rollback can delete it.
    if status == 2220 {
        return Ok(None);
    }
    if status != 0 || (read != 0 && buffer.is_null()) {
        return Err(VaultError::PrincipalResolution(group.to_string()));
    }
    let mut members = std::collections::HashSet::new();
    if !buffer.is_null() {
        let rows = unsafe {
            std::slice::from_raw_parts(buffer as *const LOCALGROUP_MEMBERS_INFO_0, read as usize)
        };
        for row in rows {
            members.insert(
                sid_to_string(row.lgrmi0_sid)
                    .ok_or_else(|| VaultError::PrincipalResolution(group.to_string()))?,
            );
        }
        unsafe {
            NetApiBufferFree(buffer as _);
        }
    }
    Ok(Some(members))
}

#[cfg(windows)]
fn delete_local_group(group: &str) -> Result<(), VaultError> {
    use windows_sys::Win32::NetworkManagement::NetManagement::NetLocalGroupDel;
    let name = wide(std::ffi::OsStr::new(group));
    let status = unsafe { NetLocalGroupDel(std::ptr::null(), name.as_ptr()) };
    if status == 0 || status == 2220 {
        Ok(())
    } else {
        Err(VaultError::PrincipalResolution(group.to_string()))
    }
}

#[cfg(windows)]
fn set_local_group_members(group: &str, sids: &[String], add: bool) -> Result<(), VaultError> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::NetworkManagement::NetManagement::{
        NetLocalGroupAddMembers, NetLocalGroupDelMembers, LOCALGROUP_MEMBERS_INFO_0,
    };
    use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
    let name = wide(std::ffi::OsStr::new(group));
    let mut allocated = Vec::with_capacity(sids.len());
    for value in sids {
        let text = wide(std::ffi::OsStr::new(value));
        let mut sid = std::ptr::null_mut();
        // A malformed member SID string is never surfaced itself (it is
        // caller/service-derived, not admin-typed); attribute the failure to
        // the group being reconciled instead.
        if unsafe { ConvertStringSidToSidW(text.as_ptr(), &mut sid) } == 0 {
            return Err(VaultError::PrincipalResolution(group.to_string()));
        }
        allocated.push(sid);
    }
    let rows = allocated
        .iter()
        .map(|sid| LOCALGROUP_MEMBERS_INFO_0 { lgrmi0_sid: *sid })
        .collect::<Vec<_>>();
    let status = unsafe {
        if add {
            NetLocalGroupAddMembers(
                std::ptr::null(),
                name.as_ptr(),
                0,
                rows.as_ptr() as *const u8,
                rows.len() as u32,
            )
        } else {
            NetLocalGroupDelMembers(
                std::ptr::null(),
                name.as_ptr(),
                0,
                rows.as_ptr() as *const u8,
                rows.len() as u32,
            )
        }
    };
    for sid in allocated {
        unsafe {
            LocalFree(sid as _);
        }
    }
    if status == 0 {
        Ok(())
    } else {
        Err(VaultError::PrincipalResolution(group.to_string()))
    }
}

#[cfg(windows)]
pub(crate) fn sid_to_string(sid: windows_sys::Win32::Security::PSID) -> Option<String> {
    use windows_sys::Win32::{
        Foundation::LocalFree, Security::Authorization::ConvertSidToStringSidW,
    };
    let mut raw = std::ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut raw) } == 0 {
        return None;
    }
    let len = unsafe { (0..).take_while(|i| *raw.add(*i) != 0).count() };
    let result = String::from_utf16(unsafe { std::slice::from_raw_parts(raw, len) }).ok();
    unsafe {
        LocalFree(raw as _);
    }
    result
}

#[cfg(windows)]
pub struct WindowsAclApplier;

#[cfg(windows)]
impl AclApplier for WindowsAclApplier {
    fn apply_and_verify(&self, plan: &VaultAclPlan) -> Result<(), VaultError> {
        apply_one_acl(&plan.container, &plan.grants)?;
        Ok(())
    }
    fn snapshot(&self, plan: &VaultAclPlan) -> Result<Vec<AclSnapshot>, VaultError> {
        Ok(vec![snapshot_one_acl(&plan.container)?])
    }
    fn capture_policy_snapshot(
        &self,
        plan: &VaultAclPlan,
        expected_identity: &str,
    ) -> Result<PolicyAclSnapshotCapture, VaultError> {
        use std::os::windows::io::AsRawHandle;
        let file = open_policy_rollback_target(&plan.container, expected_identity)?;
        let snapshot = snapshot_handle_acl(file.as_raw_handle() as _, &plan.container)?;
        Ok(PolicyAclSnapshotCapture {
            snapshots: vec![snapshot],
            identities: vec![(plan.container.clone(), expected_identity.to_owned())],
            _pins: vec![file],
        })
    }
    fn restore(&self, snapshots: &[AclSnapshot]) -> Result<(), VaultError> {
        for snapshot in snapshots {
            restore_one_acl(snapshot)?;
        }
        Ok(())
    }
    fn restore_verified(
        &self,
        snapshots: &[AclSnapshot],
        identities: &[(PathBuf, String)],
    ) -> Result<(), VaultError> {
        use std::os::windows::io::AsRawHandle;
        for snapshot in snapshots {
            let expected_identity = identities
                .iter()
                .find(|(path, _)| path == &snapshot.path)
                .map(|(_, identity)| identity)
                .ok_or(VaultError::ContainerIdentity)?;
            // No delete sharing: the checked object cannot be renamed/replaced
            // between the identity check, DACL write, and DACL readback.
            let file = open_policy_rollback_target(&snapshot.path, expected_identity)?;
            restore_handle_acl(file.as_raw_handle() as _, snapshot)?;
            let actual = snapshot_handle_acl(file.as_raw_handle() as _, &snapshot.path)?;
            if actual.dacl_protected != snapshot.dacl_protected
                || !same_snapshot_dacl(&actual.descriptor, &snapshot.descriptor)?
            {
                return Err(VaultError::AclReadback);
            }
        }
        Ok(())
    }
    fn verify_restored(&self, snapshots: &[AclSnapshot]) -> Result<(), VaultError> {
        for expected in snapshots {
            let actual = snapshot_one_acl(&expected.path)?;
            if actual.dacl_protected != expected.dacl_protected
                || !same_snapshot_dacl(&actual.descriptor, &expected.descriptor)?
            {
                return Err(VaultError::AclReadback);
            }
        }
        Ok(())
    }
    fn restore_legacy_recovery(
        &self,
        record: &PersonalVaultRecord,
        snapshots: &[AclSnapshot],
    ) -> Result<(), VaultError> {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

        let Some(lock) = open_acl_target_without_delete_share(Path::new(&record.container_path))?
        else {
            return Err(VaultError::ContainerIdentity);
        };
        let metadata = lock.metadata().map_err(|_| VaultError::ContainerIdentity)?;
        if !metadata.is_file()
            || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || file_identity_from_handle(&lock)? != record.container_identity
        {
            return Err(VaultError::ContainerIdentity);
        }
        self.restore(snapshots)
    }
    #[cfg(test)]
    fn inspect_legacy_personal(
        &self,
        container: &Path,
        _caller_sid: &str,
        caller_token: windows_sys::Win32::Foundation::HANDLE,
    ) -> Result<LegacyAclPreparation, VaultError> {
        let lock = open_legacy_container_as_caller(container, caller_token)?;
        let identity = file_identity_from_handle(&lock)?;
        let snapshots = vec![snapshot_one_acl(container)?];
        Ok(LegacyAclPreparation {
            container: container.to_path_buf(),
            identity,
            snapshots,
            _lock: Some(lock),
        })
    }
    #[cfg(test)]
    fn apply_legacy_personal(
        &self,
        preparation: &LegacyAclPreparation,
        caller_sid: &str,
    ) -> Result<(), VaultError> {
        let grants = [ResolvedGrant {
            sid: caller_sid.to_owned(),
            access: VaultAccess::Write,
        }];
        apply_one_acl(&preparation.container, &grants)
            .and_then(|_| verify_one_acl(&preparation.container, &grants))?;
        #[cfg(windows)]
        let identity = preparation
            ._lock
            .as_ref()
            .ok_or(VaultError::ContainerIdentity)
            .and_then(file_identity_from_handle)?;
        #[cfg(not(windows))]
        let identity = preparation.identity.clone();
        if identity != preparation.identity {
            return Err(VaultError::ContainerIdentity);
        }
        Ok(())
    }
    fn decommission_and_snapshot(
        &self,
        plan: &VaultAclPlan,
        expected_container_identity: &str,
    ) -> Result<Vec<AclSnapshot>, VaultError> {
        let mut snapshots = Vec::new();
        let mut locks = Vec::new();
        // A Vault policy owns the selected container only. In particular, do
        // not require or alter a parent folder that may also hold unrelated
        // personal containers. This also lets an administrator adopt a valid
        // file created in a user-owned folder whose directory ACL excludes
        // SYSTEM, while still identity-locking and verifying the file itself.
        for path in [&plan.container] {
            let lock = match open_acl_target_without_delete_share(path) {
                Ok(Some(lock)) => lock,
                Ok(None) => continue,
                Err(error) => {
                    let _ = self.restore(&snapshots);
                    return Err(error);
                }
            };
            locks.push(lock);
            let lock = locks.last().expect("just pushed target lock");
            if path == &plan.container {
                match file_identity_from_handle(lock) {
                    Ok(identity) if identity == expected_container_identity => {}
                    Ok(_) | Err(_) => {
                        let _ = self.restore(&snapshots);
                        return Err(VaultError::ContainerIdentity);
                    }
                }
            }
            if let Err(error) = verify_one_acl(path, &plan.grants) {
                let _ = self.restore(&snapshots);
                return Err(error);
            }
            let snapshot = match snapshot_one_acl(path) {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    let _ = self.restore(&snapshots);
                    return Err(error);
                }
            };
            // Include this target before mutating it so a failed application
            // or readback restores the current target as well as earlier ones.
            snapshots.push(snapshot);
            // Removing a Vault permission returns the backing file to normal
            // local use. The parent only needs traversal/list access, whereas
            // a normally mounted container must also be writable by the
            // signed-in user. The encrypted volume credentials remain
            // mandatory at unlock time.
            let unmanaged_grants = [ResolvedGrant {
                sid: BUILTIN_USERS_SID.to_owned(),
                access: if path == &plan.parent {
                    VaultAccess::Read
                } else {
                    VaultAccess::Write
                },
            }];
            if let Err(error) = apply_one_acl(path, &unmanaged_grants)
                .and_then(|_| verify_one_acl(path, &unmanaged_grants))
            {
                let _ = self.restore(&snapshots);
                return Err(error);
            }
        }
        Ok(snapshots)
    }
    fn apply_container_and_verify(
        &self,
        container: &Path,
        grants: &[ResolvedGrant],
    ) -> Result<(), VaultError> {
        apply_one_acl(container, grants)?;
        verify_one_acl(container, grants)
    }
    fn verify_exact(&self, plan: &VaultAclPlan) -> Result<(), VaultError> {
        // Fleet policy ACLs deliberately protect the selected encrypted file
        // only. The parent can contain unrelated personal or shared
        // containers and is never mutated by apply/decommission, so checking
        // it here would turn a healthy policy into a false degraded state
        // after service restart.
        verify_one_acl(&plan.container, &plan.grants)
    }
}

#[cfg(windows)]
pub(crate) struct UnmanagedMountFileGuard {
    _files: Vec<std::fs::File>,
}

#[cfg(windows)]
pub(crate) fn hold_unmanaged_mount_files(
    record: &PersonalVaultRecord,
    request: &wincmd_shared::vault_access::PersonalVaultMountRequest,
    caller_token: windows_sys::Win32::Foundation::HANDLE,
) -> Result<UnmanagedMountFileGuard, VaultError> {
    with_caller_impersonation(caller_token, || {
        let mut files = Vec::new();
        if wincmd_shared::vault_access::is_supported_vault_device_path(&record.container_path) {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
            let device = format!(r"\\?\GLOBALROOT{}", record.container_path.trim());
            files.push(
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(!request.read_only)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                    .open(device)
                    .map_err(|_| VaultError::AclReadback)?,
            );
        } else {
            let file = hold_mount_file(
                Path::new(&record.container_path),
                !request.read_only,
                &mut files,
            )?;
            if file_identity_from_handle(&file)? != record.container_identity {
                return Err(VaultError::ContainerIdentity);
            }
            files.push(file);
        }
        for path in request.keyfiles.iter().chain(&request.hidden_keyfiles) {
            let file = hold_mount_file(Path::new(path), false, &mut files)?;
            files.push(file);
        }
        Ok(UnmanagedMountFileGuard { _files: files })
    })
}

/// Proves, in the caller's token, write access to the resolved container and
/// read access to the keyfiles, and pins them until the broker has finished.
#[cfg(windows)]
pub(crate) fn hold_password_change_files(
    target: &PasswordChangeTarget,
    keyfiles: &[String],
    caller_token: windows_sys::Win32::Foundation::HANDLE,
) -> Result<UnmanagedMountFileGuard, VaultError> {
    with_caller_impersonation(caller_token, || {
        let mut files = Vec::new();
        if wincmd_shared::vault_access::is_supported_vault_device_path(&target.container_path) {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
            let device = format!(r"\\?\GLOBALROOT{}", target.container_path.trim());
            files.push(
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                    .open(device)
                    .map_err(|_| VaultError::AclReadback)?,
            );
        } else {
            let file = hold_mount_file(Path::new(&target.container_path), true, &mut files)?;
            if file_identity_from_handle(&file)? != target.container_identity {
                return Err(VaultError::ContainerIdentity);
            }
            files.push(file);
        }
        for path in keyfiles {
            let file = hold_mount_file(Path::new(path), false, &mut files)?;
            files.push(file);
        }
        Ok(UnmanagedMountFileGuard { _files: files })
    })
}

#[cfg(windows)]
fn hold_mount_file(
    path: &Path,
    writable: bool,
    held: &mut Vec<std::fs::File>,
) -> Result<std::fs::File, VaultError> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
        FILE_SHARE_WRITE,
    };
    if !valid_creation_path(path) {
        return Err(VaultError::Validation);
    }
    // Pin ancestors before resolving their children so the elevated broker
    // cannot reopen a substituted path after the caller's access check.
    for ancestor in path
        .ancestors()
        .skip(1)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        if !ancestor.is_absolute() {
            continue;
        }
        let directory = std::fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(ancestor)
            .map_err(|_| VaultError::AclReadback)?;
        let metadata = directory
            .metadata()
            .map_err(|_| VaultError::ContainerIdentity)?;
        if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(VaultError::ContainerIdentity);
        }
        held.push(directory);
    }
    let access = FILE_GENERIC_READ | if writable { FILE_GENERIC_WRITE } else { 0 };
    let file = std::fs::OpenOptions::new()
        .access_mode(access)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| VaultError::AclReadback)?;
    let metadata = file.metadata().map_err(|_| VaultError::ContainerIdentity)?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(VaultError::ContainerIdentity);
    }
    Ok(file)
}

#[cfg(windows)]
pub(crate) fn with_caller_impersonation<T>(
    caller_token: windows_sys::Win32::Foundation::HANDLE,
    operation: impl FnOnce() -> Result<T, VaultError>,
) -> Result<T, VaultError> {
    use windows_sys::Win32::Security::{ImpersonateLoggedOnUser, RevertToSelf};

    struct RevertGuard;
    impl Drop for RevertGuard {
        fn drop(&mut self) {
            if unsafe { RevertToSelf() } == 0 {
                // Continuing a reusable service worker under a client token is
                // a privilege-boundary failure; fail-stop is the only safe outcome.
                std::process::abort();
            }
        }
    }
    if caller_token.is_null() || unsafe { ImpersonateLoggedOnUser(caller_token) } == 0 {
        return Err(VaultError::AclReadback);
    }
    let guard = RevertGuard;
    let result = operation();
    drop(guard);
    result
}

#[cfg(all(windows, test))]
fn open_legacy_container_as_caller(
    path: &Path,
    caller_token: windows_sys::Win32::Foundation::HANDLE,
) -> Result<std::fs::File, VaultError> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    with_caller_impersonation(caller_token, || {
        let mut options = std::fs::OpenOptions::new();
        // Adoption has to work when a vault is brought to a different Windows PC.
        // The new signed-in account need only be able to read the selected container
        // and prove its VeraCrypt credentials to the broker.  Requiring WRITE_DAC
        // here made an otherwise readable copied/removable vault look like an
        // authorization failure before its credentials were ever checked.  The
        // SYSTEM service snapshots and applies the durable owner ACL itself after
        // this caller-readability check, so the caller is never granted permission
        // to edit an ACL merely by attempting an adoption.
        options
            .access_mode(FILE_GENERIC_READ | FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        let file = options.open(path).map_err(|_| VaultError::AclReadback)?;
        let metadata = file.metadata().map_err(|_| VaultError::ContainerIdentity)?;
        if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(VaultError::ContainerIdentity);
        }
        Ok(file)
    })
}

#[cfg(windows)]
fn open_acl_target_without_delete_share(path: &Path) -> Result<Option<std::fs::File>, VaultError> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let mut options = std::fs::OpenOptions::new();
    options
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    match options.open(path) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(VaultError::AclReadback),
    }
}

#[cfg(windows)]
fn file_identity_from_handle(file: &std::fs::File) -> Result<String, VaultError> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };

    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0 {
        return Err(VaultError::ContainerIdentity);
    }
    Ok(format!(
        "v:{}:i:{}",
        info.dwVolumeSerialNumber,
        ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64
    ))
}

#[cfg(windows)]
fn verify_one_acl(path: &Path, grants: &[ResolvedGrant]) -> Result<(), VaultError> {
    use windows_sys::Win32::Foundation::{LocalFree, ERROR_SUCCESS};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSidToSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        AllocateAndInitializeSid, EqualSid, GetAce, GetSecurityDescriptorControl,
        DACL_SECURITY_INFORMATION, PSID, SECURITY_NT_AUTHORITY, SE_DACL_PROTECTED,
    };
    use windows_sys::Win32::System::SystemServices::{
        DOMAIN_ALIAS_RID_ADMINS, SECURITY_BUILTIN_DOMAIN_RID,
    };
    const FULL: u32 = 0x001F_01FF;
    const MODIFY: u32 = 0x0013_01BF;
    const READ_EXECUTE: u32 = 0x0012_00A9;
    unsafe {
        let mut system: PSID = std::ptr::null_mut();
        let mut admin: PSID = std::ptr::null_mut();
        let authority = SECURITY_NT_AUTHORITY;
        if AllocateAndInitializeSid(&authority, 1, 18, 0, 0, 0, 0, 0, 0, 0, &mut system) == 0
            || AllocateAndInitializeSid(
                &authority,
                2,
                SECURITY_BUILTIN_DOMAIN_RID as u32,
                DOMAIN_ALIAS_RID_ADMINS as u32,
                0,
                0,
                0,
                0,
                0,
                0,
                &mut admin,
            ) == 0
        {
            return Err(VaultError::AclReadback);
        }
        let mut allocated = vec![system, admin];
        for grant in grants {
            let text = wide(std::ffi::OsStr::new(&grant.sid));
            let mut sid = std::ptr::null_mut();
            if ConvertStringSidToSidW(text.as_ptr(), &mut sid) == 0 {
                release_acl_sids(&allocated);
                return Err(VaultError::AclReadback);
            }
            allocated.push(sid);
        }
        let mut acl = std::ptr::null_mut();
        let mut descriptor = std::ptr::null_mut();
        let name = wide(path.as_os_str());
        let outcome = GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut acl,
            std::ptr::null_mut(),
            &mut descriptor,
        );
        let expected = std::iter::once((system, FULL))
            .chain(std::iter::once((admin, FULL)))
            .chain(
                grants
                    .iter()
                    .zip(allocated.iter().skip(2))
                    .map(|(grant, sid)| {
                        (
                            *sid,
                            if grant.access == VaultAccess::Write {
                                MODIFY
                            } else {
                                READ_EXECUTE
                            },
                        )
                    }),
            )
            .collect::<Vec<_>>();
        let mut control = 0u16;
        let mut revision = 0u32;
        let matches = outcome == ERROR_SUCCESS
            && !acl.is_null()
            && !descriptor.is_null()
            && (*acl).AceCount as usize == expected.len()
            && GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) != 0
            && (control & SE_DACL_PROTECTED) != 0
            && expected
                .iter()
                .enumerate()
                .all(|(index, (wanted_sid, wanted_mask))| {
                    let mut ace = std::ptr::null_mut();
                    GetAce(acl, index as u32, &mut ace) != 0
                        && *(ace as *const u8) == 0
                        && *((ace as *const u8).add(4) as *const u32) == *wanted_mask
                        && EqualSid((ace as *const u8).add(8) as PSID, *wanted_sid) != 0
                });
        if !descriptor.is_null() {
            LocalFree(descriptor as _);
        }
        release_acl_sids(&allocated);
        if matches {
            Ok(())
        } else {
            Err(VaultError::AclReadback)
        }
    }
}

#[cfg(windows)]
fn snapshot_one_acl(path: &Path) -> Result<AclSnapshot, VaultError> {
    use windows_sys::Win32::Foundation::{LocalFree, ERROR_SUCCESS};
    use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{
        GetSecurityDescriptorControl, GetSecurityDescriptorLength, DACL_SECURITY_INFORMATION,
        SE_DACL_PROTECTED,
    };
    unsafe {
        let name = wide(path.as_os_str());
        let mut descriptor = std::ptr::null_mut();
        if GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        ) != ERROR_SUCCESS
            || descriptor.is_null()
        {
            return Err(VaultError::AclApply);
        }
        let length = GetSecurityDescriptorLength(descriptor) as usize;
        let bytes = std::slice::from_raw_parts(descriptor as *const u8, length).to_vec();
        let mut control = 0u16;
        let mut revision = 0u32;
        let dacl_protected = GetSecurityDescriptorControl(descriptor, &mut control, &mut revision)
            != 0
            && (control & SE_DACL_PROTECTED) != 0;
        LocalFree(descriptor as _);
        Ok(AclSnapshot {
            path: path.to_path_buf(),
            descriptor: bytes,
            dacl_protected,
        })
    }
}

#[cfg(windows)]
fn open_policy_rollback_target(
    path: &Path,
    expected_identity: &str,
) -> Result<std::fs::File, VaultError> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_READ_DATA, FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL, WRITE_DAC,
    };
    let file = std::fs::OpenOptions::new()
        // Metadata-only handles do not reliably participate in Windows share
        // checks. Data-read access makes the no-delete lease enforceable.
        .access_mode(READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES | FILE_READ_DATA)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| VaultError::AclReadback)?;
    let metadata = file.metadata().map_err(|_| VaultError::ContainerIdentity)?;
    if !metadata.is_file()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || file_identity_from_handle(&file)? != expected_identity
    {
        return Err(VaultError::ContainerIdentity);
    }
    Ok(file)
}

#[cfg(windows)]
fn snapshot_handle_acl(
    handle: windows_sys::Win32::Foundation::HANDLE,
    path: &Path,
) -> Result<AclSnapshot, VaultError> {
    use windows_sys::Win32::Foundation::{LocalFree, ERROR_SUCCESS};
    use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{
        GetSecurityDescriptorControl, GetSecurityDescriptorLength, DACL_SECURITY_INFORMATION,
        SE_DACL_PROTECTED,
    };
    unsafe {
        let mut descriptor = std::ptr::null_mut();
        if GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        ) != ERROR_SUCCESS
            || descriptor.is_null()
        {
            return Err(VaultError::AclReadback);
        }
        let mut control = 0u16;
        let mut revision = 0u32;
        if GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) == 0 {
            LocalFree(descriptor as _);
            return Err(VaultError::AclReadback);
        }
        let length = GetSecurityDescriptorLength(descriptor) as usize;
        let bytes = std::slice::from_raw_parts(descriptor as *const u8, length).to_vec();
        LocalFree(descriptor as _);
        Ok(AclSnapshot {
            path: path.to_path_buf(),
            descriptor: bytes,
            dacl_protected: control & SE_DACL_PROTECTED != 0,
        })
    }
}

#[cfg(windows)]
fn restore_handle_acl(
    handle: windows_sys::Win32::Foundation::HANDLE,
    snapshot: &AclSnapshot,
) -> Result<(), VaultError> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::Security::Authorization::{SetSecurityInfo, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{
        GetSecurityDescriptorDacl, IsValidSecurityDescriptor, DACL_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, UNPROTECTED_DACL_SECURITY_INFORMATION,
    };
    unsafe {
        let descriptor = snapshot.descriptor.as_ptr() as _;
        if snapshot.descriptor.is_empty() || IsValidSecurityDescriptor(descriptor) == 0 {
            return Err(VaultError::AclReadback);
        }
        let mut present = 0;
        let mut defaulted = 0;
        let mut acl = std::ptr::null_mut();
        if GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted) == 0 {
            return Err(VaultError::AclReadback);
        }
        let info = DACL_SECURITY_INFORMATION
            | if snapshot.dacl_protected {
                PROTECTED_DACL_SECURITY_INFORMATION
            } else {
                UNPROTECTED_DACL_SECURITY_INFORMATION
            };
        if SetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            info,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            acl,
            std::ptr::null_mut(),
        ) != ERROR_SUCCESS
        {
            return Err(VaultError::AclApply);
        }
        Ok(())
    }
}

#[cfg(windows)]
fn same_snapshot_dacl(actual: &[u8], expected: &[u8]) -> Result<bool, VaultError> {
    use windows_sys::Win32::Security::{GetAce, IsValidAcl, ACE_HEADER};
    // GetNamedSecurityInfo may normalize self-relative offsets/control metadata
    // when Windows restores inheritance. Compare the actual permission data:
    // presence/nullness and every ACE's type, flags, mask, SID, and order.
    unsafe fn dacl(
        bytes: &[u8],
    ) -> Result<(bool, *mut windows_sys::Win32::Security::ACL), VaultError> {
        use windows_sys::Win32::Security::{GetSecurityDescriptorDacl, IsValidSecurityDescriptor};
        let descriptor = bytes.as_ptr() as _;
        if bytes.is_empty() || IsValidSecurityDescriptor(descriptor) == 0 {
            return Err(VaultError::AclReadback);
        }
        let mut present = 0;
        let mut defaulted = 0;
        let mut acl = std::ptr::null_mut();
        if GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted) == 0 {
            return Err(VaultError::AclReadback);
        }
        Ok((present != 0, acl))
    }
    unsafe {
        let (actual_present, actual_acl) = dacl(actual)?;
        let (expected_present, expected_acl) = dacl(expected)?;
        if actual_present != expected_present || actual_acl.is_null() != expected_acl.is_null() {
            return Ok(false);
        }
        if actual_acl.is_null() {
            return Ok(true);
        }
        if IsValidAcl(actual_acl) == 0 || IsValidAcl(expected_acl) == 0 {
            return Err(VaultError::AclReadback);
        }
        if (*actual_acl).AceCount != (*expected_acl).AceCount {
            return Ok(false);
        }
        for index in 0..u32::from((*actual_acl).AceCount) {
            let mut actual_ace = std::ptr::null_mut();
            let mut expected_ace = std::ptr::null_mut();
            if GetAce(actual_acl, index, &mut actual_ace) == 0
                || GetAce(expected_acl, index, &mut expected_ace) == 0
            {
                return Err(VaultError::AclReadback);
            }
            let actual_len = usize::from((*(actual_ace as *const ACE_HEADER)).AceSize);
            let expected_len = usize::from((*(expected_ace as *const ACE_HEADER)).AceSize);
            if actual_len != expected_len
                || std::slice::from_raw_parts(actual_ace as *const u8, actual_len)
                    != std::slice::from_raw_parts(expected_ace as *const u8, expected_len)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[cfg(windows)]
fn restore_one_acl(snapshot: &AclSnapshot) -> Result<(), VaultError> {
    use windows_sys::Win32::Security::{
        SetFileSecurityW, DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, UNPROTECTED_DACL_SECURITY_INFORMATION,
    };
    let name = wide(snapshot.path.as_os_str());
    let info = DACL_SECURITY_INFORMATION
        | if snapshot.dacl_protected {
            PROTECTED_DACL_SECURITY_INFORMATION
        } else {
            UNPROTECTED_DACL_SECURITY_INFORMATION
        };
    if unsafe {
        SetFileSecurityW(
            name.as_ptr(),
            info,
            snapshot.descriptor.as_ptr() as PSECURITY_DESCRIPTOR,
        )
    } == 0
    {
        Err(VaultError::AclApply)
    } else {
        Ok(())
    }
}

#[cfg(windows)]
fn apply_one_acl(path: &Path, grants: &[ResolvedGrant]) -> Result<(), VaultError> {
    use windows_sys::Win32::Foundation::{LocalFree, ERROR_SUCCESS};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSidToSidW, GetNamedSecurityInfoW, SetNamedSecurityInfoW, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        AddAccessAllowedAce, AllocateAndInitializeSid, EqualSid, GetAce,
        GetSecurityDescriptorControl, InitializeAcl, ACL, ACL_REVISION, DACL_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, PSID, SECURITY_NT_AUTHORITY, SE_DACL_PROTECTED,
    };
    use windows_sys::Win32::System::SystemServices::{
        DOMAIN_ALIAS_RID_ADMINS, SECURITY_BUILTIN_DOMAIN_RID,
    };
    const FULL: u32 = 0x001F_01FF;
    const MODIFY: u32 = 0x0013_01BF;
    const READ_EXECUTE: u32 = 0x0012_00A9;
    unsafe {
        let mut system: PSID = std::ptr::null_mut();
        let mut admin: PSID = std::ptr::null_mut();
        let auth = SECURITY_NT_AUTHORITY;
        if AllocateAndInitializeSid(&auth, 1, 18, 0, 0, 0, 0, 0, 0, 0, &mut system) == 0
            || AllocateAndInitializeSid(
                &auth,
                2,
                SECURITY_BUILTIN_DOMAIN_RID as u32,
                DOMAIN_ALIAS_RID_ADMINS as u32,
                0,
                0,
                0,
                0,
                0,
                0,
                &mut admin,
            ) == 0
        {
            return Err(VaultError::AclApply);
        }
        let mut allocated = vec![system, admin];
        for grant in grants {
            let text = wide(std::ffi::OsStr::new(&grant.sid));
            let mut sid: PSID = std::ptr::null_mut();
            if ConvertStringSidToSidW(text.as_ptr(), &mut sid) == 0 {
                release_acl_sids(&allocated);
                return Err(VaultError::AclApply);
            }
            allocated.push(sid);
        }
        let mut buffer: Vec<u64> = vec![0; 256 + grants.len() * 32];
        let acl = buffer.as_mut_ptr() as *mut ACL;
        if InitializeAcl(acl, (buffer.len() * 8) as u32, ACL_REVISION) == 0
            || AddAccessAllowedAce(acl, ACL_REVISION, FULL, system) == 0
            || AddAccessAllowedAce(acl, ACL_REVISION, FULL, admin) == 0
        {
            release_acl_sids(&allocated);
            return Err(VaultError::AclApply);
        }
        for (grant, sid) in grants.iter().zip(allocated.iter().skip(2)) {
            let mask = if grant.access == VaultAccess::Write {
                MODIFY
            } else {
                READ_EXECUTE
            };
            if AddAccessAllowedAce(acl, ACL_REVISION, mask, *sid) == 0 {
                release_acl_sids(&allocated);
                return Err(VaultError::AclApply);
            }
        }
        let name = wide(path.as_os_str());
        if SetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            acl,
            std::ptr::null(),
        ) != ERROR_SUCCESS
        {
            release_acl_sids(&allocated);
            return Err(VaultError::AclApply);
        }
        let mut returned_acl = std::ptr::null_mut();
        let mut descriptor = std::ptr::null_mut();
        let outcome = GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut returned_acl,
            std::ptr::null_mut(),
            &mut descriptor,
        );
        let expected: Vec<(PSID, u32)> = std::iter::once((system, FULL))
            .chain(std::iter::once((admin, FULL)))
            .chain(
                grants
                    .iter()
                    .zip(allocated.iter().skip(2))
                    .map(|(grant, sid)| {
                        (
                            *sid,
                            if grant.access == VaultAccess::Write {
                                MODIFY
                            } else {
                                READ_EXECUTE
                            },
                        )
                    }),
            )
            .collect();
        let mut control = 0u16;
        let mut revision = 0u32;
        let matches = outcome == ERROR_SUCCESS
            && !returned_acl.is_null()
            && (*returned_acl).AceCount as usize == expected.len()
            && !descriptor.is_null()
            && GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) != 0
            && (control & SE_DACL_PROTECTED) != 0
            && expected
                .iter()
                .enumerate()
                .all(|(index, (expected_sid, expected_mask))| {
                    let mut ace = std::ptr::null_mut();
                    if GetAce(returned_acl, index as u32, &mut ace) == 0 || *(ace as *const u8) != 0
                    {
                        return false;
                    }
                    let mask = *((ace as *const u8).add(4) as *const u32);
                    let sid = (ace as *const u8).add(8) as PSID;
                    mask == *expected_mask && EqualSid(sid, *expected_sid) != 0
                });
        if !descriptor.is_null() {
            LocalFree(descriptor as _);
        }
        release_acl_sids(&allocated);
        if matches {
            Ok(())
        } else {
            Err(VaultError::AclReadback)
        }
    }
}

#[cfg(windows)]
unsafe fn release_acl_sids(sids: &[windows_sys::Win32::Security::PSID]) {
    use windows_sys::Win32::{Foundation::LocalFree, Security::FreeSid};
    for (index, sid) in sids.iter().enumerate() {
        if index < 2 {
            FreeSid(*sid);
        } else {
            LocalFree(*sid as _);
        }
    }
}

/// Check one captured named-pipe peer token against the stored grants. The
/// service owns the handle for the connection lifetime; callers must never
/// reopen a PID after pipe authentication.
#[cfg(windows)]
pub fn authorize_mount_for_token(
    store: &VaultAccessStore,
    entry_id: &str,
    token: windows_sys::Win32::Foundation::HANDLE,
) -> VaultAuthorizeMountResponse {
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
    use windows_sys::Win32::Security::{
        CheckTokenMembership, DuplicateToken, SecurityIdentification, PSID,
    };

    let sids = {
        let state = match store.state.lock() {
            Ok(s) => s,
            Err(_) => return denied(VaultMountDenial::NotAuthorized),
        };
        let Some(active) = state.active.as_ref() else {
            return denied(VaultMountDenial::NotAuthorized);
        };
        let Some(resolved) = active.resolved.iter().find(|entry| entry.id == entry_id) else {
            return denied(VaultMountDenial::NotAuthorized);
        };
        resolved.authorization_grants.clone()
    };
    // CheckTokenMembership needs TOKEN_DUPLICATE when handed a process
    // primary token so Windows can create the impersonation token it tests.
    let mut membership_token = std::ptr::null_mut();
    if unsafe { DuplicateToken(token, SecurityIdentification, &mut membership_token) } == 0 {
        return denied(VaultMountDenial::NotAuthorized);
    }
    let mut allowed = Vec::new();
    for grant in sids {
        let sid_text = wide(std::ffi::OsStr::new(&grant.sid));
        let mut sid: PSID = std::ptr::null_mut();
        if unsafe { ConvertStringSidToSidW(sid_text.as_ptr(), &mut sid) } != 0 {
            let mut member = 0;
            if unsafe { CheckTokenMembership(membership_token, sid, &mut member) } != 0
                && member != 0
            {
                allowed.push(grant.sid);
            }
            unsafe { LocalFree(sid as _) };
        }
    }
    unsafe { CloseHandle(membership_token) };
    store.authorize_mount(entry_id, &allowed)
}

fn validate_policy(policy: &VaultAccessPolicy) -> Result<(), VaultError> {
    if policy.schema_version != VAULT_ACCESS_SCHEMA_VERSION
        || policy.policy_id.is_empty()
        || policy.policy_id.len() > 64
        || policy.version == 0
        || policy.entries.is_empty()
        || policy.entries.len() > MAX_ENTRIES
    {
        return Err(VaultError::Validation);
    }
    let mut ids = HashSet::new();
    let mut container_paths = HashSet::new();
    // A saved policy reserves its requested letter machine-wide, even for a
    // per-user Vault while it is unmounted.  One policy is the source of
    // truth; never expose this set to callers from another Vault.
    let mut reserved_letters = HashSet::new();
    for entry in &policy.entries {
        if !valid_id(&entry.id)
            || entry.label.trim().is_empty()
            || entry.label.len() > 128
            || entry.owner_account.trim().is_empty()
            || entry
                .primary_owner_sid
                .as_deref()
                .is_some_and(|sid| !valid_windows_sid(sid))
            || !Path::new(&entry.container_path).is_absolute()
            || entry.grants.is_empty()
            || entry.grants.len() > MAX_GRANTS
        {
            return Err(VaultError::Validation);
        }
        if !ids.insert(&entry.id) {
            return Err(VaultError::Validation);
        }
        let container_key = container_policy_key(&entry.container_path);
        if container_key.is_empty() || !container_paths.insert(container_key) {
            return Err(VaultError::Validation);
        }
        if let Some(letter) = &entry.mount.preferred_letter {
            if letter.len() != 1 || !letter.as_bytes()[0].is_ascii_alphabetic() {
                return Err(VaultError::Validation);
            }
            if !reserved_letters.insert(letter.to_ascii_uppercase()) {
                // A collision is a save-time validation error rather than a
                // later mount race, regardless of presentation or owner.
                return Err(VaultError::Validation);
            }
        }
        let mut principals = HashSet::new();
        for grant in &entry.grants {
            let principal_key = grant.principal_name.trim().to_ascii_lowercase();
            if principal_key.is_empty()
                || grant.principal_name.len() > 256
                || !principals.insert(principal_key)
            {
                return Err(VaultError::Validation);
            }
        }
        if entry.mount.presentation == VaultPresentation::Machine && entry.grants.len() < 2 {
            return Err(VaultError::Validation);
        }
        if !access_pattern_matches_policy(entry) {
            return Err(VaultError::Validation);
        }
    }
    Ok(())
}

fn access_pattern_matches_policy(entry: &VaultAccessEntry) -> bool {
    use wincmd_shared::vault_access::VaultAccessPattern;
    let Some(pattern) = entry.access_pattern else {
        return true;
    };
    let owner = entry.owner_account.trim();
    let owner_grant = |grant: &wincmd_shared::vault_access::VaultGrantInput| {
        grant.principal_name.trim().eq_ignore_ascii_case(owner)
    };
    match pattern {
        VaultAccessPattern::Private => {
            entry.mount.presentation == VaultPresentation::PerUser
                && entry.grants.len() == 1
                && owner_grant(&entry.grants[0])
                && entry.grants[0].access == VaultAccess::Write
        }
        VaultAccessPattern::SharedRead => {
            entry.mount.presentation == VaultPresentation::Machine
                && entry.grants.len() >= 2
                && entry
                    .grants
                    .iter()
                    .any(|grant| owner_grant(grant) && grant.access == VaultAccess::Write)
                && entry
                    .grants
                    .iter()
                    .all(|grant| owner_grant(grant) || grant.access == VaultAccess::Read)
        }
        VaultAccessPattern::SharedWrite => {
            entry.mount.presentation == VaultPresentation::Machine
                && entry.grants.len() >= 2
                && entry
                    .grants
                    .iter()
                    .all(|grant| grant.access == VaultAccess::Write)
        }
    }
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn first_unreserved_letter(
    reserved: &HashSet<String>,
    occupied: &HashSet<String>,
) -> Option<String> {
    (b'D'..=b'Z')
        .rev()
        .map(|letter| (letter as char).to_string())
        .find(|letter| !reserved.contains(letter) && !occupied.contains(letter))
}

/// Stable, opaque, NetBIOS-safe service group name. The entry ID never
/// becomes a group name directly, which avoids account-name injection and
/// makes rename/reapply idempotent.
fn managed_group_name(entry_id: &str, access: VaultAccess) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(entry_id.as_bytes());
    let suffix = if access == VaultAccess::Write {
        "W"
    } else {
        "R"
    };
    format!(
        "WC-Vault-{}-{suffix}",
        digest[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}

/// An administrator-authored access-directory group name must be
/// non-empty, bounded, and must never collide with the reserved
/// `WC-Vault-*` prefix [`managed_group_name`] derives — see
/// [`RESERVED_GROUP_PREFIX`]'s doc comment for why that collision matters.
fn valid_admin_group_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_GROUP_NAME_LEN
        && !name.to_ascii_lowercase().starts_with(RESERVED_GROUP_PREFIX)
}

/// A fixed reason for an internal group reconciliation failure. Never echo
/// principal or local-group identities in a settings error.
fn group_error_reason(error: VaultError) -> String {
    match error {
        VaultError::PrincipalResolution(_) => "windows local group operation failed".to_string(),
        _ => "local group reconciliation failed".to_string(),
    }
}

fn empty_status() -> VaultPolicyStatus {
    VaultPolicyStatus {
        policy_id: None,
        version: 0,
        validation_state: VaultValidationState::NeverApplied,
        applied_at: None,
        entries: vec![],
    }
}
fn status_for(
    policy: &PersistedPolicy,
    validation_state: VaultValidationState,
    result: VaultEntryResult,
) -> VaultPolicyStatus {
    VaultPolicyStatus {
        policy_id: Some(policy.policy.policy_id.clone()),
        version: policy.policy.version,
        validation_state,
        applied_at: Some(policy.applied_at),
        entries: policy
            .policy
            .entries
            .iter()
            .map(|entry| VaultEntryStatus {
                id: entry.id.clone(),
                result: result.clone(),
            })
            .collect(),
    }
}

/// Preserve the reason a durable policy was rejected during boot. The UI can
/// then distinguish a missing/moved container from a real ACL mismatch instead
/// of sending an administrator down the wrong repair path.
fn startup_validation_result(error: &VaultError) -> VaultEntryResult {
    match error {
        VaultError::Validation
        | VaultError::Forbidden
        | VaultError::Mounted
        | VaultError::GroupInUse
        | VaultError::GroupNameConflict
        | VaultError::PolicyPathReserved
        | VaultError::PersonalTargetExists
        | VaultError::VersionConflict => VaultEntryResult::ValidationFailed,
        VaultError::PrincipalResolution(_) => VaultEntryResult::PrincipalResolutionFailed,
        VaultError::ContainerIdentity => VaultEntryResult::ContainerIdentityFailed,
        VaultError::AclApply => VaultEntryResult::AclApplyFailed,
        VaultError::AclReadback
        | VaultError::Persistence
        | VaultError::RollbackUnverified
        | VaultError::CommitUnconfirmed => VaultEntryResult::AclReadbackFailed,
    }
}
fn denied(reason: VaultMountDenial) -> VaultAuthorizeMountResponse {
    VaultAuthorizeMountResponse {
        allowed: false,
        launch_ready: false,
        denial_reason: Some(reason),
        mode: None,
        presentation: None,
        preferred_letter: None,
    }
}

#[cfg(test)]
mod tests {
    include!("vault_access/policy_change_tests.rs");
    include!("vault_access/rollback_recovery_tests.rs");
    include!("vault_access/display_name_tests.rs");
    include!("vault_access/rename_records_tests.rs");
    #[cfg(windows)]
    #[test]
    fn windows_administrator_directory_resolves_real_user_accounts() {
        let principals = super::local_administrator_principals()
            .expect("the built-in administrator group must be enumerable by its local alias");
        assert!(
            !principals.is_empty(),
            "Windows must retain an administrator user"
        );
        for principal in principals {
            assert!(principal.is_local_administrator);
            assert!(super::valid_windows_sid(&principal.sid));
            let account = super::lookup_account_by_sid(&principal.sid)
                .expect("each offered owner must resolve to a Windows account");
            assert_eq!(account.kind, super::PrincipalKind::User);
            assert_eq!(account.display_name, principal.display_name);
        }
    }

    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    struct Fs(Arc<Mutex<HashMap<PathBuf, Vec<u8>>>>);
    impl VaultFs for Fs {
        fn read(&self, p: &Path) -> std::io::Result<Vec<u8>> {
            self.0
                .lock()
                .unwrap()
                .get(p)
                .cloned()
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
        }
        fn atomic_write(&self, p: &Path, b: &[u8]) -> std::io::Result<()> {
            self.0.lock().unwrap().insert(p.into(), b.into());
            Ok(())
        }
        fn remove(&self, p: &Path) -> std::io::Result<()> {
            self.0
                .lock()
                .unwrap()
                .remove(p)
                .map(|_| ())
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
        }
        fn stable_file_identity(&self, path: &Path) -> Result<String, VaultError> {
            Ok(format!(
                "volume:1:{}",
                path.to_string_lossy().to_ascii_lowercase()
            ))
        }
        fn normalize_personal_creation_path(&self, path: &Path) -> Result<PathBuf, VaultError> {
            lexical_normalize_creation_path(path)
        }
        fn personal_creation_target_exists(&self, path: &Path) -> Result<bool, VaultError> {
            Ok(self.0.lock().unwrap().contains_key(path))
        }
        fn validate_dedicated_parent(&self, _: &Path, _: &Path) -> Result<(), VaultError> {
            Ok(())
        }
    }
    struct Resolver;
    impl PrincipalResolver for Resolver {
        fn resolve_sid(&self, name: &str) -> Result<String, VaultError> {
            Ok(format!("S-1-test-{name}"))
        }
    }
    struct RejectingResolver;
    impl PrincipalResolver for RejectingResolver {
        fn resolve_sid(&self, name: &str) -> Result<String, VaultError> {
            Err(VaultError::PrincipalResolution(name.to_string()))
        }
    }
    #[derive(Default)]
    struct Groups(Arc<Mutex<HashMap<String, Vec<String>>>>);
    impl LocalGroupReconciler for Groups {
        fn reconcile_exact_members(
            &self,
            group: &str,
            members: &[String],
        ) -> Result<(), VaultError> {
            self.0
                .lock()
                .unwrap()
                .insert(group.to_owned(), members.to_vec());
            Ok(())
        }
        fn snapshot(
            &self,
            plans: &[GroupMembershipPlan],
        ) -> Result<Vec<GroupMembershipSnapshot>, VaultError> {
            let current = self.0.lock().unwrap();
            Ok(plans
                .iter()
                .map(|plan| match current.get(&plan.group) {
                    Some(members) => GroupMembershipSnapshot {
                        group: plan.group.clone(),
                        members: members.clone(),
                        existed: true,
                    },
                    None => GroupMembershipSnapshot {
                        group: plan.group.clone(),
                        members: vec![],
                        existed: false,
                    },
                })
                .collect())
        }
        fn delete_service_owned_group(&self, group: &str) -> Result<(), VaultError> {
            self.0.lock().unwrap().remove(group);
            Ok(())
        }
        fn restore(&self, snapshots: &[GroupMembershipSnapshot]) -> Result<(), VaultError> {
            let mut current = self.0.lock().unwrap();
            for snapshot in snapshots {
                if snapshot.existed {
                    current.insert(snapshot.group.clone(), snapshot.members.clone());
                } else {
                    current.remove(&snapshot.group);
                }
            }
            Ok(())
        }
    }
    struct Acl;
    impl AclApplier for Acl {
        fn apply_and_verify(&self, plan: &VaultAclPlan) -> Result<(), VaultError> {
            if plan.grants.is_empty() {
                Err(VaultError::AclReadback)
            } else {
                Ok(())
            }
        }
        fn snapshot(&self, plan: &VaultAclPlan) -> Result<Vec<AclSnapshot>, VaultError> {
            Ok(vec![AclSnapshot {
                path: plan.container.clone(),
                descriptor: vec![],
                dacl_protected: true,
            }])
        }
        fn restore(&self, _: &[AclSnapshot]) -> Result<(), VaultError> {
            Ok(())
        }
    }

    #[derive(Default)]
    struct RecordingAcl {
        grants: Arc<Mutex<Vec<Vec<ResolvedGrant>>>>,
        restored: Arc<AtomicBool>,
    }
    impl AclApplier for RecordingAcl {
        fn apply_and_verify(&self, plan: &VaultAclPlan) -> Result<(), VaultError> {
            self.grants.lock().unwrap().push(plan.grants.clone());
            Ok(())
        }
        fn snapshot(&self, plan: &VaultAclPlan) -> Result<Vec<AclSnapshot>, VaultError> {
            Ok(vec![AclSnapshot {
                path: plan.container.clone(),
                descriptor: vec![],
                dacl_protected: true,
            }])
        }
        fn restore(&self, _: &[AclSnapshot]) -> Result<(), VaultError> {
            self.restored.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    #[derive(Default)]
    struct TrackingDecommissionAcl(Arc<Mutex<Vec<PathBuf>>>);
    impl AclApplier for TrackingDecommissionAcl {
        fn apply_and_verify(&self, _: &VaultAclPlan) -> Result<(), VaultError> {
            Ok(())
        }
        fn snapshot(&self, plan: &VaultAclPlan) -> Result<Vec<AclSnapshot>, VaultError> {
            Ok(vec![AclSnapshot {
                path: plan.container.clone(),
                descriptor: vec![],
                dacl_protected: true,
            }])
        }
        fn restore(&self, _: &[AclSnapshot]) -> Result<(), VaultError> {
            Ok(())
        }
        fn decommission_and_snapshot(
            &self,
            plan: &VaultAclPlan,
            _: &str,
        ) -> Result<Vec<AclSnapshot>, VaultError> {
            self.0.lock().unwrap().push(plan.container.clone());
            self.snapshot(plan)
        }
    }

    struct RemoveFailFs(Arc<Mutex<HashMap<PathBuf, Vec<u8>>>>);
    impl VaultFs for RemoveFailFs {
        fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
            self.0
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
        }
        fn atomic_write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
            self.0.lock().unwrap().insert(path.into(), bytes.into());
            Ok(())
        }
        fn remove(&self, _: &Path) -> std::io::Result<()> {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        }
        fn stable_file_identity(&self, _: &Path) -> Result<String, VaultError> {
            Ok("volume:1:file:2".into())
        }
        fn normalize_personal_creation_path(&self, path: &Path) -> Result<PathBuf, VaultError> {
            lexical_normalize_creation_path(path)
        }
        fn personal_creation_target_exists(&self, path: &Path) -> Result<bool, VaultError> {
            Ok(self.0.lock().unwrap().contains_key(path))
        }
        fn validate_dedicated_parent(&self, _: &Path, _: &Path) -> Result<(), VaultError> {
            Ok(())
        }
    }

    struct MissingTargetFs(Arc<Mutex<HashMap<PathBuf, Vec<u8>>>>);
    impl VaultFs for MissingTargetFs {
        fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
            self.0
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
        }
        fn atomic_write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
            self.0.lock().unwrap().insert(path.into(), bytes.into());
            Ok(())
        }
        fn remove(&self, path: &Path) -> std::io::Result<()> {
            self.0
                .lock()
                .unwrap()
                .remove(path)
                .map(|_| ())
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
        }
        fn stable_file_identity(&self, _: &Path) -> Result<String, VaultError> {
            Err(VaultError::ContainerIdentity)
        }
        fn normalize_personal_creation_path(&self, path: &Path) -> Result<PathBuf, VaultError> {
            lexical_normalize_creation_path(path)
        }
        fn personal_creation_target_exists(&self, _: &Path) -> Result<bool, VaultError> {
            Ok(false)
        }
        fn validate_dedicated_parent(&self, _: &Path, _: &Path) -> Result<(), VaultError> {
            Err(VaultError::Validation)
        }
    }

    struct ParentOnlyAcl(Arc<AtomicBool>);
    impl AclApplier for ParentOnlyAcl {
        fn apply_and_verify(&self, _: &VaultAclPlan) -> Result<(), VaultError> {
            Err(VaultError::AclApply)
        }
        fn snapshot(&self, _: &VaultAclPlan) -> Result<Vec<AclSnapshot>, VaultError> {
            Err(VaultError::AclReadback)
        }
        fn restore(&self, _: &[AclSnapshot]) -> Result<(), VaultError> {
            Ok(())
        }
        fn decommission_and_snapshot(
            &self,
            plan: &VaultAclPlan,
            _: &str,
        ) -> Result<Vec<AclSnapshot>, VaultError> {
            self.0.store(true, Ordering::SeqCst);
            Ok(vec![AclSnapshot {
                path: plan.parent.clone(),
                descriptor: vec![],
                dacl_protected: true,
            }])
        }
    }

    struct ChangingTargetAcl(Arc<AtomicBool>);
    impl AclApplier for ChangingTargetAcl {
        fn apply_and_verify(&self, _: &VaultAclPlan) -> Result<(), VaultError> {
            Ok(())
        }
        fn snapshot(&self, plan: &VaultAclPlan) -> Result<Vec<AclSnapshot>, VaultError> {
            Ok(vec![AclSnapshot {
                path: plan.container.clone(),
                descriptor: vec![],
                dacl_protected: true,
            }])
        }
        fn restore(&self, _: &[AclSnapshot]) -> Result<(), VaultError> {
            self.0.store(true, Ordering::SeqCst);
            Ok(())
        }
        fn decommission_and_snapshot(
            &self,
            _: &VaultAclPlan,
            _: &str,
        ) -> Result<Vec<AclSnapshot>, VaultError> {
            Err(VaultError::AclReadback)
        }
    }

    /// Startup cannot prove the current ACL, while a normal decommission
    /// would be a mutation. The counter proves the recovery path never
    /// reaches that mutation seam.
    struct ReadbackFailAcl(Arc<AtomicUsize>);
    impl AclApplier for ReadbackFailAcl {
        fn apply_and_verify(&self, _: &VaultAclPlan) -> Result<(), VaultError> {
            Err(VaultError::AclApply)
        }
        fn snapshot(&self, _: &VaultAclPlan) -> Result<Vec<AclSnapshot>, VaultError> {
            Err(VaultError::AclReadback)
        }
        fn restore(&self, _: &[AclSnapshot]) -> Result<(), VaultError> {
            Ok(())
        }
        fn verify_exact(&self, _: &VaultAclPlan) -> Result<(), VaultError> {
            Err(VaultError::AclReadback)
        }
        fn decommission_and_snapshot(
            &self,
            _: &VaultAclPlan,
            _: &str,
        ) -> Result<Vec<AclSnapshot>, VaultError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(VaultError::AclReadback)
        }
    }
    fn policy(version: u64, expected: u64) -> VaultAccessPolicy {
        VaultAccessPolicy {
            schema_version: 1,
            policy_id: "p".into(),
            version,
            expected_previous_version: expected,
            entries: vec![VaultAccessEntry {
                id: "shared".into(),
                label: "Shared".into(),
                container_path: "C:\\vaults\\shared.hc".into(),
                container_identity: None,
                container_kind: wincmd_shared::vault_access::VaultContainerKind::Standard,
                primary_owner_sid: None,
                owner_account: "Admin".into(),
                access_pattern: None,
                syncthing_opt_in: None,
                cloud_backup: None,
                grants: vec![
                    wincmd_shared::vault_access::VaultGrantInput {
                        principal_name: "Admin".into(),
                        access: VaultAccess::Write,
                    },
                    wincmd_shared::vault_access::VaultGrantInput {
                        principal_name: "Partner".into(),
                        access: VaultAccess::Write,
                    },
                ],
                mount: wincmd_shared::vault_access::VaultMountPolicy {
                    presentation: VaultPresentation::Machine,
                    preferred_letter: Some("V".into()),
                },
            }],
        }
    }
    pub(super) fn store(files: Arc<Mutex<HashMap<PathBuf, Vec<u8>>>>) -> VaultAccessStore {
        VaultAccessStore::open(
            Box::new(Fs(files)),
            Box::new(Resolver),
            Box::new(Acl),
            PathBuf::from("/policy"),
        )
    }
    #[cfg(windows)]
    pub(super) fn windows_fs_store(dir: PathBuf) -> VaultAccessStore {
        VaultAccessStore::open(Box::new(WindowsVaultFs), Box::new(Resolver), Box::new(Acl), dir)
    }
    fn store_with_groups(
        files: Arc<Mutex<HashMap<PathBuf, Vec<u8>>>>,
        groups: Groups,
    ) -> VaultAccessStore {
        VaultAccessStore::open_with_groups(
            Box::new(Fs(files)),
            Box::new(Resolver),
            Box::new(Acl),
            Box::new(groups),
            PathBuf::from("/policy"),
        )
    }

    struct PersonalFs {
        files: Arc<Mutex<HashMap<PathBuf, Vec<u8>>>>,
        fail_next_write: Arc<AtomicBool>,
    }
    impl VaultFs for PersonalFs {
        fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
            self.files
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
        }
        fn atomic_write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
            if self.fail_next_write.swap(false, Ordering::SeqCst) {
                return Err(std::io::Error::from(std::io::ErrorKind::Other));
            }
            self.files.lock().unwrap().insert(path.into(), bytes.into());
            Ok(())
        }
        fn stable_file_identity(&self, _: &Path) -> Result<String, VaultError> {
            Ok("v:1:i:2".into())
        }
        fn normalize_personal_creation_path(&self, path: &Path) -> Result<PathBuf, VaultError> {
            lexical_normalize_creation_path(path)
        }
        fn personal_creation_target_exists(&self, path: &Path) -> Result<bool, VaultError> {
            Ok(self.files.lock().unwrap().contains_key(path))
        }
        fn personal_creation_target_identity(&self, path: &Path) -> Result<String, VaultError> {
            if self.files.lock().unwrap().contains_key(path) {
                Ok("v:1:i:2".into())
            } else {
                Err(VaultError::ContainerIdentity)
            }
        }
        fn validate_dedicated_parent(&self, _: &Path, _: &Path) -> Result<(), VaultError> {
            Ok(())
        }
    }
    struct PersonalAcl(Arc<AtomicBool>);
    impl AclApplier for PersonalAcl {
        fn apply_and_verify(&self, _: &VaultAclPlan) -> Result<(), VaultError> {
            Ok(())
        }
        fn snapshot(&self, _: &VaultAclPlan) -> Result<Vec<AclSnapshot>, VaultError> {
            Ok(vec![])
        }
        fn restore(&self, _: &[AclSnapshot]) -> Result<(), VaultError> {
            Ok(())
        }
        fn apply_container_and_verify(
            &self,
            _: &Path,
            _: &[ResolvedGrant],
        ) -> Result<(), VaultError> {
            if self.0.load(Ordering::SeqCst) {
                Err(VaultError::AclApply)
            } else {
                Ok(())
            }
        }
    }

    struct LegacyAcl {
        allowed_sid: &'static str,
        prepared: Arc<AtomicUsize>,
        restored: Arc<AtomicUsize>,
    }
    impl AclApplier for LegacyAcl {
        fn apply_and_verify(&self, _: &VaultAclPlan) -> Result<(), VaultError> {
            Ok(())
        }
        fn snapshot(&self, _: &VaultAclPlan) -> Result<Vec<AclSnapshot>, VaultError> {
            Ok(vec![])
        }
        fn restore(&self, snapshots: &[AclSnapshot]) -> Result<(), VaultError> {
            assert_eq!(snapshots[0].descriptor, b"original-acl");
            self.restored.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn inspect_legacy_personal(
            &self,
            container: &Path,
            caller_sid: &str,
            _: windows_sys::Win32::Foundation::HANDLE,
        ) -> Result<LegacyAclPreparation, VaultError> {
            if caller_sid != self.allowed_sid {
                return Err(VaultError::AclReadback);
            }
            self.prepared.fetch_add(1, Ordering::SeqCst);
            Ok(LegacyAclPreparation {
                container: container.to_path_buf(),
                identity: "v:1:i:2".into(),
                snapshots: vec![AclSnapshot {
                    path: container.to_path_buf(),
                    descriptor: b"original-acl".to_vec(),
                    dacl_protected: false,
                }],
                #[cfg(windows)]
                _lock: None,
            })
        }
        fn apply_legacy_personal(
            &self,
            _: &LegacyAclPreparation,
            _: &str,
        ) -> Result<(), VaultError> {
            Ok(())
        }
    }

    fn legacy_store(
        files: Arc<Mutex<HashMap<PathBuf, Vec<u8>>>>,
        fail_next_write: Arc<AtomicBool>,
        prepared: Arc<AtomicUsize>,
        restored: Arc<AtomicUsize>,
    ) -> VaultAccessStore {
        VaultAccessStore::open(
            Box::new(PersonalFs {
                files,
                fail_next_write,
            }),
            Box::new(Resolver),
            Box::new(LegacyAcl {
                allowed_sid: "S-1-5-21-owner",
                prepared,
                restored,
            }),
            PathBuf::from("/policy"),
        )
    }
    fn personal_store(
        files: Arc<Mutex<HashMap<PathBuf, Vec<u8>>>>,
        fail_next_write: Arc<AtomicBool>,
        fail_acl: Arc<AtomicBool>,
    ) -> VaultAccessStore {
        VaultAccessStore::open(
            Box::new(PersonalFs {
                files,
                fail_next_write,
            }),
            Box::new(Resolver),
            Box::new(PersonalAcl(fail_acl)),
            PathBuf::from("/policy"),
        )
    }

    fn personal_caller() -> PersonalCreationCaller<'static> {
        PersonalCreationCaller {
            owner_sid: "S-1-5-21-owner",
            session_id: 7,
            client_pid: 1_001,
            authentication_id: (55, -66),
        }
    }

    struct SwappingIdentityFs {
        files: Arc<Mutex<HashMap<PathBuf, Vec<u8>>>>,
        identity_reads: Arc<AtomicUsize>,
    }

    struct LegacySwappingIdentityFs {
        files: Arc<Mutex<HashMap<PathBuf, Vec<u8>>>>,
        identity_reads: Arc<AtomicUsize>,
    }
    impl VaultFs for LegacySwappingIdentityFs {
        fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
            self.files
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
        }
        fn atomic_write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
            self.files.lock().unwrap().insert(path.into(), bytes.into());
            Ok(())
        }
        fn stable_file_identity(&self, _: &Path) -> Result<String, VaultError> {
            let read = self.identity_reads.fetch_add(1, Ordering::SeqCst);
            Ok(if read == 0 { "v:1:i:2" } else { "v:1:i:99" }.into())
        }
        fn normalize_personal_creation_path(&self, path: &Path) -> Result<PathBuf, VaultError> {
            lexical_normalize_creation_path(path)
        }
        fn personal_creation_target_exists(&self, path: &Path) -> Result<bool, VaultError> {
            Ok(self.files.lock().unwrap().contains_key(path))
        }
        fn validate_dedicated_parent(&self, _: &Path, _: &Path) -> Result<(), VaultError> {
            Ok(())
        }
    }
    impl VaultFs for SwappingIdentityFs {
        fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
            self.files
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
        }
        fn atomic_write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
            self.files.lock().unwrap().insert(path.into(), bytes.into());
            Ok(())
        }
        fn stable_file_identity(&self, _: &Path) -> Result<String, VaultError> {
            let read = self.identity_reads.fetch_add(1, Ordering::SeqCst);
            Ok(if read < 2 { "v:1:i:2" } else { "v:1:i:99" }.into())
        }
        fn normalize_personal_creation_path(&self, path: &Path) -> Result<PathBuf, VaultError> {
            lexical_normalize_creation_path(path)
        }
        fn personal_creation_target_exists(&self, _: &Path) -> Result<bool, VaultError> {
            Ok(false)
        }
        fn validate_dedicated_parent(&self, _: &Path, _: &Path) -> Result<(), VaultError> {
            Ok(())
        }
    }
    struct RestoringAcl(Arc<AtomicBool>);
    impl AclApplier for RestoringAcl {
        fn apply_and_verify(&self, _: &VaultAclPlan) -> Result<(), VaultError> {
            Ok(())
        }
        fn snapshot(&self, plan: &VaultAclPlan) -> Result<Vec<AclSnapshot>, VaultError> {
            Ok(vec![AclSnapshot {
                path: plan.container.clone(),
                descriptor: vec![1],
                dacl_protected: true,
            }])
        }
        fn restore(&self, _: &[AclSnapshot]) -> Result<(), VaultError> {
            self.0.store(true, Ordering::SeqCst);
            Ok(())
        }
        fn apply_container_and_verify(
            &self,
            _: &Path,
            _: &[ResolvedGrant],
        ) -> Result<(), VaultError> {
            Ok(())
        }
    }

    #[test]
    fn applies_atomically_after_acl_verification() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let s = store(files.clone());
        assert_eq!(s.apply(policy(1, 0), 7).unwrap().version, 1);
        assert!(files
            .lock()
            .unwrap()
            .contains_key(&PathBuf::from("/policy").join(POLICY_FILE)));
    }

    #[test]
    fn syncthing_policy_eligibility_requires_one_owner_only_grant() {
        let owner_sid = "S-1-5-21-owner";
        let mut entry = policy(1, 0).entries.remove(0);
        entry.mount.presentation = VaultPresentation::PerUser;
        entry.primary_owner_sid = Some(owner_sid.into());
        let mut resolved = ResolvedEntry {
            id: entry.id.clone(),
            identity: "volume:1:file:2".into(),
            grants: vec![],
            authorization_grants: vec![ResolvedGrantRecord {
                sid: owner_sid.into(),
                access: VaultAccess::Write,
            }],
        };
        assert!(exclusive_per_user_policy_owner(
            &entry, &resolved, owner_sid
        ));

        resolved.authorization_grants.push(ResolvedGrantRecord {
            sid: "S-1-5-21-other".into(),
            access: VaultAccess::Write,
        });
        assert!(!exclusive_per_user_policy_owner(
            &entry, &resolved, owner_sid
        ));
    }

    #[test]
    fn clearing_policy_revokes_grants_memberships_and_durable_policy() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let groups = Groups::default();
        let memberships = Arc::clone(&groups.0);
        let acl = RecordingAcl::default();
        let applied_grants = Arc::clone(&acl.grants);
        let store = VaultAccessStore::open_with_groups(
            Box::new(Fs(Arc::clone(&files))),
            Box::new(Resolver),
            Box::new(acl),
            Box::new(groups),
            PathBuf::from("/policy"),
        );
        store.apply(policy(1, 0), 7).unwrap();

        let mut removal = policy(2, 1);
        removal.entries.clear();
        let status = store.clear(removal).unwrap();

        assert_eq!(status.validation_state, VaultValidationState::NeverApplied);
        assert!(store.policy().is_none());
        assert!(!files
            .lock()
            .unwrap()
            .contains_key(&PathBuf::from("/policy").join(POLICY_FILE)));
        assert!(applied_grants.lock().unwrap().last().unwrap().is_empty());
        assert!(
            memberships.lock().unwrap().is_empty(),
            "removing a policy must delete its service-owned Windows groups"
        );
    }

    #[test]
    fn failed_policy_file_removal_restores_acl_and_keeps_policy() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let acl = RecordingAcl::default();
        let restored = Arc::clone(&acl.restored);
        let groups = Groups::default();
        let memberships = Arc::clone(&groups.0);
        let store = VaultAccessStore::open_with_groups(
            Box::new(RemoveFailFs(Arc::clone(&files))),
            Box::new(Resolver),
            Box::new(acl),
            Box::new(groups),
            PathBuf::from("/policy"),
        );
        store.apply(policy(1, 0), 7).unwrap();
        let mut removal = policy(2, 1);
        removal.entries.clear();

        assert_eq!(store.clear(removal), Err(VaultError::Persistence));
        assert!(restored.load(Ordering::SeqCst));
        assert_eq!(store.policy().unwrap().version, 1);
        assert!(
            memberships
                .lock()
                .unwrap()
                .values()
                .any(|members| !members.is_empty()),
            "a failed deletion must restore the policy's local-group membership"
        );
        assert!(files
            .lock()
            .unwrap()
            .contains_key(&PathBuf::from("/policy").join(POLICY_FILE)));
    }

    #[test]
    fn missing_policy_file_stays_revoked_and_restart_has_no_policy() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let store = VaultAccessStore::open(
            Box::new(Fs(Arc::clone(&files))),
            Box::new(Resolver),
            Box::new(RecordingAcl::default()),
            PathBuf::from("/policy"),
        );
        store.apply(policy(1, 0), 7).unwrap();
        files
            .lock()
            .unwrap()
            .remove(&PathBuf::from("/policy").join(POLICY_FILE));
        let mut removal = policy(2, 1);
        removal.entries.clear();

        assert!(store.clear(removal).is_ok());
        assert!(store.policy().is_none());
        let restarted = VaultAccessStore::open(
            Box::new(Fs(files)),
            Box::new(Resolver),
            Box::new(RecordingAcl::default()),
            PathBuf::from("/policy"),
        );
        restarted.load_at_startup();
        assert!(restarted.policy().is_none());
        assert_eq!(
            restarted.status().validation_state,
            VaultValidationState::NeverApplied
        );
    }

    #[test]
    fn degraded_policy_can_be_removed_without_resolving_deleted_principals() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let installed = VaultAccessStore::open(
            Box::new(Fs(Arc::clone(&files))),
            Box::new(Resolver),
            Box::new(RecordingAcl::default()),
            PathBuf::from("/policy"),
        );
        installed.apply(policy(1, 0), 7).unwrap();

        let restarted = VaultAccessStore::open(
            Box::new(Fs(files)),
            Box::new(RejectingResolver),
            Box::new(RecordingAcl::default()),
            PathBuf::from("/policy"),
        );
        restarted.load_at_startup();
        assert_eq!(
            restarted.status().validation_state,
            VaultValidationState::Degraded
        );
        assert_eq!(
            restarted.status().entries[0].result,
            VaultEntryResult::PrincipalResolutionFailed
        );
        let mut removal = policy(2, 1);
        removal.entries.clear();
        assert!(restarted.clear(removal).is_ok());
        assert!(restarted.policy().is_none());
    }

    #[test]
    fn missing_container_still_revokes_the_surviving_parent() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let installed = VaultAccessStore::open(
            Box::new(Fs(Arc::clone(&files))),
            Box::new(Resolver),
            Box::new(RecordingAcl::default()),
            PathBuf::from("/policy"),
        );
        installed.apply(policy(1, 0), 7).unwrap();

        let parent_revoked = Arc::new(AtomicBool::new(false));
        let restarted = VaultAccessStore::open(
            Box::new(MissingTargetFs(files)),
            Box::new(Resolver),
            Box::new(ParentOnlyAcl(Arc::clone(&parent_revoked))),
            PathBuf::from("/policy"),
        );
        restarted.load_at_startup();
        assert_eq!(
            restarted.status().validation_state,
            VaultValidationState::Degraded
        );
        assert_eq!(
            restarted.status().entries[0].result,
            VaultEntryResult::ContainerIdentityFailed
        );
        let mut removal = policy(2, 1);
        removal.entries.clear();
        assert!(restarted.clear(removal).is_ok());
        assert!(parent_revoked.load(Ordering::SeqCst));
    }

    #[test]
    fn degraded_policy_keeps_administrator_revision_without_restoring_owner_access() {
        struct SidResolver;
        impl PrincipalResolver for SidResolver {
            fn resolve_sid(&self, name: &str) -> Result<String, VaultError> {
                Ok(name.into())
            }
        }
        let owner_sid = "S-1-5-21-1-2-3-1001";
        let files = Arc::new(Mutex::new(HashMap::new()));
        let installed = VaultAccessStore::open(
            Box::new(Fs(Arc::clone(&files))),
            Box::new(SidResolver),
            Box::new(RecordingAcl::default()),
            PathBuf::from("/policy"),
        );
        let mut requested = policy(1, 0);
        requested.entries[0].owner_account = owner_sid.into();
        requested.entries[0].primary_owner_sid = Some(owner_sid.into());
        requested.entries[0].grants = vec![wincmd_shared::vault_access::VaultGrantInput {
            principal_name: owner_sid.into(),
            access: VaultAccess::Write,
        }];
        requested.entries[0].mount.presentation = VaultPresentation::PerUser;
        installed.apply(requested, 7).unwrap();
        assert_eq!(installed.caller_projection(owner_sid).entries.len(), 1);
        assert!(
            installed
                .authorize_mount("shared", &[owner_sid.into()])
                .allowed
        );

        let restarted = VaultAccessStore::open(
            Box::new(MissingTargetFs(files)),
            Box::new(SidResolver),
            Box::new(RecordingAcl::default()),
            PathBuf::from("/policy"),
        );
        restarted.load_at_startup();
        assert_eq!(
            restarted.status().validation_state,
            VaultValidationState::Degraded
        );
        let administrator = restarted.administrator_projection();
        assert_eq!(administrator.policy_id.as_deref(), Some("p"));
        assert_eq!(administrator.version, 1);
        assert_eq!(administrator.expected_previous_version, 1);
        assert_eq!(administrator.entries.len(), 1);
        assert_eq!(administrator.entries[0].entry.id, "shared");
        assert_eq!(
            administrator.entries[0].container_path_state,
            wincmd_shared::vault_access::VaultContainerPathState::Unavailable
        );
        assert!(administrator.entries[0].canonical_container_path.is_none());
        let owner = restarted.caller_projection(owner_sid);
        assert!(owner.policy_id.is_none());
        assert!(owner.entries.is_empty());
        assert!(
            !restarted
                .authorize_mount("shared", &[owner_sid.into()])
                .allowed
        );
    }

    #[test]
    fn apply_preflight_rejects_a_missing_container_without_mutating_policy_state() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let store = VaultAccessStore::open(
            Box::new(MissingTargetFs(files)),
            Box::new(Resolver),
            Box::new(RecordingAcl::default()),
            PathBuf::from("/policy"),
        );
        assert_eq!(
            store.preflight_apply(policy(1, 0)),
            Err(VaultError::ContainerIdentity)
        );
        assert!(store.policy().is_none());
    }

    #[test]
    fn target_change_between_verification_and_revoke_keeps_policy_fail_closed() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let installed = VaultAccessStore::open(
            Box::new(Fs(Arc::clone(&files))),
            Box::new(Resolver),
            Box::new(RecordingAcl::default()),
            PathBuf::from("/policy"),
        );
        installed.apply(policy(1, 0), 7).unwrap();

        let restored = Arc::new(AtomicBool::new(false));
        let restarted = VaultAccessStore::open(
            Box::new(Fs(files)),
            Box::new(Resolver),
            Box::new(ChangingTargetAcl(Arc::clone(&restored))),
            PathBuf::from("/policy"),
        );
        restarted.load_at_startup();
        let mut removal = policy(2, 1);
        removal.entries.clear();
        assert_eq!(restarted.clear(removal), Err(VaultError::AclReadback));
        assert!(restored.load(Ordering::SeqCst));
        assert_eq!(restarted.policy().unwrap().version, 1);
        assert_eq!(
            restarted.status().validation_state,
            VaultValidationState::Degraded
        );
    }

    #[test]
    fn forget_degraded_entry_removes_only_durable_record_and_leaves_acl_and_groups() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let groups = Groups::default();
        let memberships = Arc::clone(&groups.0);
        let installed = VaultAccessStore::open_with_groups(
            Box::new(Fs(Arc::clone(&files))),
            Box::new(Resolver),
            Box::new(RecordingAcl::default()),
            Box::new(groups),
            PathBuf::from("/policy"),
        );
        installed.apply(policy(1, 0), 7).unwrap();
        assert!(
            !memberships.lock().unwrap().is_empty(),
            "the installed policy must own deterministic local groups before recovery"
        );

        let decommission_calls = Arc::new(AtomicUsize::new(0));
        let restarted = VaultAccessStore::open_with_groups(
            Box::new(Fs(Arc::clone(&files))),
            Box::new(Resolver),
            Box::new(ReadbackFailAcl(Arc::clone(&decommission_calls))),
            Box::new(Groups(Arc::clone(&memberships))),
            PathBuf::from("/policy"),
        );
        restarted.load_at_startup();
        assert_eq!(
            restarted.status().validation_state,
            VaultValidationState::Degraded
        );

        let status = restarted
            .forget_entry_policy_only("shared", "p", 1)
            .unwrap();

        assert_eq!(status.validation_state, VaultValidationState::NeverApplied);
        assert!(restarted.policy().is_none());
        assert_eq!(decommission_calls.load(Ordering::SeqCst), 0);
        assert!(
            !memberships.lock().unwrap().is_empty(),
            "forget-only recovery must leave Windows local groups untouched"
        );
        assert!(
            !files
                .lock()
                .unwrap()
                .contains_key(&PathBuf::from("/policy").join(POLICY_FILE)),
            "the final forgotten entry removes only the durable policy document"
        );
    }

    #[test]
    fn forget_degraded_entry_preserves_other_durable_entries() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let mut installed_policy = policy(1, 0);
        let mut retained = installed_policy.entries[0].clone();
        retained.id = "retained".into();
        retained.label = "Retained".into();
        retained.container_path = "C:\\retained-vaults\\retained.hc".into();
        retained.mount.preferred_letter = Some("K".into());
        installed_policy.entries.push(retained);

        let installed = VaultAccessStore::open(
            Box::new(Fs(Arc::clone(&files))),
            Box::new(Resolver),
            Box::new(RecordingAcl::default()),
            PathBuf::from("/policy"),
        );
        installed.apply(installed_policy, 7).unwrap();

        let decommission_calls = Arc::new(AtomicUsize::new(0));
        let restarted = VaultAccessStore::open(
            Box::new(Fs(Arc::clone(&files))),
            Box::new(Resolver),
            Box::new(ReadbackFailAcl(Arc::clone(&decommission_calls))),
            PathBuf::from("/policy"),
        );
        restarted.load_at_startup();
        assert_eq!(
            restarted.status().validation_state,
            VaultValidationState::Degraded
        );

        let status = restarted
            .forget_entry_policy_only("shared", "p", 1)
            .unwrap();

        assert_eq!(status.validation_state, VaultValidationState::Degraded);
        assert_eq!(status.version, 2);
        let remaining = restarted.policy().unwrap();
        assert_eq!(remaining.version, 2);
        assert_eq!(remaining.expected_previous_version, 1);
        assert_eq!(remaining.entries.len(), 1);
        assert_eq!(remaining.entries[0].id, "retained");
        assert_eq!(decommission_calls.load(Ordering::SeqCst), 0);
        assert!(files
            .lock()
            .unwrap()
            .contains_key(&PathBuf::from("/policy").join(POLICY_FILE)));
    }

    #[test]
    fn forget_entry_rejects_healthy_stale_and_unknown_requests() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let store = VaultAccessStore::open(
            Box::new(Fs(files)),
            Box::new(Resolver),
            Box::new(RecordingAcl::default()),
            PathBuf::from("/policy"),
        );
        store.apply(policy(1, 0), 7).unwrap();

        assert_eq!(
            store.forget_entry_policy_only("shared", "p", 1),
            Err(VaultError::Validation),
            "a current policy must use normal ACL-revoking removal"
        );
        assert_eq!(
            store.forget_entry_policy_only("missing", "p", 0),
            Err(VaultError::Validation)
        );
        assert_eq!(store.policy().unwrap().version, 1);
    }

    #[test]
    fn forget_degraded_entry_keeps_policy_when_record_deletion_fails() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let installed = VaultAccessStore::open(
            Box::new(Fs(Arc::clone(&files))),
            Box::new(Resolver),
            Box::new(RecordingAcl::default()),
            PathBuf::from("/policy"),
        );
        installed.apply(policy(1, 0), 7).unwrap();

        let restarted = VaultAccessStore::open(
            Box::new(RemoveFailFs(Arc::clone(&files))),
            Box::new(Resolver),
            Box::new(ReadbackFailAcl(Arc::new(AtomicUsize::new(0)))),
            PathBuf::from("/policy"),
        );
        restarted.load_at_startup();
        assert_eq!(
            restarted.status().validation_state,
            VaultValidationState::Degraded
        );

        assert_eq!(
            restarted.forget_entry_policy_only("shared", "p", 1),
            Err(VaultError::Persistence)
        );
        assert_eq!(restarted.policy().unwrap().version, 1);
        assert_eq!(
            restarted.status().validation_state,
            VaultValidationState::Degraded
        );
        assert!(files
            .lock()
            .unwrap()
            .contains_key(&PathBuf::from("/policy").join(POLICY_FILE)));
    }

    #[test]
    fn clear_rejects_stale_or_nonempty_requests() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let store = VaultAccessStore::open(
            Box::new(Fs(files)),
            Box::new(Resolver),
            Box::new(RecordingAcl::default()),
            PathBuf::from("/policy"),
        );
        store.apply(policy(1, 0), 7).unwrap();
        let mut stale = policy(1, 0);
        stale.entries.clear();
        assert_eq!(store.clear(stale), Err(VaultError::Validation));
        assert_eq!(store.clear(policy(2, 1)), Err(VaultError::Validation));
        assert_eq!(store.policy().unwrap().version, 1);
    }

    #[test]
    fn personal_creation_requires_the_bound_broker_lifecycle_before_acl() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let store = personal_store(
            files.clone(),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let reservation = store
            .begin_personal_registration("C:\\vaults\\personal.hc", personal_caller(), 41, 100)
            .unwrap();
        assert!(matches!(
            store.complete_personal_registration(&reservation, 101),
            Err(VaultError::Validation)
        ));

        files.lock().unwrap().insert(
            PathBuf::from("C:\\vaults\\personal.hc"),
            b"created vault".to_vec(),
        );
        store
            .record_personal_broker_completion(&reservation, "C:\\vaults\\personal.hc", 102)
            .unwrap();
        assert!(store
            .complete_personal_registration(&reservation, 103)
            .is_ok());
    }

    #[test]
    #[cfg(windows)]
    fn registered_personal_vault_accepts_picker_path_but_rejects_other_owner_and_replacement() {
        let directory = std::env::temp_dir().join(format!(
            "wincmd-personal-lookup-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir(&directory).unwrap();
        let container = directory.join("personal.hc");
        std::fs::write(&container, b"test container").unwrap();
        let fs = WindowsVaultFs;
        let canonical = fs.normalize_personal_creation_path(&container).unwrap();
        assert_ne!(
            personal_key(&canonical.to_string_lossy()),
            personal_key(&container.to_string_lossy())
        );
        let store = VaultAccessStore::open(
            Box::new(WindowsVaultFs),
            Box::new(Resolver),
            Box::new(PersonalAcl(Arc::new(AtomicBool::new(false)))),
            directory.join("policy"),
        );
        let record = PersonalVaultRecord {
            container_path: canonical.to_string_lossy().into_owned(),
            container_identity: fs.stable_file_identity(&container).unwrap(),
            owner_sid: "S-1-5-21-owner".into(),
            scope: VaultPresentation::PerUser,
            created_by_session: 1,
            syncthing_opt_in: None,
        };
        store
            .state
            .lock()
            .unwrap()
            .personal
            .insert(personal_key(&record.container_path), record.clone());
        let picker_path = container.to_string_lossy();
        assert!(store
            .personal_for_owner(&picker_path, "S-1-5-21-owner")
            .unwrap()
            .is_some());
        assert!(store
            .personal_for_owner(&picker_path, "S-1-5-21-other")
            .unwrap()
            .is_none());
        let mut legacy_record = record;
        legacy_record.container_path = picker_path.to_string();
        {
            let mut state = store.state.lock().unwrap();
            state.personal.clear();
            state
                .personal
                .insert(personal_key(&picker_path), legacy_record);
        }
        for request_path in [picker_path.as_ref(), canonical.to_str().unwrap()] {
            assert!(store
                .personal_for_owner(request_path, "S-1-5-21-owner")
                .unwrap()
                .is_some());
            assert!(store
                .personal_for_owner(request_path, "S-1-5-21-other")
                .unwrap()
                .is_none());
            let denied =
                store.prepare_legacy_personal_mount(request_path, "S-1-5-21-other", 1, 1 as _);
            assert!(
                matches!(denied, Err(VaultError::Validation)),
                "unexpected denial: {:?}",
                denied.err()
            );
        }
        std::fs::rename(&container, directory.join("original.hc")).unwrap();
        std::fs::write(&container, b"replacement container").unwrap();
        assert!(store
            .personal_for_owner(&picker_path, "S-1-5-21-owner")
            .unwrap()
            .is_none());
        assert_eq!(
            store
                .personal_registration_state(&picker_path, "S-1-5-21-owner")
                .unwrap(),
            PersonalVaultRegistrationState::IdentityChanged
        );
        assert_eq!(
            store
                .personal_registration_state(&picker_path, "S-1-5-21-other")
                .unwrap(),
            PersonalVaultRegistrationState::RegisteredElsewhere
        );
        assert!(matches!(
            store.prepare_legacy_personal_mount(&picker_path, "S-1-5-21-owner", 1, 1 as _),
            Err(VaultError::Validation)
        ));
        {
            let mut state = store.state.lock().unwrap();
            let legacy_record = state
                .personal
                .get(&personal_key(&picker_path))
                .unwrap()
                .clone();
            state
                .personal
                .insert(personal_key(&canonical.to_string_lossy()), legacy_record);
        }
        assert!(matches!(
            store.personal_for_owner(&picker_path, "S-1-5-21-owner"),
            Err(VaultError::Persistence)
        ));
        std::fs::remove_file(&container).unwrap();
        std::fs::remove_file(directory.join("original.hc")).unwrap();
        std::fs::remove_dir(&directory).unwrap();
    }

    #[test]
    fn personal_creation_rejects_pending_path_alias() {
        let store = personal_store(
            Arc::new(Mutex::new(HashMap::new())),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let reservation = store
            .begin_personal_registration("C:\\vaults\\personal.hc", personal_caller(), 41, 100)
            .unwrap();
        {
            let mut state = store.state.lock().unwrap();
            let key = personal_key(&reservation.normalized_path);
            let pending = state.personal_pending.remove(&key).unwrap();
            state
                .personal_pending
                .insert(personal_key_alias(&key), pending);
        }
        assert_eq!(
            store
                .begin_personal_registration("C:\\vaults\\personal.hc", personal_caller(), 42, 101)
                .err(),
            Some(VaultError::Validation)
        );
    }

    #[test]
    fn personal_path_aliases_cover_dos_and_unc_in_both_directions() {
        for (ordinary, verbatim) in [
            (r"c:\vaults\personal.hc", r"\\?\c:\vaults\personal.hc"),
            (
                r"\\server\share\personal.hc",
                r"\\?\unc\server\share\personal.hc",
            ),
        ] {
            assert_eq!(personal_key_alias(ordinary), verbatim);
            assert_eq!(personal_key_alias(verbatim), ordinary);
        }
    }

    #[test]
    fn legacy_owner_mount_preparation_commits_and_survives_restart() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        files.lock().unwrap().insert(
            PathBuf::from("C:\\vaults\\legacy.hc"),
            b"legacy vault".to_vec(),
        );
        let prepared = Arc::new(AtomicUsize::new(0));
        let restored = Arc::new(AtomicUsize::new(0));
        let store = legacy_store(
            Arc::clone(&files),
            Arc::new(AtomicBool::new(false)),
            Arc::clone(&prepared),
            Arc::clone(&restored),
        );
        let recovery = store
            .prepare_legacy_personal_mount("C:\\vaults\\legacy.hc", "S-1-5-21-owner", 7, 1 as _)
            .unwrap();
        let record = store
            .commit_legacy_personal_mount(&recovery, "S-1-5-21-owner", 7)
            .unwrap();
        assert_eq!(record.owner_sid, "S-1-5-21-owner");
        assert_eq!(record.scope, VaultPresentation::PerUser);
        assert_eq!(prepared.load(Ordering::SeqCst), 1);
        assert_eq!(restored.load(Ordering::SeqCst), 0);
        drop(recovery);
        assert!(store
            .prepare_legacy_personal_mount("C:\\vaults\\legacy.hc", "S-1-5-21-owner", 7, 1 as _,)
            .is_err());
        assert_eq!(prepared.load(Ordering::SeqCst), 1);

        let restarted = legacy_store(
            files,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
        );
        restarted.load_at_startup();
        assert_eq!(
            restarted
                .personal_for_owner("C:\\vaults\\legacy.hc", "S-1-5-21-owner")
                .unwrap()
                .unwrap()
                .scope,
            VaultPresentation::PerUser
        );
        assert!(
            matches!(restarted.selected_container_mount_route("C:\\vaults\\legacy.hc", "S-1-5-21-owner", 7).unwrap(),
            SelectedContainerMountRoute::Unmanaged { record } if record.scope == VaultPresentation::Machine)
        );
    }

    #[test]
    fn legacy_non_owner_is_rejected_before_acl_mutation() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        files.lock().unwrap().insert(
            PathBuf::from("C:\\vaults\\legacy.hc"),
            b"legacy vault".to_vec(),
        );
        let prepared = Arc::new(AtomicUsize::new(0));
        let store = legacy_store(
            files,
            Arc::new(AtomicBool::new(false)),
            Arc::clone(&prepared),
            Arc::new(AtomicUsize::new(0)),
        );
        assert!(store
            .prepare_legacy_personal_mount("C:\\vaults\\legacy.hc", "S-1-5-21-other", 7, 1 as _,)
            .is_err());
        assert_eq!(prepared.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn legacy_mount_failure_restores_acl_and_leaves_no_registration() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        files.lock().unwrap().insert(
            PathBuf::from("C:\\vaults\\legacy.hc"),
            b"legacy vault".to_vec(),
        );
        let restored = Arc::new(AtomicUsize::new(0));
        let store = legacy_store(
            files,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicUsize::new(0)),
            Arc::clone(&restored),
        );
        let recovery = store
            .prepare_legacy_personal_mount("C:\\vaults\\legacy.hc", "S-1-5-21-owner", 7, 1 as _)
            .unwrap();
        store.restore_legacy_personal_mount(recovery).unwrap();
        assert_eq!(restored.load(Ordering::SeqCst), 1);
        assert!(store
            .personal_for_owner("C:\\vaults\\legacy.hc", "S-1-5-21-owner")
            .unwrap()
            .is_none());
    }

    #[test]
    fn legacy_crash_journal_restores_acl_on_restart_after_mount_cleanup() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        files.lock().unwrap().insert(
            PathBuf::from("C:\\vaults\\legacy.hc"),
            b"legacy vault".to_vec(),
        );
        let restored = Arc::new(AtomicUsize::new(0));
        let initial = legacy_store(
            Arc::clone(&files),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicUsize::new(0)),
            Arc::clone(&restored),
        );
        let recovery = initial
            .prepare_legacy_personal_mount("C:\\vaults\\legacy.hc", "S-1-5-21-owner", 7, 1 as _)
            .unwrap();
        drop(recovery);
        drop(initial);

        let restarted = legacy_store(
            files,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicUsize::new(0)),
            Arc::clone(&restored),
        );
        restarted.load_at_startup_after_mount_cleanup(&HashSet::from(["v:1:i:2".into()]));
        assert_eq!(restored.load(Ordering::SeqCst), 1);
        assert!(restarted
            .personal_for_owner("C:\\vaults\\legacy.hc", "S-1-5-21-owner")
            .unwrap()
            .is_none());
    }

    #[test]
    fn legacy_crash_journal_waits_when_mount_cleanup_failed() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        files.lock().unwrap().insert(
            PathBuf::from("C:\\vaults\\legacy.hc"),
            b"legacy vault".to_vec(),
        );
        let initial = legacy_store(
            Arc::clone(&files),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
        );
        drop(
            initial
                .prepare_legacy_personal_mount("C:\\vaults\\legacy.hc", "S-1-5-21-owner", 7, 1 as _)
                .unwrap(),
        );
        drop(initial);

        let restored = Arc::new(AtomicUsize::new(0));
        let restarted = legacy_store(
            files,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicUsize::new(0)),
            Arc::clone(&restored),
        );
        restarted.load_at_startup_after_mount_cleanup(&HashSet::new());
        assert_eq!(restored.load(Ordering::SeqCst), 0);
        assert!(matches!(
            restarted.prepare_legacy_personal_mount(
                "C:\\vaults\\another.hc",
                "S-1-5-21-owner",
                7,
                1 as _,
            ),
            Err(VaultError::Persistence)
        ));
    }

    #[test]
    fn malformed_personal_registry_blocks_new_recovery() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        files.lock().unwrap().insert(
            PathBuf::from("/policy").join(PERSONAL_VAULTS_FILE),
            b"not-json".to_vec(),
        );
        let store = legacy_store(
            files,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
        );
        store.load_at_startup();
        assert!(matches!(
            store.prepare_legacy_personal_mount(
                "C:\\vaults\\legacy.hc",
                "S-1-5-21-owner",
                7,
                1 as _,
            ),
            Err(VaultError::Persistence)
        ));
    }

    #[test]
    fn duplicate_recovery_journal_is_preserved_and_blocks_new_recovery() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        files.lock().unwrap().insert(
            PathBuf::from("C:\\vaults\\legacy.hc"),
            b"legacy vault".to_vec(),
        );
        let initial = legacy_store(
            Arc::clone(&files),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
        );
        drop(
            initial
                .prepare_legacy_personal_mount("C:\\vaults\\legacy.hc", "S-1-5-21-owner", 7, 1 as _)
                .unwrap(),
        );
        drop(initial);

        let registry_path = PathBuf::from("/policy").join(PERSONAL_VAULTS_FILE);
        let mut registry: PersonalVaultRegistry =
            serde_json::from_slice(files.lock().unwrap().get(&registry_path).unwrap()).unwrap();
        registry
            .legacy_recoveries
            .push(registry.legacy_recoveries[0].clone());
        let duplicate_bytes = serde_json::to_vec(&registry).unwrap();
        files
            .lock()
            .unwrap()
            .insert(registry_path.clone(), duplicate_bytes.clone());

        let restarted = legacy_store(
            Arc::clone(&files),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
        );
        restarted.load_at_startup_after_mount_cleanup(&HashSet::from(["v:1:i:2".into()]));
        assert_eq!(
            files.lock().unwrap().get(&registry_path),
            Some(&duplicate_bytes)
        );
        assert!(matches!(
            restarted.prepare_legacy_personal_mount(
                "C:\\vaults\\another.hc",
                "S-1-5-21-owner",
                7,
                1 as _,
            ),
            Err(VaultError::Persistence)
        ));
    }

    #[test]
    fn legacy_persistence_failure_restores_acl_and_does_not_register() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        files.lock().unwrap().insert(
            PathBuf::from("C:\\vaults\\legacy.hc"),
            b"legacy vault".to_vec(),
        );
        let fail_write = Arc::new(AtomicBool::new(false));
        let restored = Arc::new(AtomicUsize::new(0));
        let store = legacy_store(
            files,
            Arc::clone(&fail_write),
            Arc::new(AtomicUsize::new(0)),
            Arc::clone(&restored),
        );
        let recovery = store
            .prepare_legacy_personal_mount("C:\\vaults\\legacy.hc", "S-1-5-21-owner", 7, 1 as _)
            .unwrap();
        fail_write.store(true, Ordering::SeqCst);
        assert_eq!(
            store.commit_legacy_personal_mount(&recovery, "S-1-5-21-owner", 7),
            Err(VaultError::Persistence)
        );
        store.restore_legacy_personal_mount(recovery).unwrap();
        assert_eq!(restored.load(Ordering::SeqCst), 1);
        assert!(store
            .personal_for_owner("C:\\vaults\\legacy.hc", "S-1-5-21-owner")
            .unwrap()
            .is_none());
    }

    #[test]
    fn legacy_identity_swap_is_rejected_restored_and_not_registered() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        files.lock().unwrap().insert(
            PathBuf::from("C:\\vaults\\legacy.hc"),
            b"legacy vault".to_vec(),
        );
        let restored = Arc::new(AtomicUsize::new(0));
        let store = VaultAccessStore::open(
            Box::new(LegacySwappingIdentityFs {
                files,
                identity_reads: Arc::new(AtomicUsize::new(0)),
            }),
            Box::new(Resolver),
            Box::new(LegacyAcl {
                allowed_sid: "S-1-5-21-owner",
                prepared: Arc::new(AtomicUsize::new(0)),
                restored: Arc::clone(&restored),
            }),
            PathBuf::from("/policy"),
        );
        assert_eq!(
            store
                .prepare_legacy_personal_mount(
                    "C:\\vaults\\legacy.hc",
                    "S-1-5-21-owner",
                    7,
                    1 as _,
                )
                .err(),
            Some(VaultError::ContainerIdentity)
        );
        assert_eq!(restored.load(Ordering::SeqCst), 1);
        assert!(store
            .personal_for_owner("C:\\vaults\\legacy.hc", "S-1-5-21-owner")
            .unwrap()
            .is_none());
    }

    #[test]
    fn personal_creation_rejects_preexisting_or_unrelated_files() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        files.lock().unwrap().insert(
            PathBuf::from("C:\\vaults\\existing.hc"),
            b"not a new vault".to_vec(),
        );
        let store = personal_store(
            files.clone(),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        assert!(matches!(
            store.begin_personal_registration(
                "C:\\vaults\\existing.hc",
                personal_caller(),
                41,
                100,
            ),
            Err(VaultError::PersonalTargetExists)
        ));
        // A taken name is reported as such; an unusable path stays a plain validation failure.
        assert!(matches!(
            store.begin_personal_registration(
                "C:\\vaults\\..\\escape.hc",
                personal_caller(),
                40,
                100,
            ),
            Err(VaultError::Validation)
        ));

        let reservation = store
            .begin_personal_registration("C:\\vaults\\personal.hc", personal_caller(), 42, 100)
            .unwrap();
        assert!(matches!(
            store.record_personal_broker_completion(&reservation, "C:\\vaults\\existing.hc", 101,),
            Err(VaultError::Validation)
        ));
        assert!(store
            .begin_personal_registration("C:\\vaults\\..\\escape.hc", personal_caller(), 43, 100,)
            .is_err());
    }

    #[test]
    fn personal_creation_reserves_only_the_exact_active_policy_path() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let store = VaultAccessStore::open(
            Box::new(Fs(files)),
            Box::new(Resolver),
            Box::new(Acl),
            PathBuf::from("/policy"),
        );
        let mut managed = policy(1, 0);
        managed.entries[0].container_path = "C:\\vaults\\managed.hc".into();
        store.apply(managed, 7).unwrap();

        assert_eq!(
            store
                .begin_personal_registration(
                    "C:\\vaults\\managed.hc",
                    personal_caller(),
                    41,
                    100,
                )
                .err(),
            Some(VaultError::PolicyPathReserved),
            "a deleted/replaced managed file must be repaired in Fleet before its exact name is reused"
        );
        assert!(
            store
                .begin_personal_registration("C:\\vaults\\sibling.hc", personal_caller(), 42, 100)
                .is_ok(),
            "a policy must never reserve its parent folder or a sibling container filename"
        );
    }

    #[test]
    fn personal_creation_reclaims_only_a_deleted_completed_container_record() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let store = personal_store(
            files.clone(),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let path = "C:\\vaults\\deleted.hc";
        let stale = PersonalVaultRecord {
            container_path: path.into(),
            container_identity: "v:old:i:old".into(),
            owner_sid: "S-1-5-21-former-owner".into(),
            scope: VaultPresentation::PerUser,
            created_by_session: 3,
            syncthing_opt_in: None,
        };
        store
            .state
            .lock()
            .unwrap()
            .personal
            .insert(personal_key(path), stale);

        let reservation = store
            .begin_personal_registration(path, personal_caller(), 41, 100)
            .expect("a deleted container must not reserve its old filename forever");
        assert_eq!(reservation.normalized_path(), path);
        let state = store.state.lock().unwrap();
        assert!(!state.personal.contains_key(&personal_key(path)));
        assert!(state.personal_pending.contains_key(&personal_key(path)));
        drop(state);

        let persisted = files
            .lock()
            .unwrap()
            .get(&PathBuf::from("/policy").join(PERSONAL_VAULTS_FILE))
            .cloned()
            .expect("replacement reservation must atomically replace the stale record");
        let registry: PersonalVaultRegistry = serde_json::from_slice(&persisted).unwrap();
        assert!(registry.records.is_empty());
        assert_eq!(registry.pending.len(), 1);
        assert_eq!(registry.pending[0].container_path, path);
    }

    #[test]
    fn personal_creation_never_reclaims_a_record_when_the_file_still_exists() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let path = PathBuf::from("C:\\vaults\\existing.hc");
        files
            .lock()
            .unwrap()
            .insert(path.clone(), b"must not overwrite".to_vec());
        let store = personal_store(
            files,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let stale = PersonalVaultRecord {
            container_path: path.to_string_lossy().into_owned(),
            container_identity: "v:old:i:old".into(),
            owner_sid: "S-1-5-21-former-owner".into(),
            scope: VaultPresentation::PerUser,
            created_by_session: 3,
            syncthing_opt_in: None,
        };
        let key = personal_key(&path.to_string_lossy());
        store
            .state
            .lock()
            .unwrap()
            .personal
            .insert(key.clone(), stale);

        assert_eq!(
            store
                .begin_personal_registration(&path.to_string_lossy(), personal_caller(), 41, 100)
                .err(),
            Some(VaultError::PersonalTargetExists)
        );
        let state = store.state.lock().unwrap();
        assert!(state.personal.contains_key(&key));
        assert!(!state.personal_pending.contains_key(&key));
    }

    #[test]
    fn personal_creation_keeps_stale_record_when_replacement_reservation_cannot_persist() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let fail_next_write = Arc::new(AtomicBool::new(true));
        let store = personal_store(
            files,
            Arc::clone(&fail_next_write),
            Arc::new(AtomicBool::new(false)),
        );
        let path = "C:\\vaults\\deleted.hc";
        let stale = PersonalVaultRecord {
            container_path: path.into(),
            container_identity: "v:old:i:old".into(),
            owner_sid: "S-1-5-21-former-owner".into(),
            scope: VaultPresentation::PerUser,
            created_by_session: 3,
            syncthing_opt_in: None,
        };
        let key = personal_key(path);
        store
            .state
            .lock()
            .unwrap()
            .personal
            .insert(key.clone(), stale);

        assert_eq!(
            store
                .begin_personal_registration(path, personal_caller(), 41, 100)
                .err(),
            Some(VaultError::Persistence)
        );
        let state = store.state.lock().unwrap();
        assert!(state.personal.contains_key(&key));
        assert!(!state.personal_pending.contains_key(&key));
    }

    #[test]
    fn personal_creation_does_not_choose_between_ambiguous_stale_alias_records() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let store = personal_store(
            files,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let path = "C:\\vaults\\deleted.hc";
        let record = PersonalVaultRecord {
            container_path: path.into(),
            container_identity: "v:old:i:old".into(),
            owner_sid: "S-1-5-21-former-owner".into(),
            scope: VaultPresentation::PerUser,
            created_by_session: 3,
            syncthing_opt_in: None,
        };
        let key = personal_key(path);
        let alias = personal_key_alias(&key);
        let mut state = store.state.lock().unwrap();
        state.personal.insert(key.clone(), record.clone());
        state.personal.insert(alias, record);
        drop(state);

        assert_eq!(
            store
                .begin_personal_registration(path, personal_caller(), 41, 100)
                .err(),
            Some(VaultError::Validation)
        );
        let state = store.state.lock().unwrap();
        assert_eq!(state.personal.len(), 2);
        assert!(state.personal_pending.is_empty());
    }

    #[test]
    fn personal_creation_identity_swap_restores_acl_and_never_registers() {
        let reads = Arc::new(AtomicUsize::new(0));
        let restored = Arc::new(AtomicBool::new(false));
        let store = VaultAccessStore::open(
            Box::new(SwappingIdentityFs {
                files: Arc::new(Mutex::new(HashMap::new())),
                identity_reads: reads,
            }),
            Box::new(Resolver),
            Box::new(RestoringAcl(restored.clone())),
            PathBuf::from("/policy"),
        );
        let reservation = store
            .begin_personal_registration("C:\\vaults\\personal.hc", personal_caller(), 44, 100)
            .unwrap();
        store
            .record_personal_broker_completion(&reservation, "C:\\vaults\\personal.hc", 101)
            .unwrap();

        assert_eq!(
            store.complete_personal_registration(&reservation, 102),
            Err(VaultError::ContainerIdentity)
        );
        assert!(restored.load(Ordering::SeqCst));
        assert_eq!(
            store
                .personal_for_owner("C:\\vaults\\personal.hc", "S-1-5-21-owner")
                .unwrap(),
            None
        );
    }

    #[test]
    fn personal_creation_rejects_second_client_mismatch_and_replay() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let store = personal_store(
            files.clone(),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let reservation = store
            .begin_personal_registration("C:\\vaults\\personal.hc", personal_caller(), 41, 100)
            .unwrap();
        assert!(store
            .begin_personal_registration(
                "C:\\vaults\\personal.hc",
                PersonalCreationCaller {
                    owner_sid: "S-1-5-21-other",
                    session_id: 8,
                    client_pid: 2_002,
                    authentication_id: (77, -88),
                },
                99,
                101,
            )
            .is_err());
        assert!(store
            .begin_personal_registration("C:\\vaults\\other.hc", personal_caller(), 41, 101,)
            .is_err());

        files.lock().unwrap().insert(
            PathBuf::from("C:\\vaults\\personal.hc"),
            b"created vault".to_vec(),
        );
        let mut wrong_operation = reservation.clone();
        wrong_operation.operation_id = 99;
        assert!(store
            .record_personal_broker_completion(&wrong_operation, "C:\\vaults\\personal.hc", 102,)
            .is_err());
        let mut wrong_process = reservation.clone();
        wrong_process.client_pid = 2_002;
        assert!(store
            .record_personal_broker_completion(&wrong_process, "C:\\vaults\\personal.hc", 102,)
            .is_err());
        let mut wrong_logon = reservation.clone();
        wrong_logon.authentication_id = (77, -88);
        assert!(store
            .record_personal_broker_completion(&wrong_logon, "C:\\vaults\\personal.hc", 102,)
            .is_err());
        store
            .record_personal_broker_completion(&reservation, "C:\\vaults\\personal.hc", 102)
            .unwrap();
        assert!(store
            .record_personal_broker_completion(&reservation, "C:\\vaults\\personal.hc", 102)
            .is_err());
        store
            .complete_personal_registration(&reservation, 103)
            .unwrap();
        assert!(store
            .complete_personal_registration(&reservation, 104)
            .is_err());
    }

    #[test]
    fn personal_creation_timeout_invalidates_the_old_reservation() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let store = personal_store(
            files,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let expired = store
            .begin_personal_registration("C:\\vaults\\personal.hc", personal_caller(), 41, 100)
            .unwrap();
        let replacement = store
            .begin_personal_registration(
                "C:\\vaults\\personal.hc",
                personal_caller(),
                42,
                100 + PERSONAL_CREATION_TTL_SECS + 1,
            )
            .unwrap();
        store.cancel_personal_registration(&expired);
        let mut wrong_nonce = replacement.clone();
        wrong_nonce.reservation_nonce[0] ^= 1;
        store.cancel_personal_registration(&wrong_nonce);
        assert!(store
            .begin_personal_registration(
                "C:\\vaults\\personal.hc",
                personal_caller(),
                43,
                100 + PERSONAL_CREATION_TTL_SECS + 2,
            )
            .is_err());
    }
    #[test]
    fn stale_write_retains_last_valid_policy() {
        let s = store(Arc::new(Mutex::new(HashMap::new())));
        s.apply(policy(1, 0), 7).unwrap();
        assert_eq!(s.apply(policy(1, 0), 8), Err(VaultError::VersionConflict));
        assert_eq!(s.policy().unwrap().version, 1);
    }
    #[test]
    fn only_explicit_principals_control_eligibility_and_are_launch_ready() {
        let s = store(Arc::new(Mutex::new(HashMap::new())));
        s.apply(policy(1, 0), 7).unwrap();
        let r = s.authorize_mount(
            "shared",
            &[format!(
                "S-1-test-{}",
                managed_group_name("shared", VaultAccess::Write)
            )],
        );
        assert!(!r.allowed);
        assert!(!r.launch_ready);
        assert_eq!(r.denial_reason, Some(VaultMountDenial::NotAuthorized));
        let already_logged_on_partner = s.authorize_mount("shared", &["S-1-test-Partner".into()]);
        assert!(
            already_logged_on_partner.allowed,
            "an explicit user grant must not require a fresh Windows logon"
        );
        assert_eq!(already_logged_on_partner.mode, Some(VaultAccess::Write));
        assert!(
            !s.authorize_mount("shared", &["S-1-test-Other".into()])
                .allowed
        );
    }

    #[test]
    fn mounted_root_acl_includes_direct_users_without_waiting_for_relogon() {
        let s = store(Arc::new(Mutex::new(HashMap::new())));
        s.apply(policy(1, 0), 7).unwrap();
        let (plan, ..) = s.mount_plan("shared").expect("current shared mount plan");

        assert!(
            plan.grants.iter().any(|grant| {
                grant.sid == "S-1-test-Partner" && grant.access == VaultAccess::Write
            }),
            "the mounted root must include the current direct user SID"
        );
    }

    #[test]
    fn stale_generated_writer_group_cannot_restore_removed_or_downgraded_user_access() {
        for access in [None, Some(VaultAccess::Read)] {
            let files = Arc::new(Mutex::new(HashMap::new()));
            let installed = store(files.clone());
            installed.apply(policy(1, 0), 7).unwrap();
            let mut updated = policy(2, 1);
            updated.entries[0]
                .grants
                .retain(|grant| grant.principal_name != "Partner");
            updated.entries[0]
                .grants
                .push(wincmd_shared::vault_access::VaultGrantInput {
                    principal_name: "CurrentWriter".into(),
                    access: VaultAccess::Write,
                });
            if let Some(access) = access {
                updated.entries[0]
                    .grants
                    .push(wincmd_shared::vault_access::VaultGrantInput {
                        principal_name: "Partner".into(),
                        access,
                    });
            }
            installed.apply(updated, 8).unwrap();
            let generated_writer = format!(
                "S-1-test-{}",
                managed_group_name("shared", VaultAccess::Write)
            );
            let stale_token = vec!["S-1-test-Partner".into(), generated_writer.clone()];
            let restarted = store(files);
            restarted.load_at_startup();
            for current in [&installed, &restarted] {
                let authorization = current.authorize_mount("shared", &stale_token);
                assert_eq!(authorization.allowed, access.is_some());
                assert_eq!(authorization.mode, access);
                assert_eq!(
                    current
                        .authorize_mount("shared", &["S-1-test-Admin".into()])
                        .mode,
                    Some(VaultAccess::Write)
                );
                let (plan, ..) = current.mount_plan("shared").unwrap();
                assert!(!plan
                    .grants
                    .iter()
                    .any(|grant| grant.sid == generated_writer));
                assert_eq!(
                    plan.grants
                        .iter()
                        .find(|grant| grant.sid == "S-1-test-Partner")
                        .map(|grant| grant.access),
                    access
                );
                let state = current.state.lock().unwrap();
                let backing_grants = &state.active.as_ref().unwrap().resolved[0].grants;
                assert!(!backing_grants
                    .iter()
                    .any(|grant| grant.sid == generated_writer));
                assert_eq!(
                    backing_grants
                        .iter()
                        .find(|grant| grant.sid == "S-1-test-Partner")
                        .map(|grant| grant.access),
                    access
                );
            }
        }
    }

    #[test]
    fn explicit_group_keeps_authorization_and_mounted_root_access() {
        struct GroupResolver;
        impl PrincipalResolver for GroupResolver {
            fn resolve_sid(&self, name: &str) -> Result<String, VaultError> {
                Resolver.resolve_sid(name)
            }
            fn resolve_principal(&self, name: &str) -> Result<ResolvedPrincipal, VaultError> {
                Ok(ResolvedPrincipal {
                    sid: self.resolve_sid(name)?,
                    kind: if name == "Editors" {
                        PrincipalKind::Group
                    } else {
                        PrincipalKind::User
                    },
                })
            }
        }
        let installed = VaultAccessStore::open(
            Box::new(Fs(Arc::new(Mutex::new(HashMap::new())))),
            Box::new(GroupResolver),
            Box::new(Acl),
            PathBuf::from("/policy"),
        );
        let mut selected = policy(1, 0);
        selected.entries[0]
            .grants
            .push(wincmd_shared::vault_access::VaultGrantInput {
                principal_name: "Editors".into(),
                access: VaultAccess::Write,
            });
        installed.apply(selected, 7).unwrap();
        assert_eq!(
            installed
                .authorize_mount("shared", &["S-1-test-Editors".into()])
                .mode,
            Some(VaultAccess::Write)
        );
        let (plan, ..) = installed.mount_plan("shared").unwrap();
        assert!(plan
            .grants
            .iter()
            .any(|grant| grant.sid == "S-1-test-Editors" && grant.access == VaultAccess::Write));
    }

    #[cfg(windows)]
    #[test]
    fn unmanaged_mount_guard_pins_files_and_respects_requested_write_access() {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::Security::{TOKEN_DUPLICATE, TOKEN_QUERY};
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        let directory = std::env::temp_dir().join(format!(
            "wincmd-mount-guard-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir(&directory).unwrap();
        let container = directory.join("container.ec");
        let keyfile = directory.join("keyfile");
        std::fs::write(&container, b"fixture").unwrap();
        std::fs::write(&keyfile, b"fixture key").unwrap();
        let mut token = std::ptr::null_mut();
        assert_ne!(
            unsafe {
                OpenProcessToken(
                    GetCurrentProcess(),
                    TOKEN_DUPLICATE | TOKEN_QUERY,
                    &mut token,
                )
            },
            0
        );
        let record = PersonalVaultRecord {
            container_path: container.to_string_lossy().into_owned(),
            container_identity: WindowsVaultFs.stable_file_identity(&container).unwrap(),
            owner_sid: "S-1-test-caller".into(),
            scope: VaultPresentation::Machine,
            created_by_session: 1,
            syncthing_opt_in: None,
        };
        let mut request: wincmd_shared::vault_access::PersonalVaultMountRequest = serde_json::from_value(serde_json::json!({
            "container_path":record.container_path, "password":"fixture", "volume_kind":"standard", "volume_role":"outer", "keyfiles":[keyfile.to_string_lossy()], "read_only":false
        })).unwrap();
        let guard = hold_unmanaged_mount_files(&record, &request, token).unwrap();
        let renamed = directory.with_extension("renamed");
        assert!(std::fs::rename(&directory, &renamed).is_err());
        assert!(std::fs::remove_file(&container).is_err());
        assert!(std::fs::remove_file(&keyfile).is_err());
        drop(guard);
        let mut wrong_identity = record.clone();
        wrong_identity.container_identity = "wrong".into();
        assert!(hold_unmanaged_mount_files(&wrong_identity, &request, token).is_err());
        assert!(hold_unmanaged_mount_files(&record, &request, std::ptr::null_mut()).is_err());
        let original_permissions = std::fs::metadata(&container).unwrap().permissions();
        let mut read_only_permissions = original_permissions.clone();
        read_only_permissions.set_readonly(true);
        std::fs::set_permissions(&container, read_only_permissions).unwrap();
        assert!(hold_unmanaged_mount_files(&record, &request, token).is_err());
        request.read_only = true;
        let guard = hold_unmanaged_mount_files(&record, &request, token).unwrap();
        drop(guard);
        std::fs::remove_file(&keyfile).unwrap();
        assert!(hold_unmanaged_mount_files(&record, &request, token).is_err());
        std::fs::set_permissions(&container, original_permissions).unwrap();
        std::fs::remove_file(container).unwrap();
        std::fs::remove_dir(directory).unwrap();
        unsafe {
            CloseHandle(token);
        }
    }

    #[test]
    fn manual_existing_container_without_an_extension_is_persisted_and_reloads() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let s = store(files.clone());
        let mut manual = policy(1, 0);
        manual.entries[0].container_path = "D:\\Vault\\sales".into();

        assert_eq!(
            s.apply(manual, 7).unwrap().validation_state,
            VaultValidationState::Current
        );
        assert_eq!(
            s.policy().unwrap().entries[0].container_path,
            "D:\\Vault\\sales",
            "existing containers are identified by safe file identity, not filename extension"
        );

        let restarted = store(files);
        restarted.load_at_startup();
        assert_eq!(
            restarted.status().validation_state,
            VaultValidationState::Current
        );
        assert_eq!(
            restarted.policy().unwrap().entries[0].container_path,
            "D:\\Vault\\sales"
        );
    }

    #[test]
    fn ordinary_picker_ignores_another_accounts_legacy_owner_for_the_same_file() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let store = store(files.clone());
        let path = r"D:\Vault\portable-container";
        let SelectedContainerMountRoute::Unmanaged { mut record } = store
            .selected_container_mount_route(path, "S-1-test-Original", 3)
            .unwrap()
        else {
            panic!("fixture must be unmanaged")
        };
        record.scope = VaultPresentation::PerUser;
        store
            .state
            .lock()
            .unwrap()
            .personal
            .insert(personal_key(path), record.clone());
        let saved_files = files.lock().unwrap().clone();

        let SelectedContainerMountRoute::Unmanaged { record: selected } = store
            .selected_container_mount_route(path, "S-1-test-Current", 7)
            .unwrap()
        else {
            panic!("legacy ownership must not create a Fleet policy")
        };
        assert_eq!(selected.container_identity, record.container_identity);
        assert_eq!(selected.container_path, record.container_path);
        assert_eq!(selected.owner_sid, "S-1-test-Current");
        assert_eq!(selected.created_by_session, 7);
        assert_eq!(selected.scope, VaultPresentation::Machine);
        assert_eq!(
            store.state.lock().unwrap().personal[&personal_key(path)],
            record
        );
        assert_eq!(*files.lock().unwrap(), saved_files);
        assert!(store.policy().is_none());
    }

    #[test]
    fn ordinary_picker_uses_policy_only_for_the_current_matching_container() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let store = store(files);
        let path = "D:\\Vault\\sales";

        let unmanaged = store
            .selected_container_mount_route(path, "S-1-test-Alex", 7)
            .unwrap();
        assert!(matches!(
            unmanaged,
            SelectedContainerMountRoute::Unmanaged { ref record }
                if record.owner_sid == "S-1-test-Alex" && record.container_path == path
                    && record.scope == VaultPresentation::Machine
        ));

        // Historical personal ownership must not turn an ordinary selected
        // file into an access-policy object. The active Vault policy is the
        // only source that may do that.
        let stale = PersonalVaultRecord {
            container_path: path.into(),
            container_identity: "old-file".into(),
            owner_sid: "S-1-test-Other".into(),
            scope: VaultPresentation::PerUser,
            created_by_session: 3,
            syncthing_opt_in: None,
        };
        store
            .state
            .lock()
            .unwrap()
            .personal
            .insert(personal_key(path), stale);
        assert!(matches!(
            store
                .selected_container_mount_route(path, "S-1-test-Alex", 7)
                .unwrap(),
            SelectedContainerMountRoute::Unmanaged { .. }
        ));

        let mut managed_policy = policy(1, 0);
        managed_policy.entries[0].container_path = path.into();
        store.apply(managed_policy, 7).unwrap();
        assert_eq!(
            store
                .selected_container_mount_route(path, "S-1-test-Alex", 7)
                .unwrap(),
            SelectedContainerMountRoute::Managed {
                entry_id: "shared".into()
            }
        );
    }

    #[test]
    fn password_change_refuses_another_owners_or_a_replaced_registered_container() {
        let store = store(Arc::new(Mutex::new(HashMap::new())));
        let path = r"D:\Vault\notes.hc";
        let unregistered = store
            .password_change_target(path, "S-1-test-Alex", 7)
            .unwrap();
        assert_eq!(unregistered.entry_id, None);
        let mut record = PersonalVaultRecord {
            container_path: path.into(),
            container_identity: unregistered.container_identity.clone(),
            owner_sid: "S-1-test-Other".into(),
            scope: VaultPresentation::PerUser,
            created_by_session: 3,
            syncthing_opt_in: None,
        };
        store.insert_personal_record_for_test(record.clone());
        assert!(matches!(
            store.password_change_target(path, "S-1-test-Alex", 7),
            Err(VaultError::Forbidden)
        ));
        record.owner_sid = "S-1-test-Alex".into();
        store.insert_personal_record_for_test(record.clone());
        assert_eq!(
            store.password_change_target(path, "S-1-test-Alex", 7).unwrap(),
            unregistered
        );
        record.container_identity = "replaced-file".into();
        store.insert_personal_record_for_test(record);
        assert!(matches!(
            store.password_change_target(path, "S-1-test-Alex", 7),
            Err(VaultError::ContainerIdentity)
        ));
    }

    #[test]
    fn password_change_names_the_policy_entry_and_whether_the_caller_owns_it() {
        let store = store(Arc::new(Mutex::new(HashMap::new())));
        let path = "D:\\Vault\\sales";
        let mut managed_policy = policy(1, 0);
        managed_policy.entries[0].container_path = path.into();
        store.apply(managed_policy, 7).unwrap();
        let target = store
            .password_change_target(path, "S-1-test-Alex", 7)
            .unwrap();
        assert_eq!(target.entry_id.as_deref(), Some("shared"));
        assert!(!target.caller_owns_entry, "a policy without a primary owner grants no ownership");
    }

    #[test]
    fn file_policy_never_captures_a_sibling_container_in_the_same_directory() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let vault_store = store(files.clone());
        let managed_path = r"D:\Vault\shared.hc";
        let sibling_path = r"D:\Vault\personal.hc";
        let mut managed_policy = policy(1, 0);
        managed_policy.entries[0].container_path = managed_path.into();
        vault_store.apply(managed_policy, 7).unwrap();

        assert_eq!(
            vault_store
                .selected_container_mount_route(managed_path, "S-1-test-Alex", 7)
                .unwrap(),
            SelectedContainerMountRoute::Managed {
                entry_id: "shared".into()
            },
            "only the file named by the policy is a managed Vault"
        );
        assert!(
            matches!(
                vault_store
                    .selected_container_mount_route(sibling_path, "S-1-test-Alex", 7)
                    .unwrap(),
                SelectedContainerMountRoute::Unmanaged { ref record }
                    if record.container_path == sibling_path
                        && record.owner_sid == "S-1-test-Alex"
            ),
            "a sibling file must remain available for ordinary Secure Storage use"
        );

        // The persisted policy must preserve that file-only boundary after a
        // service restart; it must not degrade into a parent-directory rule.
        let restarted = store(files);
        restarted.load_at_startup();
        assert_eq!(
            restarted.status().validation_state,
            VaultValidationState::Current
        );
        assert_eq!(
            restarted
                .selected_container_mount_route(managed_path, "S-1-test-Alex", 7)
                .unwrap(),
            SelectedContainerMountRoute::Managed {
                entry_id: "shared".into()
            }
        );
        assert!(matches!(
            restarted
                .selected_container_mount_route(sibling_path, "S-1-test-Alex", 7)
                .unwrap(),
            SelectedContainerMountRoute::Unmanaged { .. }
        ));
    }

    #[test]
    fn raw_veracrypt_partition_route_never_enters_file_policy_identity_checks() {
        // test_store's filesystem deliberately fails every stable-file identity
        // lookup. A native VeraCrypt partition must still classify successfully,
        // proving this route cannot regress into Fleet's file-container policy
        // or ACL verification path.
        let store = test_store();
        for (input, expected) in [
            (
                r"\Device\Harddisk1\Partition1",
                r"\Device\Harddisk1\Partition1",
            ),
            (
                r"\device/Harddisk12/partition3",
                r"\device\Harddisk12\partition3",
            ),
        ] {
            let route = store
                .selected_container_mount_route(input, "S-1-5-21-owner", 7)
                .expect("validated raw partition should be an unmanaged personal mount");
            match route {
                SelectedContainerMountRoute::Unmanaged { record } => {
                    assert_eq!(record.container_path, expected);
                    assert_eq!(record.owner_sid, "S-1-5-21-owner");
                    assert_eq!(record.scope, VaultPresentation::Machine);
                    assert_eq!(record.created_by_session, 7);
                    assert_eq!(
                        record.container_identity,
                        format!("raw-device:{}", expected.to_ascii_lowercase())
                    );
                }
                SelectedContainerMountRoute::Managed { .. } => {
                    panic!("raw VeraCrypt partitions must never be Fleet file-policy mounts");
                }
            }
        }
    }

    #[test]
    fn duplicate_existing_container_identity_is_rejected_before_acl_changes() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let mut duplicate = policy(1, 0);
        let mut alias = duplicate.entries[0].clone();
        alias.id = "same-file-alias".into();
        alias.container_path = "D:\\Alias\\sales".into();
        duplicate.entries[0].container_path = "D:\\Vault\\sales".into();
        duplicate.entries.push(alias);

        // The test seam intentionally gives different spellings distinct
        // identities, so make both spellings prove the same backing file.
        struct SameIdentityFs(Arc<Mutex<HashMap<PathBuf, Vec<u8>>>>);
        impl VaultFs for SameIdentityFs {
            fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
                self.0
                    .lock()
                    .unwrap()
                    .get(path)
                    .cloned()
                    .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
            }
            fn atomic_write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
                self.0.lock().unwrap().insert(path.into(), bytes.into());
                Ok(())
            }
            fn stable_file_identity(&self, _: &Path) -> Result<String, VaultError> {
                Ok("same-volume:same-file".into())
            }
            fn normalize_personal_creation_path(&self, path: &Path) -> Result<PathBuf, VaultError> {
                lexical_normalize_creation_path(path)
            }
            fn personal_creation_target_exists(&self, _: &Path) -> Result<bool, VaultError> {
                Ok(false)
            }
            fn validate_dedicated_parent(&self, _: &Path, _: &Path) -> Result<(), VaultError> {
                Ok(())
            }
        }
        let aliases = VaultAccessStore::open(
            Box::new(SameIdentityFs(files)),
            Box::new(Resolver),
            Box::new(Acl),
            PathBuf::from("/policy"),
        );
        assert_eq!(aliases.apply(duplicate, 7), Err(VaultError::Validation));
        assert!(aliases.policy().is_none());
    }

    #[test]
    fn removing_one_entry_revokes_its_acl_and_managed_group_membership() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let groups = Groups::default();
        let memberships = Arc::clone(&groups.0);
        let acl = TrackingDecommissionAcl::default();
        let revoked = Arc::clone(&acl.0);
        let s = VaultAccessStore::open_with_groups(
            Box::new(Fs(files)),
            Box::new(Resolver),
            Box::new(acl),
            Box::new(groups),
            PathBuf::from("/policy"),
        );
        let mut original = policy(1, 0);
        let mut removable = original.entries[0].clone();
        removable.id = "retired".into();
        removable.container_path = "D:\\Vaults\\retired\\sales".into();
        removable.mount.preferred_letter = Some("W".into());
        original.entries.push(removable);
        s.apply(original, 7).unwrap();

        let retained = policy(2, 1);
        s.apply(retained, 8).unwrap();

        assert_eq!(
            revoked.lock().unwrap().as_slice(),
            &[PathBuf::from("D:\\Vaults\\retired\\sales")]
        );
        assert!(
            !memberships
                .lock()
                .unwrap()
                .contains_key(&managed_group_name("retired", VaultAccess::Write)),
            "removing a policy entry must delete its service-owned Windows group"
        );
        assert_eq!(s.policy().unwrap().entries.len(), 1);
        assert!(matches!(
            s.selected_container_mount_route("D:\\Vaults\\retired\\sales", "S-1-test-Alex", 7)
                .unwrap(),
            SelectedContainerMountRoute::Unmanaged { .. }
        ));
        assert!(
            !s.authorize_mount("retired", &["S-1-test-Alex".into()])
                .allowed,
            "a removed entry must not keep routing its container through policy-managed mounting"
        );
    }

    #[test]
    fn editing_an_entry_to_a_new_container_revokes_only_the_old_container() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let groups = Groups::default();
        let memberships = Arc::clone(&groups.0);
        let acl = TrackingDecommissionAcl::default();
        let revoked = Arc::clone(&acl.0);
        let s = VaultAccessStore::open_with_groups(
            Box::new(Fs(files)),
            Box::new(Resolver),
            Box::new(acl),
            Box::new(groups),
            PathBuf::from("/policy"),
        );
        s.apply(policy(1, 0), 7).unwrap();
        let mut edited = policy(2, 1);
        edited.entries[0].container_path = "D:\\Vaults\\moved\\sales".into();
        s.apply(edited, 8).unwrap();

        assert_eq!(
            revoked.lock().unwrap().as_slice(),
            &[PathBuf::from("C:\\vaults\\shared.hc")]
        );
        assert_eq!(
            s.policy().unwrap().entries[0].container_path,
            "D:\\Vaults\\moved\\sales"
        );
        assert!(
            memberships
                .lock()
                .unwrap()
                .get(&managed_group_name("shared", VaultAccess::Write))
                .is_some_and(|members| !members.is_empty()),
            "the edited entry keeps its deterministic group membership for the replacement container"
        );
    }

    #[test]
    fn editing_to_an_alias_of_the_same_file_does_not_revoke_its_new_acl() {
        struct AliasFs(Arc<Mutex<HashMap<PathBuf, Vec<u8>>>>);
        impl VaultFs for AliasFs {
            fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
                self.0
                    .lock()
                    .unwrap()
                    .get(path)
                    .cloned()
                    .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
            }
            fn atomic_write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
                self.0.lock().unwrap().insert(path.into(), bytes.into());
                Ok(())
            }
            fn stable_file_identity(&self, _: &Path) -> Result<String, VaultError> {
                Ok("volume:1:file:shared".into())
            }
            fn normalize_personal_creation_path(&self, path: &Path) -> Result<PathBuf, VaultError> {
                lexical_normalize_creation_path(path)
            }
            fn personal_creation_target_exists(&self, _: &Path) -> Result<bool, VaultError> {
                Ok(false)
            }
            fn validate_dedicated_parent(&self, _: &Path, _: &Path) -> Result<(), VaultError> {
                Ok(())
            }
        }

        let files = Arc::new(Mutex::new(HashMap::new()));
        let acl = TrackingDecommissionAcl::default();
        let revoked = Arc::clone(&acl.0);
        let store = VaultAccessStore::open_with_groups(
            Box::new(AliasFs(files)),
            Box::new(Resolver),
            Box::new(acl),
            Box::new(Groups::default()),
            PathBuf::from("/policy"),
        );
        store.apply(policy(1, 0), 7).unwrap();
        let mut moved_spelling = policy(2, 1);
        moved_spelling.entries[0].container_path = "D:\\Aliases\\shared-link.hc".into();
        store.apply(moved_spelling, 8).unwrap();

        assert!(
            revoked.lock().unwrap().is_empty(),
            "an alias of the same stable file must keep its newly applied policy ACL"
        );
    }
    #[test]
    fn validates_machine_group_shape_and_allows_mixed_policy_entries_in_one_parent() {
        let mut p = policy(1, 0);
        p.entries[0].grants.remove(1);
        assert_eq!(validate_policy(&p), Err(VaultError::Validation));
        let mut p = policy(1, 0);
        let mut second = p.entries[0].clone();
        second.id = "private".into();
        second.container_path = "C:\\vaults\\private.hc".into();
        second.mount.presentation = VaultPresentation::PerUser;
        second.mount.preferred_letter = Some("W".into());
        second.grants.truncate(1);
        p.entries.push(second);
        assert_eq!(validate_policy(&p), Ok(()));
        let s = store(Arc::new(Mutex::new(HashMap::new())));
        let resolved = s.resolve_and_plan(&policy(1, 0)).unwrap();
        assert_eq!(
            resolved[0]
                .1
                .managed_groups
                .iter()
                .filter(|g| g.group == managed_group_name("shared", VaultAccess::Write))
                .count(),
            1
        );
        assert_eq!(
            resolved[0]
                .1
                .managed_groups
                .iter()
                .find(|g| g.group == managed_group_name("shared", VaultAccess::Write))
                .unwrap()
                .access,
            VaultAccess::Write
        );
    }

    #[test]
    fn auto_pick_skips_saved_fleet_reservations() {
        let reserved = HashSet::from(["Z".to_owned(), "Y".to_owned()]);
        assert_eq!(
            first_unreserved_letter(&reserved, &HashSet::from(["X".to_owned()])),
            Some("W".to_owned())
        );
        assert_eq!(
            first_unreserved_letter(&HashSet::new(), &HashSet::new()),
            Some("Z".to_owned())
        );
        let all = (b'D'..=b'Z')
            .map(|letter| (letter as char).to_string())
            .collect();
        assert_eq!(first_unreserved_letter(&all, &HashSet::new()), None);
    }

    #[test]
    fn saved_letter_is_reserved_after_restart_but_not_against_its_own_container() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let first = store(Arc::clone(&files));
        first.apply(policy(1, 0), 7).unwrap();
        let identity = first.mount_plan("shared").unwrap().3;
        assert!(first.reserved_letter_conflicts_with_container("V", "different-container"));
        assert!(first.reserved_letter_conflicts_with_container("v:", "different-container"));
        assert!(!first.reserved_letter_conflicts_with_container("V", &identity));
        assert!(!first.reserved_letter_conflicts_with_container("W", "different-container"));
        drop(first);
        let restarted = store(files);
        restarted.load_at_startup();
        assert!(restarted.reserved_letter_conflicts_with_container("V", "different-container"));
        assert!(!restarted.reserved_letter_conflicts_with_container("V", &identity));
    }

    #[test]
    fn reservation_report_keeps_another_accounts_name_admin_only() {
        let store = store(Arc::new(Mutex::new(HashMap::new())));
        store.apply(policy(1, 0), 7).unwrap();
        let owner = "S-1-5-21-1-2-3-1001";
        let other = "S-1-5-21-1-2-3-1002";
        {
            let mut state = store.state.lock().unwrap();
            let entry = &mut state.active.as_mut().unwrap().policy.entries[0];
            entry.primary_owner_sid = Some(owner.to_string());
        }
        assert_eq!(store.reservation_assignments(other, false)["V"], (false, None));
        assert_eq!(
            store.reservation_assignments(other, true)["V"],
            (false, Some("Admin".into()))
        );
        assert_eq!(store.reservation_assignments(owner, false)["V"], (true, None));
    }

    #[test]
    fn different_owners_cannot_reserve_the_same_letter_for_private_or_shared_vaults() {
        for presentation in [VaultPresentation::PerUser, VaultPresentation::Machine] {
            let mut requested = policy(1, 0);
            requested.entries[0].primary_owner_sid = Some("S-1-5-21-1-2-3-1001".into());
            let mut second = requested.entries[0].clone();
            second.id = "other-vault".into();
            second.container_path = "C:\\vaults\\other.hc".into();
            second.primary_owner_sid = Some("S-1-5-21-1-2-3-1002".into());
            second.owner_account = "OtherAdmin".into();
            second.grants[0].principal_name = "OtherAdmin".into();
            second.mount.presentation = presentation;
            second.mount.preferred_letter = Some("v".into());
            if presentation == VaultPresentation::PerUser {
                second.grants.truncate(1);
            }
            requested.entries.push(second);
            assert_eq!(validate_policy(&requested), Err(VaultError::Validation));
            requested.entries[1].mount.preferred_letter = Some("W".into());
            assert_eq!(validate_policy(&requested), Ok(()));
        }
    }

    #[test]
    fn access_pattern_cannot_claim_write_while_native_grants_are_read_only() {
        use wincmd_shared::vault_access::VaultAccessPattern;
        let mut requested = policy(1, 0);
        requested.entries[0].access_pattern = Some(VaultAccessPattern::SharedWrite);
        assert_eq!(validate_policy(&requested), Ok(()));
        requested.entries[0].grants[1].access = VaultAccess::Read;
        assert_eq!(validate_policy(&requested), Err(VaultError::Validation));
        requested.entries[0].access_pattern = Some(VaultAccessPattern::SharedRead);
        assert_eq!(validate_policy(&requested), Ok(()));
    }

    #[test]
    fn applies_two_distinct_file_containers_from_the_same_parent_directory() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let store = store(files);
        let mut shared_parent_policy = policy(1, 0);
        let mut second = shared_parent_policy.entries[0].clone();
        second.id = "finance".into();
        second.label = "Finance".into();
        second.container_path = "C:\\vaults\\finance.hc".into();
        second.mount.preferred_letter = Some("W".into());
        shared_parent_policy.entries.push(second);

        assert_eq!(validate_policy(&shared_parent_policy), Ok(()));
        assert_eq!(
            store
                .apply(shared_parent_policy, 7)
                .unwrap()
                .validation_state,
            VaultValidationState::Current
        );
        assert_eq!(store.policy().unwrap().entries.len(), 2);
    }

    #[test]
    fn accepts_a_shared_dual_container_policy() {
        let mut shared_dual = policy(1, 0);
        shared_dual.entries[0].container_kind =
            wincmd_shared::vault_access::VaultContainerKind::Dual;
        assert_eq!(validate_policy(&shared_dual), Ok(()));
    }

    #[test]
    fn later_acl_failure_restores_every_snapshot_and_keeps_policy_inactive() {
        struct FailingAcl {
            applies: Arc<AtomicUsize>,
            restored: Arc<AtomicBool>,
        }
        impl AclApplier for FailingAcl {
            fn apply_and_verify(&self, _: &VaultAclPlan) -> Result<(), VaultError> {
                if self.applies.fetch_add(1, Ordering::SeqCst) == 0 {
                    Ok(())
                } else {
                    Err(VaultError::AclApply)
                }
            }
            fn snapshot(&self, plan: &VaultAclPlan) -> Result<Vec<AclSnapshot>, VaultError> {
                Ok(vec![AclSnapshot {
                    path: plan.container.clone(),
                    descriptor: vec![],
                    dacl_protected: false,
                }])
            }
            fn restore(&self, snapshots: &[AclSnapshot]) -> Result<(), VaultError> {
                assert_eq!(snapshots.len(), 2);
                self.restored.store(true, Ordering::SeqCst);
                Ok(())
            }
        }

        let mut requested = policy(1, 0);
        let mut private = requested.entries[0].clone();
        private.id = "private".into();
        private.container_path = "C:\\private-vault\\private.hc".into();
        private.mount.presentation = VaultPresentation::PerUser;
        private.mount.preferred_letter = Some("W".into());
        private.grants.truncate(1);
        requested.entries.push(private);

        let applies = Arc::new(AtomicUsize::new(0));
        let restored = Arc::new(AtomicBool::new(false));
        let store = VaultAccessStore::open(
            Box::new(Fs(Arc::new(Mutex::new(HashMap::new())))),
            Box::new(Resolver),
            Box::new(FailingAcl {
                applies: Arc::clone(&applies),
                restored: Arc::clone(&restored),
            }),
            PathBuf::from("/policy"),
        );

        assert_eq!(store.apply(requested, 7), Err(VaultError::AclApply));
        assert!(restored.load(Ordering::SeqCst));
        assert!(store.policy().is_none());
        assert_eq!(
            store.status().validation_state,
            VaultValidationState::Degraded
        );
    }

    #[test]
    fn startup_rejects_a_protected_but_wrong_acl() {
        struct WrongProtectedAcl;
        impl AclApplier for WrongProtectedAcl {
            fn apply_and_verify(&self, _: &VaultAclPlan) -> Result<(), VaultError> {
                Ok(())
            }
            fn snapshot(&self, plan: &VaultAclPlan) -> Result<Vec<AclSnapshot>, VaultError> {
                Ok(vec![AclSnapshot {
                    path: plan.container.clone(),
                    descriptor: vec![],
                    dacl_protected: true,
                }])
            }
            fn restore(&self, _: &[AclSnapshot]) -> Result<(), VaultError> {
                Ok(())
            }
            // Models an inherited/extra ACE or wrong access mask despite the
            // protected control bit: startup must reject it.
            fn verify_exact(&self, _: &VaultAclPlan) -> Result<(), VaultError> {
                Err(VaultError::AclReadback)
            }
        }
        let files = Arc::new(Mutex::new(HashMap::new()));
        let installed = VaultAccessStore::open(
            Box::new(Fs(files.clone())),
            Box::new(Resolver),
            Box::new(Acl),
            PathBuf::from("/policy"),
        );
        installed.apply(policy(1, 0), 7).unwrap();
        let restarted = VaultAccessStore::open(
            Box::new(Fs(files)),
            Box::new(Resolver),
            Box::new(WrongProtectedAcl),
            PathBuf::from("/policy"),
        );
        restarted.load_at_startup();
        assert_eq!(
            restarted.status().validation_state,
            VaultValidationState::Degraded
        );
    }

    #[test]
    fn startup_migrates_legacy_policy_and_keeps_explicit_user_access() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let installed = store(files.clone());
        installed.apply(policy(1, 0), 7).unwrap();
        let path = PathBuf::from("/policy").join(POLICY_FILE);
        {
            let mut locked = files.lock().unwrap();
            let mut value: serde_json::Value =
                serde_json::from_slice(locked.get(&path).unwrap()).unwrap();
            for entry in value["resolved"].as_array_mut().unwrap() {
                entry
                    .as_object_mut()
                    .unwrap()
                    .remove("authorization_grants");
            }
            locked.insert(path.clone(), serde_json::to_vec(&value).unwrap());
        }

        let restarted = store(files.clone());
        restarted.load_at_startup();
        assert_eq!(
            restarted.status().validation_state,
            VaultValidationState::Current
        );
        assert!(
            restarted
                .authorize_mount("shared", &["S-1-test-Partner".into()])
                .allowed
        );
        let migrated: serde_json::Value =
            serde_json::from_slice(files.lock().unwrap().get(&path).unwrap()).unwrap();
        assert!(migrated["resolved"][0]["authorization_grants"].is_array());
    }

    #[test]
    fn startup_removes_only_known_legacy_generated_authorization_grants() {
        for unexpected_grant in [false, true] {
            let files = Arc::new(Mutex::new(HashMap::new()));
            let installed = store(files.clone());
            installed.apply(policy(1, 0), 7).unwrap();
            let path = PathBuf::from("/policy").join(POLICY_FILE);
            let generated_writer = format!(
                "S-1-test-{}",
                managed_group_name("shared", VaultAccess::Write)
            );
            let legacy_bytes = {
                let mut locked = files.lock().unwrap();
                let mut legacy: PersistedPolicy =
                    serde_json::from_slice(locked.get(&path).unwrap()).unwrap();
                legacy.resolved[0]
                    .authorization_grants
                    .push(ResolvedGrantRecord {
                        sid: generated_writer.clone(),
                        access: VaultAccess::Write,
                    });
                if unexpected_grant {
                    legacy.resolved[0]
                        .authorization_grants
                        .push(ResolvedGrantRecord {
                            sid: "S-1-test-Unselected".into(),
                            access: VaultAccess::Write,
                        });
                }
                let bytes = serde_json::to_vec(&legacy).unwrap();
                locked.insert(path.clone(), bytes.clone());
                bytes
            };
            let restarted = store(files.clone());
            restarted.load_at_startup();
            assert!(
                !restarted
                    .authorize_mount("shared", std::slice::from_ref(&generated_writer))
                    .allowed
            );
            if unexpected_grant {
                assert_eq!(
                    restarted.status().validation_state,
                    VaultValidationState::Degraded
                );
                assert_eq!(files.lock().unwrap().get(&path).unwrap(), &legacy_bytes);
                continue;
            }
            assert_eq!(
                restarted.status().validation_state,
                VaultValidationState::Current
            );
            assert_eq!(
                restarted
                    .authorize_mount("shared", &["S-1-test-Partner".into()])
                    .mode,
                Some(VaultAccess::Write)
            );
            let migrated: PersistedPolicy =
                serde_json::from_slice(files.lock().unwrap().get(&path).unwrap()).unwrap();
            assert!(!migrated.resolved[0]
                .grants
                .iter()
                .any(|grant| grant.sid == generated_writer));
            assert!(!migrated.resolved[0]
                .authorization_grants
                .iter()
                .any(|grant| grant.sid == generated_writer));
            let (plan, ..) = restarted.mount_plan("shared").unwrap();
            assert!(!plan
                .grants
                .iter()
                .any(|grant| grant.sid == generated_writer));
        }
    }

    #[test]
    fn legacy_backing_group_acl_requires_explicit_policy_save() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let installed = store(files.clone());
        installed.apply(policy(1, 0), 7).unwrap();
        let path = PathBuf::from("/policy").join(POLICY_FILE);
        let generated_writer = format!(
            "S-1-test-{}",
            managed_group_name("shared", VaultAccess::Write)
        );
        let legacy_bytes = {
            let mut locked = files.lock().unwrap();
            let mut legacy: PersistedPolicy =
                serde_json::from_slice(locked.get(&path).unwrap()).unwrap();
            legacy.resolved[0].grants = vec![ResolvedGrantRecord {
                sid: generated_writer.clone(),
                access: VaultAccess::Write,
            }];
            legacy.resolved[0]
                .authorization_grants
                .push(ResolvedGrantRecord {
                    sid: generated_writer.clone(),
                    access: VaultAccess::Write,
                });
            let bytes = serde_json::to_vec(&legacy).unwrap();
            locked.insert(path.clone(), bytes.clone());
            bytes
        };
        let acl = RecordingAcl::default();
        let applied = acl.grants.clone();
        let restarted = VaultAccessStore::open(
            Box::new(Fs(files.clone())),
            Box::new(Resolver),
            Box::new(acl),
            PathBuf::from("/policy"),
        );
        restarted.load_at_startup();
        assert_eq!(
            restarted.status().validation_state,
            VaultValidationState::Degraded
        );
        assert!(
            !restarted
                .authorize_mount(
                    "shared",
                    &["S-1-test-Partner".into(), generated_writer.clone()]
                )
                .allowed
        );
        assert!(applied.lock().unwrap().is_empty());
        assert_eq!(files.lock().unwrap().get(&path).unwrap(), &legacy_bytes);
        restarted.apply(policy(2, 1), 8).unwrap();
        assert_eq!(
            restarted.status().validation_state,
            VaultValidationState::Current
        );
        let actual = applied.lock().unwrap();
        assert_eq!(actual.len(), 1);
        assert!(actual[0].iter().all(|grant| grant.sid != generated_writer));
        for user in ["S-1-test-Admin", "S-1-test-Partner"] {
            assert!(actual[0]
                .iter()
                .any(|grant| grant.sid == user && grant.access == VaultAccess::Write));
        }
        let reloaded = store(files);
        reloaded.load_at_startup();
        assert_eq!(
            reloaded.status().validation_state,
            VaultValidationState::Current
        );
    }

    #[test]
    fn first_apply_creates_exact_groups_and_restart_detects_membership_drift() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let groups = Groups::default();
        let membership = Arc::clone(&groups.0);
        let store = store_with_groups(files.clone(), groups);
        store.apply(policy(1, 0), 7).unwrap();
        let write = managed_group_name("shared", VaultAccess::Write);
        assert_eq!(
            membership.lock().unwrap().get(&write).unwrap(),
            &vec!["S-1-test-Admin".to_string(), "S-1-test-Partner".to_string()]
        );
        // Re-applying a successive policy produces the same deterministic
        // membership, not a new/nested group.
        store.apply(policy(2, 1), 8).unwrap();
        assert_eq!(membership.lock().unwrap().len(), 1);
        membership.lock().unwrap().get_mut(&write).unwrap().clear();
        let restarted = store_with_groups(files, Groups(membership));
        restarted.load_at_startup();
        assert_eq!(
            restarted.status().validation_state,
            VaultValidationState::Degraded
        );
    }

    #[test]
    fn acl_failure_rolls_back_new_managed_group() {
        struct Fails;
        impl AclApplier for Fails {
            fn apply_and_verify(&self, _: &VaultAclPlan) -> Result<(), VaultError> {
                Err(VaultError::AclApply)
            }
            fn snapshot(&self, plan: &VaultAclPlan) -> Result<Vec<AclSnapshot>, VaultError> {
                Ok(vec![AclSnapshot {
                    path: plan.container.clone(),
                    descriptor: vec![],
                    dacl_protected: true,
                }])
            }
            fn restore(&self, _: &[AclSnapshot]) -> Result<(), VaultError> {
                Ok(())
            }
        }
        let files = Arc::new(Mutex::new(HashMap::new()));
        let groups = Groups::default();
        let membership = Arc::clone(&groups.0);
        let store = VaultAccessStore::open_with_groups(
            Box::new(Fs(files)),
            Box::new(Resolver),
            Box::new(Fails),
            Box::new(groups),
            PathBuf::from("/policy"),
        );
        assert_eq!(store.apply(policy(1, 0), 7), Err(VaultError::AclApply));
        assert!(membership.lock().unwrap().is_empty());
    }

    // ── Task A: PrincipalResolution carries the rejected principal name ───

    #[test]
    fn principal_resolution_error_names_the_rejected_grant_not_just_the_owner() {
        struct RejectingResolver;
        impl PrincipalResolver for RejectingResolver {
            fn resolve_sid(&self, name: &str) -> Result<String, VaultError> {
                if name == "Partner" {
                    Err(VaultError::PrincipalResolution(name.to_string()))
                } else {
                    Ok(format!("S-1-test-{name}"))
                }
            }
        }
        let s = VaultAccessStore::open(
            Box::new(Fs(Arc::new(Mutex::new(HashMap::new())))),
            Box::new(RejectingResolver),
            Box::new(Acl),
            PathBuf::from("/policy"),
        );
        assert_eq!(
            s.apply(policy(1, 0), 7),
            Err(VaultError::PrincipalResolution("Partner".to_string()))
        );
    }

    // ── Task B: svc.vault.reconcile_access_groups ──────────────────────────

    use wincmd_shared::vault_access::{VaultAccessGroupInput, VaultAccessGroupState};

    fn access_directory() -> VaultAccessDirectory {
        VaultAccessDirectory {
            schema_version: VAULT_ACCESS_DIRECTORY_SCHEMA_VERSION,
            users: vec![wincmd_shared::vault_access::VaultAccessDirectoryUser {
                sid: "S-1-5-21-101".into(),
                username: "Alex".into(),
                display_name: Some("Alex Example".into()),
            }],
            groups: vec![wincmd_shared::vault_access::VaultAccessDirectoryGroup {
                id: "sales".into(),
                name: "Sales".into(),
                local_group: "WC_Sales".into(),
                member_sids: vec!["S-1-5-21-101".into()],
            }],
        }
    }

    #[test]
    fn access_directory_is_durable_across_service_restart() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let groups = Groups::default();
        let membership = Arc::clone(&groups.0);
        let installed = store_with_groups(files.clone(), groups);
        let expected = access_directory();

        let (saved, results) = installed.save_access_directory(expected.clone()).unwrap();
        assert_eq!(saved, expected);
        assert_eq!(results[0].state, VaultAccessGroupState::Created);
        assert_eq!(
            membership.lock().unwrap().get("WC_Sales"),
            Some(&vec!["S-1-5-21-101".to_string()])
        );

        let restarted = store_with_groups(files, Groups(membership));
        restarted.load_at_startup();
        assert_eq!(restarted.access_directory().unwrap(), expected);
    }

    #[test]
    fn group_creator_is_authenticated_sid_and_persists_after_restart() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let groups = Groups::default();
        let membership = Arc::clone(&groups.0);
        let store = store_with_groups(files.clone(), groups);
        let mut requested = access_directory();
        requested.groups[0].member_sids.clear();
        let (saved, _) = store
            .save_access_directory_for_caller(requested, "S-1-5-21-202", || Ok(()))
            .unwrap();
        assert_eq!(saved.groups[0].member_sids, ["S-1-5-21-202"]);
        assert_eq!(membership.lock().unwrap()["WC_Sales"], ["S-1-5-21-202"]);
        let restarted = store_with_groups(files, Groups(membership));
        restarted.load_at_startup();
        assert_eq!(restarted.access_directory().unwrap(), saved);
    }

    #[test]
    fn outsider_admin_cannot_join_edit_delete_or_reidentify_an_existing_group() {
        let groups = Groups::default();
        let membership = Arc::clone(&groups.0);
        let store = store_with_groups(Arc::new(Mutex::new(HashMap::new())), groups);
        let original = access_directory();
        store.save_access_directory(original.clone()).unwrap();
        for attempt in 0..4 {
            let mut requested = original.clone();
            match attempt {
                0 => requested.groups[0].member_sids.push("S-1-5-21-202".into()),
                1 => requested.groups[0].name = "Changed".into(),
                2 => requested.groups.clear(),
                _ => requested.groups[0].id = "new-id".into(),
            }
            requested
                .users
                .push(wincmd_shared::vault_access::VaultAccessDirectoryUser {
                    sid: "S-1-5-21-202".into(),
                    username: "Other".into(),
                    display_name: None,
                });
            assert_eq!(
                store.save_access_directory_for_caller(requested, "S-1-5-21-202", || Ok(())),
                Err(VaultError::Forbidden)
            );
            assert_eq!(store.access_directory().unwrap(), original);
            assert_eq!(membership.lock().unwrap()["WC_Sales"], ["S-1-5-21-101"]);
        }
    }

    #[test]
    fn saving_unchanged_outsider_group_never_adds_creator_or_repairs_its_membership() {
        let groups = Groups::default();
        let membership = Arc::clone(&groups.0);
        let store = store_with_groups(Arc::new(Mutex::new(HashMap::new())), groups);
        let original = access_directory();
        store.save_access_directory(original.clone()).unwrap();
        membership.lock().unwrap().insert("WC_Sales".into(), vec![]);
        let (saved, results) = store
            .save_access_directory_for_caller(original.clone(), "S-1-5-21-202", || Ok(()))
            .unwrap();
        assert_eq!(saved, original);
        assert!(results.is_empty());
        assert!(membership.lock().unwrap()["WC_Sales"].is_empty());
    }

    #[test]
    fn new_group_cannot_take_over_an_existing_windows_group() {
        let groups = Groups::default();
        let membership = Arc::clone(&groups.0);
        membership
            .lock()
            .unwrap()
            .insert("WC_Sales".into(), vec!["S-1-5-21-999".into()]);
        let store = store_with_groups(Arc::new(Mutex::new(HashMap::new())), groups);
        assert_eq!(
            store.save_access_directory_for_caller(access_directory(), "S-1-5-21-101", || Ok(())),
            Err(VaultError::GroupNameConflict)
        );
        assert!(store.access_directory().unwrap().groups.is_empty());
        assert_eq!(membership.lock().unwrap()["WC_Sales"], ["S-1-5-21-999"]);
    }

    #[test]
    fn mounted_group_save_leaves_directory_and_windows_membership_unchanged() {
        let groups = Groups::default();
        let membership = Arc::clone(&groups.0);
        let store = store_with_groups(Arc::new(Mutex::new(HashMap::new())), groups);
        assert_eq!(
            store.save_access_directory_for_caller(access_directory(), "S-1-5-21-101", || Err(
                VaultError::Mounted
            )),
            Err(VaultError::Mounted)
        );
        assert!(store.access_directory().unwrap().groups.is_empty());
        assert!(membership.lock().unwrap().is_empty());
    }

    #[test]
    fn creator_not_inserted_twice_and_existing_member_can_edit_unmounted_group() {
        let store = store_with_groups(Arc::new(Mutex::new(HashMap::new())), Groups::default());
        let (mut saved, _) = store
            .save_access_directory_for_caller(access_directory(), "s-1-5-21-101", || Ok(()))
            .unwrap();
        assert_eq!(saved.groups[0].member_sids.len(), 1);
        saved.groups[0].name = "Renamed label".into();
        let (updated, _) = store
            .save_access_directory_for_caller(saved.clone(), "S-1-5-21-101", || Ok(()))
            .unwrap();
        assert_eq!(updated, saved);
    }

    #[test]
    fn assigned_group_cannot_be_deleted_or_renamed_to_strip_vault_scope() {
        let store = store_with_groups(Arc::new(Mutex::new(HashMap::new())), Groups::default());
        let directory = access_directory();
        store.save_access_directory(directory.clone()).unwrap();
        let mut requested = policy(1, 0);
        requested.entries[0]
            .grants
            .push(wincmd_shared::vault_access::VaultGrantInput {
                principal_name: "WC_Sales".into(),
                access: VaultAccess::Write,
            });
        store.apply(requested, 7).unwrap();
        for remove in [true, false] {
            let mut next = directory.clone();
            if remove {
                next.groups.clear();
            } else {
                next.groups[0].local_group = "WC_Renamed".into();
            }
            assert_eq!(
                store.save_access_directory_for_caller(next, "S-1-5-21-101", || Ok(())),
                Err(VaultError::GroupInUse)
            );
            assert_eq!(store.access_directory().unwrap(), directory);
        }
    }

    #[test]
    fn group_creation_requires_independent_membership_readback() {
        struct UnverifiedGroups(Groups);
        impl LocalGroupReconciler for UnverifiedGroups {
            fn reconcile_exact_members(&self, _: &str, _: &[String]) -> Result<(), VaultError> {
                Ok(())
            }
            fn snapshot(
                &self,
                plans: &[GroupMembershipPlan],
            ) -> Result<Vec<GroupMembershipSnapshot>, VaultError> {
                self.0.snapshot(plans)
            }
            fn delete_service_owned_group(&self, name: &str) -> Result<(), VaultError> {
                self.0.delete_service_owned_group(name)
            }
            fn restore(&self, snapshots: &[GroupMembershipSnapshot]) -> Result<(), VaultError> {
                self.0.restore(snapshots)
            }
        }
        let store = VaultAccessStore::open_with_groups(
            Box::new(Fs(Arc::new(Mutex::new(HashMap::new())))),
            Box::new(Resolver),
            Box::new(Acl),
            Box::new(UnverifiedGroups(Groups::default())),
            PathBuf::from("/policy"),
        );
        assert!(matches!(
            store.save_access_directory_for_caller(access_directory(), "S-1-5-21-101", || Ok(())),
            Err(VaultError::PrincipalResolution(_))
        ));
        assert!(store.access_directory().unwrap().groups.is_empty());
    }

    #[test]
    fn new_or_renamed_group_cannot_capture_an_existing_vault_principal() {
        for (principal, group_name, rename) in [
            ("Admin", "ADMIN", false),
            ("DOMAIN\\WC_Sales", "WC_Sales", false),
            ("DOMAIN\\Partner", "Partner", true),
        ] {
            let store = store_with_groups(Arc::new(Mutex::new(HashMap::new())), Groups::default());
            let mut directory = access_directory();
            if rename {
                store.save_access_directory(directory.clone()).unwrap();
            }
            let mut requested = policy(1, 0);
            if principal != "Admin" {
                requested.entries[0].grants[1].principal_name = principal.into();
            }
            store.apply(requested, 7).unwrap();
            let original = store.access_directory().unwrap();
            directory.groups[0].local_group = group_name.into();
            assert_eq!(
                store.save_access_directory_for_caller(directory, "S-1-5-21-101", || Ok(())),
                Err(VaultError::GroupInUse)
            );
            assert_eq!(store.access_directory().unwrap(), original);
        }
    }

    #[test]
    fn group_created_after_early_check_is_not_adopted_or_modified() {
        let groups = Groups::default();
        let membership = Arc::clone(&groups.0);
        let store = store_with_groups(Arc::new(Mutex::new(HashMap::new())), groups);
        let result =
            store.save_access_directory_for_caller(access_directory(), "S-1-5-21-101", || {
                membership
                    .lock()
                    .unwrap()
                    .insert("WC_Sales".into(), vec!["S-1-5-21-999".into()]);
                Ok(())
            });
        assert_eq!(result, Err(VaultError::GroupNameConflict));
        assert_eq!(membership.lock().unwrap()["WC_Sales"], ["S-1-5-21-999"]);
        assert!(store.access_directory().unwrap().groups.is_empty());
    }

    #[test]
    fn access_directory_rejects_unknown_member_or_reserved_group_name() {
        let store = store_with_groups(Arc::new(Mutex::new(HashMap::new())), Groups::default());
        let mut unknown_member = access_directory();
        unknown_member.groups[0].member_sids = vec!["S-1-5-21-missing".into()];
        assert_eq!(
            store.save_access_directory(unknown_member),
            Err(VaultError::Validation)
        );

        let mut reserved_name = access_directory();
        reserved_name.groups[0].local_group = "WC-Vault-conflict-W".into();
        assert_eq!(
            store.save_access_directory(reserved_name),
            Err(VaultError::Validation)
        );
    }

    #[test]
    fn fleet_group_policy_expands_current_members_and_drops_removed_member_on_refresh() {
        let files = Arc::new(Mutex::new(HashMap::new()));
        let store = store_with_groups(Arc::clone(&files), Groups::default());
        let alex = "S-1-5-21-101".to_string();
        let removed = "S-1-5-21-202".to_string();

        let mut directory = access_directory();
        directory
            .users
            .push(wincmd_shared::vault_access::VaultAccessDirectoryUser {
                sid: removed.clone(),
                username: "Bailey".into(),
                display_name: Some("Bailey Example".into()),
            });
        directory.groups[0].member_sids.push(removed.clone());
        store.save_access_directory(directory.clone()).unwrap();

        let mut requested = policy(1, 0);
        requested.entries[0].grants = vec![
            wincmd_shared::vault_access::VaultGrantInput {
                principal_name: "Admin".into(),
                access: VaultAccess::Write,
            },
            wincmd_shared::vault_access::VaultGrantInput {
                principal_name: "WC_Sales".into(),
                access: VaultAccess::Read,
            },
        ];
        store.apply(requested, 7).unwrap();

        assert!(
            !store
                .authorize_mount("shared", &["S-1-test-Admin".into()])
                .allowed,
            "the primary owner cannot bypass the assigned Fleet group"
        );
        assert_eq!(
            store
                .fleet_group_access(&store.policy().unwrap().entries[0], "S-1-test-Admin")
                .unwrap(),
            Some(false)
        );
        assert_eq!(
            store
                .fleet_group_access(&store.policy().unwrap().entries[0], &alex)
                .unwrap(),
            Some(true)
        );

        // Existing releases persisted an independent owner grant; read-back
        // must enforce current scope without requiring an owner to re-save.
        store
            .state
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .resolved[0]
            .authorization_grants
            .push(ResolvedGrantRecord {
                sid: "S-1-test-Admin".into(),
                access: VaultAccess::Write,
            });
        // Model the durable legacy record described above, not unexplained
        // drift between a healthy service cache and its protected disk state.
        let legacy =
            serde_json::to_vec(store.state.lock().unwrap().active.as_ref().unwrap()).unwrap();
        files
            .lock()
            .unwrap()
            .insert(PathBuf::from("/policy").join(POLICY_FILE), legacy);
        assert!(
            !store
                .authorize_mount("shared", &["S-1-test-Admin".into()])
                .allowed
        );

        let (before, ..) = store.mount_plan("shared").unwrap();
        assert!(
            before
                .grants
                .iter()
                .all(|grant| grant.sid != "S-1-test-Admin"),
            "the mounted-root ACL must not reintroduce the outsider owner"
        );
        assert!(before.grants.iter().any(|grant| grant.sid == alex));
        assert!(before.grants.iter().any(|grant| grant.sid == removed));
        assert!(
            !before
                .grants
                .iter()
                .any(|grant| grant.sid == "S-1-test-WC_Sales"),
            "the access-directory group SID must never survive in the mounted-root ACL"
        );
        assert!(
            store
                .authorize_mount("shared", std::slice::from_ref(&removed))
                .allowed
        );

        directory.groups[0].member_sids = vec![alex.clone()];
        store.save_access_directory(directory).unwrap();
        store
            .refresh_active_policy_for_access_directory_change(8)
            .unwrap();

        let (after, ..) = store.mount_plan("shared").unwrap();
        assert!(after.grants.iter().any(|grant| grant.sid == alex));
        assert!(
            !after.grants.iter().any(|grant| grant.sid == removed),
            "a removed member SID must be absent from the refreshed mounted-root ACL"
        );
        assert!(store.authorize_mount("shared", &[alex]).allowed);
        assert!(
            !store.authorize_mount("shared", &[removed]).allowed,
            "a removed member must be denied immediately after policy refresh"
        );
    }

    #[test]
    fn reconcile_access_groups_creates_then_reports_unchanged_then_updates_exactly() {
        let groups = Groups::default();
        let membership = Arc::clone(&groups.0);
        let s = store_with_groups(Arc::new(Mutex::new(HashMap::new())), groups);

        // First call: the group does not exist yet -> Created, and the
        // supplied members land sorted+deduped exactly as given.
        let created = s
            .reconcile_access_groups(&[VaultAccessGroupInput {
                local_group: "WC_Sales".into(),
                member_sids: vec![
                    "S-1-5-21-2".into(),
                    "S-1-5-21-1".into(),
                    "S-1-5-21-1".into(),
                ],
            }])
            .unwrap();
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].local_group, "WC_Sales");
        assert_eq!(created[0].state, VaultAccessGroupState::Created);
        assert_eq!(created[0].error, None);
        assert_eq!(
            membership.lock().unwrap().get("WC_Sales").unwrap(),
            &vec!["S-1-5-21-1".to_string(), "S-1-5-21-2".to_string()]
        );

        // Same members again -> Unchanged, exact membership untouched.
        let unchanged = s
            .reconcile_access_groups(&[VaultAccessGroupInput {
                local_group: "WC_Sales".into(),
                member_sids: vec!["S-1-5-21-1".into(), "S-1-5-21-2".into()],
            }])
            .unwrap();
        assert_eq!(unchanged[0].state, VaultAccessGroupState::Unchanged);

        // A different member set -> Updated, and membership becomes EXACTLY
        // the new set (the old member is gone, not merely appended to).
        let updated = s
            .reconcile_access_groups(&[VaultAccessGroupInput {
                local_group: "WC_Sales".into(),
                member_sids: vec!["S-1-5-21-3".into()],
            }])
            .unwrap();
        assert_eq!(updated[0].state, VaultAccessGroupState::Updated);
        assert_eq!(
            membership.lock().unwrap().get("WC_Sales").unwrap(),
            &vec!["S-1-5-21-3".to_string()]
        );
    }

    #[test]
    fn group_reconciliation_calls_the_mount_boundary_only_for_real_changes() {
        let groups = Groups::default();
        let s = store_with_groups(Arc::new(Mutex::new(HashMap::new())), groups);
        let request = VaultAccessGroupInput {
            local_group: "WC_Sales".into(),
            member_sids: vec!["S-1-5-21-1".into()],
        };

        let changes = std::cell::Cell::new(0usize);
        let created = s
            .reconcile_access_groups_before_change(std::slice::from_ref(&request), || {
                changes.set(changes.get() + 1);
                Ok(())
            })
            .unwrap();
        assert_eq!(created[0].state, VaultAccessGroupState::Created);
        assert_eq!(changes.get(), 1);

        // Saving the exact same directory/group must not disrupt a mounted
        // Vault merely because the administrator pressed Save again.
        let unchanged = s
            .reconcile_access_groups_before_change(std::slice::from_ref(&request), || {
                changes.set(changes.get() + 1);
                Ok(())
            })
            .unwrap();
        assert_eq!(unchanged[0].state, VaultAccessGroupState::Unchanged);
        assert_eq!(changes.get(), 1);

        let updated = VaultAccessGroupInput {
            local_group: "WC_Sales".into(),
            member_sids: vec!["S-1-5-21-2".into()],
        };
        let result = s
            .reconcile_access_groups_before_change(&[updated], || {
                changes.set(changes.get() + 1);
                Ok(())
            })
            .unwrap();
        assert_eq!(result[0].state, VaultAccessGroupState::Updated);
        assert_eq!(changes.get(), 2);
    }

    /// Regression: reconciling an existing group must not be treated as a
    /// failure. `NetLocalGroupAdd` returns ERROR_ALIAS_EXISTS (not
    /// NERR_GroupExists) for a local group that is already there, and
    /// rejecting it made every save after the first one silently leave
    /// Windows group membership unchanged. Found only by running against
    /// real Windows — the fake reconciler these tests use cannot reach it.
    #[test]
    fn an_already_existing_local_group_counts_as_created_ok() {
        assert!(local_group_add_status_is_ok(0), "fresh create must succeed");
        assert!(
            local_group_add_status_is_ok(ERROR_ALIAS_EXISTS),
            "an existing local group must be accepted, not reported as failed",
        );
        assert!(
            local_group_add_status_is_ok(NERR_GROUP_EXISTS),
            "the global-group 'already exists' code must stay accepted too",
        );
        assert!(!local_group_add_status_is_ok(5), "access denied must fail");
    }

    #[test]
    fn reconcile_access_groups_rejects_reserved_prefix_and_shape_violations() {
        let s = store_with_groups(Arc::new(Mutex::new(HashMap::new())), Groups::default());
        let results = s
            .reconcile_access_groups(&[
                // Collides with the service-owned WC-Vault-* namespace.
                VaultAccessGroupInput {
                    local_group: "WC-Vault-deadbeef-W".into(),
                    member_sids: vec![],
                },
                // Same collision check must be case-insensitive.
                VaultAccessGroupInput {
                    local_group: "wc-vault-deadbeef-w".into(),
                    member_sids: vec![],
                },
                VaultAccessGroupInput {
                    local_group: "".into(),
                    member_sids: vec![],
                },
                VaultAccessGroupInput {
                    local_group: "x".repeat(MAX_GROUP_NAME_LEN + 1),
                    member_sids: vec![],
                },
            ])
            .unwrap();
        assert!(results
            .iter()
            .all(|r| r.state == VaultAccessGroupState::Failed && r.error.is_some()));
    }

    #[test]
    fn reconcile_access_groups_reports_per_group_failure_without_aborting_batch() {
        struct FailsForOneGroup {
            fail_for: String,
        }
        impl LocalGroupReconciler for FailsForOneGroup {
            fn reconcile_exact_members(&self, group: &str, _: &[String]) -> Result<(), VaultError> {
                if group == self.fail_for {
                    Err(VaultError::PrincipalResolution(group.to_string()))
                } else {
                    Ok(())
                }
            }
            fn snapshot(
                &self,
                plans: &[GroupMembershipPlan],
            ) -> Result<Vec<GroupMembershipSnapshot>, VaultError> {
                Ok(plans
                    .iter()
                    .map(|plan| GroupMembershipSnapshot {
                        group: plan.group.clone(),
                        members: vec![],
                        existed: false,
                    })
                    .collect())
            }
            fn delete_service_owned_group(&self, group: &str) -> Result<(), VaultError> {
                if group == self.fail_for {
                    Err(VaultError::PrincipalResolution(group.to_string()))
                } else {
                    Ok(())
                }
            }
            fn restore(&self, _: &[GroupMembershipSnapshot]) -> Result<(), VaultError> {
                Ok(())
            }
        }
        let s = VaultAccessStore::open_with_groups(
            Box::new(Fs(Arc::new(Mutex::new(HashMap::new())))),
            Box::new(Resolver),
            Box::new(Acl),
            Box::new(FailsForOneGroup {
                fail_for: "WC_Bad".into(),
            }),
            PathBuf::from("/policy"),
        );
        let results = s
            .reconcile_access_groups(&[
                VaultAccessGroupInput {
                    local_group: "WC_Sales".into(),
                    member_sids: vec!["S-1-5-21-1".into()],
                },
                VaultAccessGroupInput {
                    local_group: "WC_Bad".into(),
                    member_sids: vec!["S-1-5-21-2".into()],
                },
                VaultAccessGroupInput {
                    local_group: "WC_Support".into(),
                    member_sids: vec!["S-1-5-21-3".into()],
                },
            ])
            .unwrap();
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].state, VaultAccessGroupState::Created);
        assert_eq!(results[0].error, None);
        assert_eq!(results[1].state, VaultAccessGroupState::Failed);
        assert!(results[1].error.is_some());
        // The batch continues past the failing group.
        assert_eq!(results[2].state, VaultAccessGroupState::Created);
        assert_eq!(results[2].error, None);
    }

    #[test]
    fn reconcile_access_groups_rejects_an_oversized_batch() {
        let s = store_with_groups(Arc::new(Mutex::new(HashMap::new())), Groups::default());
        let groups: Vec<_> = (0..=MAX_RECONCILE_GROUPS)
            .map(|i| VaultAccessGroupInput {
                local_group: format!("WC_Group{i}"),
                member_sids: vec![],
            })
            .collect();
        assert_eq!(
            s.reconcile_access_groups(&groups),
            Err(VaultError::Validation)
        );
    }

    #[test]
    fn reconcile_access_groups_never_deletes_or_renames_a_pre_existing_group() {
        // Seed a group as if an admin had already created it out-of-band,
        // then reconcile it with a shrunk member set. The group must still
        // be present afterward (create-if-absent + exact-membership only,
        // never delete/rename).
        let groups = Groups::default();
        groups
            .0
            .lock()
            .unwrap()
            .insert("WC_Existing".to_string(), vec!["S-1-5-21-9".to_string()]);
        let membership = Arc::clone(&groups.0);
        let s = store_with_groups(Arc::new(Mutex::new(HashMap::new())), groups);
        let results = s
            .reconcile_access_groups(&[VaultAccessGroupInput {
                local_group: "WC_Existing".into(),
                member_sids: vec![],
            }])
            .unwrap();
        assert_eq!(results[0].state, VaultAccessGroupState::Updated);
        let locked = membership.lock().unwrap();
        assert!(
            locked.contains_key("WC_Existing"),
            "group must not be deleted"
        );
        assert_eq!(locked.get("WC_Existing").unwrap(), &Vec::<String>::new());
    }

    #[test]
    fn syncthing_lifecycle_requires_explicit_owner_consent() {
        assert!(!syncthing_lifecycle_allowed(None));
        assert!(!syncthing_lifecycle_allowed(Some(false)));
        assert!(syncthing_lifecycle_allowed(Some(true)));
    }
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
pub fn test_store() -> std::sync::Arc<VaultAccessStore> {
    struct EmptyFs;
    impl VaultFs for EmptyFs {
        fn read(&self, _: &Path) -> std::io::Result<Vec<u8>> {
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        }
        fn atomic_write(&self, _: &Path, _: &[u8]) -> std::io::Result<()> {
            Ok(())
        }
        fn stable_file_identity(&self, _: &Path) -> Result<String, VaultError> {
            Err(VaultError::ContainerIdentity)
        }
        fn normalize_personal_creation_path(&self, path: &Path) -> Result<PathBuf, VaultError> {
            lexical_normalize_creation_path(path)
        }
        fn personal_creation_target_exists(&self, _: &Path) -> Result<bool, VaultError> {
            Ok(false)
        }
        fn validate_dedicated_parent(&self, _: &Path, _: &Path) -> Result<(), VaultError> {
            Err(VaultError::Validation)
        }
    }
    struct NoPrincipal;
    impl PrincipalResolver for NoPrincipal {
        fn resolve_sid(&self, name: &str) -> Result<String, VaultError> {
            Err(VaultError::PrincipalResolution(name.to_string()))
        }
    }
    struct NoAcl;
    impl AclApplier for NoAcl {
        fn apply_and_verify(&self, _: &VaultAclPlan) -> Result<(), VaultError> {
            Err(VaultError::AclApply)
        }
        fn snapshot(&self, _: &VaultAclPlan) -> Result<Vec<AclSnapshot>, VaultError> {
            Ok(vec![])
        }
        fn restore(&self, _: &[AclSnapshot]) -> Result<(), VaultError> {
            Ok(())
        }
    }
    std::sync::Arc::new(VaultAccessStore::open(
        Box::new(EmptyFs),
        Box::new(NoPrincipal),
        Box::new(NoAcl),
        PathBuf::from("/test-vault-policy"),
    ))
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
pub(crate) fn test_policy_store() -> VaultAccessStore {
    tests::store(std::sync::Arc::new(Mutex::new(HashMap::new())))
}

/// Like [`test_policy_store`], over record files the test can read and seed.
#[cfg(test)]
pub(crate) fn test_policy_store_over(files: std::sync::Arc<Mutex<HashMap<PathBuf, Vec<u8>>>>) -> VaultAccessStore {
    tests::store(files)
}

/// A store on the real Windows filesystem, keeping its records in `dir`.
#[cfg(all(test, windows))]
pub(crate) fn test_windows_fs_store(dir: PathBuf) -> VaultAccessStore {
    tests::windows_fs_store(dir)
}
