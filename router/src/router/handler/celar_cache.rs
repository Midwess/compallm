use super::{authorization::check_cedar, response_string::ResponseString};
use compallm_core::{
    authentication::LlmToken,
    facing_models::FacingModel,
    organization::{OrganizationMember, Role},
};
use hmac::{Hmac, KeyInit, Mac};
use rustix::{fs::OFlags, process::geteuid};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io,
    os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt},
    path::Path,
    sync::Arc,
};
use tokio::{sync::Semaphore, task::spawn_blocking};
use zerocopy::{FromBytes, Immutable, IntoBytes};

const CACHE_SLOTS: u64 = 4096;
const RECORD_BYTES: u64 = size_of::<CedarCacheResult>() as u64;

#[derive(Default, FromBytes, Immutable, IntoBytes)]
#[repr(C)]
struct CedarCacheResult {
    decision: u8,
    tag: [u8; 32],
}

impl CedarCacheResult {
    fn verify(&self, mut signer: Hmac<Sha256>) -> Option<bool> {
        let allowed = match self.decision {
            1 => true,
            2 => false,
            _ => return None,
        };
        signer.update(&[self.decision]);
        signer.verify_slice(&self.tag).ok()?;
        Some(allowed)
    }

    fn signed(allowed: bool, mut signer: Hmac<Sha256>) -> Self {
        let decision = if allowed { 1 } else { 2 };
        signer.update(&[decision]);
        Self {
            decision,
            tag: signer.finalize().into_bytes().into(),
        }
    }
}

fn model_use_key(
    token: &LlmToken,
    model: &FacingModel,
    member: &OrganizationMember,
) -> Option<[u8; 32]> {
    let revision = model.revision()?;
    let mut hash = Sha256::new();
    for id in [
        token.api_key_id(),
        member.organization_id,
        member.user_id,
        model.organization_id(),
        revision.resource_id.get(),
        revision.row_id.get(),
        revision.revision.get(),
    ] {
        hash.update(id.to_le_bytes());
    }
    hash.update([u8::from(model.configuration().enabled)]);
    hash_role(&mut hash, &member.role);
    let mut groups: Vec<_> = member.groups.iter().collect();
    groups.sort_unstable_by_key(|group| (group.organization_id, group.id));
    hash.update((groups.len() as u64).to_le_bytes());
    for group in groups {
        hash.update(group.organization_id.to_le_bytes());
        hash.update(group.id.to_le_bytes());
        let mut roles: Vec<_> = group.roles().iter().collect();
        roles.sort_unstable_by_key(|role| (role.organization_id, role.id));
        hash.update((roles.len() as u64).to_le_bytes());
        for role in roles {
            hash_role(&mut hash, role);
        }
    }
    Some(hash.finalize().into())
}

fn hash_role(hash: &mut Sha256, role: &Role) {
    hash.update(role.organization_id.to_le_bytes());
    hash.update(role.id.to_le_bytes());
    hash.update((role.cedar_source.len() as u64).to_le_bytes());
    hash.update(role.cedar_source.as_bytes());
}

pub(super) struct DecisionCache {
    file: File,
    signer: Hmac<Sha256>,
    permits: Arc<Semaphore>,
}

impl DecisionCache {
    pub(super) fn open(directory: &Path, key: &[u8; 32]) -> io::Result<Self> {
        DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(directory)?;
        let owner = geteuid().as_raw();
        let metadata = fs::symlink_metadata(directory)?;
        if !metadata.is_dir() || metadata.uid() != owner || metadata.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "cache directory must be private",
            ));
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
            .open(directory.join("model-use-v2.cache"))?;
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.uid() != owner
            || metadata.mode() & 0o077 != 0
            || metadata.nlink() != 1
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "cache file must be private",
            ));
        }
        let length = CACHE_SLOTS * RECORD_BYTES;
        if metadata.len() != length {
            file.set_len(length)?;
        }

        // A replacement binary cannot reuse an older build's decisions.
        #[cfg(target_os = "linux")]
        let executable = fs::metadata("/proc/self/exe")?;
        #[cfg(not(target_os = "linux"))]
        let executable = fs::metadata(std::env::current_exe()?)?;
        let mut signer = Hmac::<Sha256>::new_from_slice(key).map_err(io::Error::other)?;
        signer.update(b"compallm/router/model-use-cache/v2");
        for value in [executable.dev(), executable.ino(), executable.len()] {
            signer.update(&value.to_le_bytes());
        }
        for value in [
            executable.mtime(),
            executable.mtime_nsec(),
            executable.ctime(),
            executable.ctime_nsec(),
        ] {
            signer.update(&value.to_le_bytes());
        }
        Ok(Self {
            file,
            signer,
            permits: Arc::new(Semaphore::new(16)),
        })
    }

    pub(super) async fn check(
        self: &Arc<Self>,
        token: &LlmToken,
        model: FacingModel,
        member: OrganizationMember,
    ) -> Result<bool, ResponseString> {
        if let Some(key) = model_use_key(token, &model, &member)
            && let Ok(permit) = Arc::clone(&self.permits).try_acquire_owned()
        {
            let cache = Arc::clone(self);
            spawn_blocking(move || {
                let _permit = permit;
                cache.get_or_check(key, &model, &member)
            })
            .await
            .map_err(|_| ResponseString::ServiceUnavailable)?
        } else {
            check_cedar(&model, &member)
        }
    }

    fn get_or_check(
        &self,
        key: [u8; 32],
        model: &FacingModel,
        member: &OrganizationMember,
    ) -> Result<bool, ResponseString> {
        let slot = u64::from(u16::from_le_bytes([key[0], key[1]])) % CACHE_SLOTS;
        let offset = slot * RECORD_BYTES;
        let mut signer = self.signer.clone();
        signer.update(&key);
        let mut record = CedarCacheResult::default();
        if self
            .file
            .read_exact_at(record.as_mut_bytes(), offset)
            .is_ok()
            && let Some(allowed) = record.verify(signer.clone())
        {
            return Ok(allowed);
        }

        let allowed = check_cedar(model, member)?;
        let record = CedarCacheResult::signed(allowed, signer);
        let _ = self.file.write_all_at(record.as_bytes(), offset);
        Ok(allowed)
    }
}
