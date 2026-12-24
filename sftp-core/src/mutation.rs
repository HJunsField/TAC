//! Explicit synthetic-only mutation preparation. Never enabled in default build.
use crate::{Error, RemotePath, SftpConnection, CommitPolicy};
use russh_sftp::protocol::FileAttributes;
use tokio_util::sync::CancellationToken;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MutationAction {
    Rename { target: RemotePath },
    RemoveFile,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MutationMetadata {
    pub size: u64,
    pub mtime: u32,
    pub permissions: u32,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub sha256: [u8; 32],
}
/// Exact review values to display without modification. No path is inferred.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MutationReview {
    pub action: MutationAction,
    pub source: RemotePath,
    pub metadata: MutationMetadata,
}
/// Non-cloneable, 60-second, same-connection review/confirmation token.
pub struct MutationPlan {
    review: MutationReview,
    connection: uuid::Uuid,
    created: Instant,
}
pub struct ConfirmedMutation(MutationPlan);
impl MutationPlan {
    pub fn review(&self) -> &MutationReview { &self.review }
    pub fn confirm(self, exact: &MutationReview) -> Result<ConfirmedMutation, Error> {
        if self.created.elapsed() > Duration::from_secs(60) || &self.review != exact {
            return Err(Error::ConfirmationRequired);
        }
        Ok(ConfirmedMutation(self))
    }
}
fn fixture_path(path: &RemotePath) -> Result<(), Error> {
    // Only generated fixture operation file names in one directory;
    // no actual generic server path or directory deletion.
    let s = path.protocol_string()?;
    let n = s.strip_prefix("/fixture/").ok_or(Error::MutationDisabled)?;
    if !n.starts_with("mutation-") || n.contains('/') || n.len() > 128 {
        return Err(Error::MutationDisabled);
    }
    Ok(())
}
fn cancelled(token: &CancellationToken) -> Result<(), Error> {
    if token.is_cancelled() { Err(Error::Cancelled) } else { Ok(()) }
}
fn signature(attrs: &FileAttributes) -> Result<(u64,u32,u32,Option<u32>,Option<u32>),Error>{
    if !attrs.is_regular() { return Err(Error::FileType); }
    Ok((attrs.size.ok_or(Error::Metadata)?,attrs.mtime.ok_or(Error::Metadata)?,
        attrs.permissions.ok_or(Error::Metadata)?,attrs.uid,attrs.gid))
}
impl SftpConnection {
    /// Explicitly enable this generated-fixture capability only. Default build and non-fixture connection are rejected.
    pub fn enable_fixture_mutations(&mut self) -> Result<(), Error> {
        self.check()?;
        if !self.fixture_eligible { return Err(Error::MutationDisabled); }
        self.fixture_mutations=true; Ok(())
    }
    fn require_fixture_mutation(&self) -> Result<(), Error> {
        self.check()?;
        if !self.fixture_mutations { return Err(Error::MutationDisabled); }
        Ok(())
    }
    async fn mutation_metadata(&mut self, path: &RemotePath, token: &CancellationToken) -> Result<MutationMetadata, Error> {
        self.check_directory(&path.parent().ok_or(Error::InvalidPath)?).await?;
        let before = signature(&self.lstat(path).await?)?;
        // Bound synthetic mutation review to small regular fixture files.
        if before.0 > 8 * 1024 * 1024 { return Err(Error::MutationDisabled); }
        let digest = self.remote_hash(path, before.0, token).await?;
        if signature(&self.lstat(path).await?)? != before { return Err(Error::SourceChanged); }
        Ok(MutationMetadata{size:before.0,mtime:before.1,permissions:before.2,uid:before.3,gid:before.4,sha256:digest})
    }
    /// Plan only. Does not mutate remote paths.
    pub async fn prepare_fixture_mutation(&mut self, source: RemotePath, action: MutationAction,
        commit: CommitPolicy, token: &CancellationToken) -> Result<MutationPlan, Error> {
        self.require_fixture_mutation()?;
        cancelled(token)?;
        fixture_path(&source)?;
        if let MutationAction::Rename{target} = &action {
            fixture_path(target)?;
            if commit != CommitPolicy::ExplicitV3NoReplace { return Err(Error::CommitUnsupported); }
            if target == &source || source.parent() != target.parent() { return Err(Error::InvalidPath); }
            if self.exists(target).await? { return Err(Error::Collision); }
        }
        let metadata = self.mutation_metadata(&source, token).await?;
        cancelled(token)?;
        Ok(MutationPlan{review:MutationReview{action,source,metadata},connection:self.mutation_id,created:Instant::now()})
    }
    /// Consume explicit confirmation once. Re-read source hash/metadata before
    /// commit and reject target collisions. Generic SFTP has no conditional
    /// remove/rename-by-hash, so this is ONLY a cooperative generated fixture.
    pub async fn commit_fixture_mutation(&mut self, plan: ConfirmedMutation, token: &CancellationToken) -> Result<(), Error> {
        self.require_fixture_mutation()?;
        let plan=plan.0;
        if plan.connection != self.mutation_id || plan.created.elapsed()>Duration::from_secs(60) {
            return Err(Error::ConfirmationRequired);
        }
        cancelled(token)?;
        let r=plan.review;
        fixture_path(&r.source)?;
        if self.mutation_metadata(&r.source,token).await? != r.metadata { return Err(Error::SourceChanged); }
        let result = match &r.action {
            MutationAction::Rename{target} => {
                fixture_path(target)?;
                if self.exists(target).await? { return Err(Error::Collision); }
                cancelled(token)?;
                self.op(self.raw.rename(r.source.protocol_string()?,target.protocol_string()?)).await
            }
            MutationAction::RemoveFile => {
                cancelled(token)?;
                self.op(self.raw.remove(r.source.protocol_string()?)).await
            }
        };
        // Once sent, do not cancel/retry; connection loss is unknown commit.
        match result {
            Ok(_) => Ok(()),
            Err(e) if e.uncertain() => { self.poison(); Err(Error::CommitUnknown) },
            Err(e) => Err(e),
        }
    }
}
