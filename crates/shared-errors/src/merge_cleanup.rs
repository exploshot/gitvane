macro_rules! cleanup_checks {
    ($($name:ident => $message:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum MergeCleanupCheck { $($name),+ }

        impl std::fmt::Display for MergeCleanupCheck {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(match self { $(Self::$name => $message),+ })
            }
        }
    };
}

cleanup_checks! {
    JsonDecode => "cleanup record JSON decoding",
    JsonEncode => "cleanup record JSON encoding",
    RecordOpen => "cleanup record open without following symlinks",
    RecordRead => "cleanup record read",
    Metadata => "cleanup path metadata read",
    DirectoryOpen => "cleanup directory open for synchronization",
    DirectorySync => "cleanup directory synchronization",
    DirectoryRead => "cleanup directory enumeration",
    FileRemoval => "cleanup file removal",
    DirectoryCreate => "cleanup staging root creation",
    DirectoryRemoval => "cleanup empty directory removal",
    CheckoutRestore => "cleanup checkout restore rename",
    RepositoryOpen => "restored checkout repository open",
    HeadRestore => "restored checkout branch attachment",
    BranchLookup => "cleanup branch reference lookup",
    Canonicalize => "cleanup path canonicalization",
    RecordPublish => "cleanup record atomic publication",
    RecordWrite => "cleanup temporary record write",
    RecordSync => "cleanup temporary record synchronization",
    TemporaryCreate => "cleanup temporary record creation",
    Replay => "pending cleanup replay",
    Registration => "cleanup checkout matches its worktree registration",
    Gitlink => "cleanup checkout gitlink matches its registered admin directory",
    RegistrationAbsent => "backup worktree registration was pruned",
    BranchIdentity => "cleanup branch matches its registered checkout HEAD",
    DetachProvenance => "detached HEAD transition names the recorded branch",
    Orphaned => "cleanup record names a checkout that is neither present nor registered",
    SnapshotUnmatched => "prune snapshot has unexpected contents; inspect and preserve the extra entries before retrying the worktree prune",
    SnapshotLocked => "saved worktree is locked; restore and inspect the saved admin directory before unlocking it and retrying the worktree prune",
    SnapshotMetadata => "saved admin entry is not recognized as disposable metadata; restore and inspect the named entry before retrying the worktree prune",
    SnapshotCheckout => "worktree directory still exists, so its saved registration is kept; if the worktree works, delete only this saved copy",
    SnapshotRegistration => "worktree admin registration still exists; inspect its lock and operation state, then prune the unused registration and retry the worktree prune",
    SnapshotHead => "saved HEAD could not be verified; restore the saved worktree and inspect its HEAD and reflog before retrying the worktree prune",
    SnapshotHeadUnreachable => "saved HEAD is unreachable from local and remote branches; restore the saved worktree and preserve its HEAD on a branch before retrying the worktree prune",
    SnapshotIndex => "saved index differs from HEAD or has conflicts; restore the saved worktree and commit or preserve its staged work before retrying the worktree prune",
    ScopeDiscovery => "pending cleanup ownership discovery",
    SnapshotRecording => "recorded checkout snapshot validation",
    SnapshotRemoval => "recorded backup snapshot removal",
    StagingRemoval => "identity-bound empty staging removal",
    Parent => "path has a parent directory",
    Name => "path has a filename",
    Utf8Name => "staging filename is UTF-8",
    Directory => "path is a directory without following symlinks",
    RegularFile => "record is a regular file",
    RecordBound => "record fits the maximum byte bound",
    Version => "record version matches the cleanup schema",
    Repository => "record belongs to this repository",
    Staging => "record staging path matches its owner",
    StagingPrefix => "staging filename has the cleanup prefix",
    StagingNonce => "staging filename has a valid cleanup nonce",
    StagingIdentity => "staging device and inode match the record",
    PointerJournalIdentity => "pointer and journal staging identities match; restore the matching pointer and journal from a trusted copy before retrying",
    ArchiveIdentity => "archive and journal device and inode match; move the conflicting .abandoned archive aside before retrying",
    Root => "staging directory belongs to the recorded root",
    SingleLink => "temporary record has exactly one hard link",
    BackupPath => "backup path matches the recorded backup",
    BackupName => "backup checkout is named recovery",
    BackupSeparate => "backup staging differs from checkout staging",
    BackupIdentityAbsent => "uncreated backup has no checkout identity",
    BackupSnapshotAbsent => "uncreated backup has no snapshot",
    BackupAbsent => "uncreated backup checkout is absent",
    BackupState => "backup identity and snapshot are recorded together",
    BackupPresent => "backup record is present",
    BackupIdentity => "backup checkout identity is recorded",
    BackupDirectoryIdentity => "backup staging identity is recorded",
    BackupDirectoryMatch => "backup staging device and inode match the record",
    BackupSnapshot => "backup snapshot is recorded",
    BackupSnapshotEntry => "backup entry path and type match the source snapshot",
    JournalPath => "journal path matches the recorded staging directory",
    CheckoutParent => "checkout belongs to the staging root parent",
    LocalBranch => "cleanup branch is a local branch reference",
    CheckoutIdentity => "checkout device and inode match the record",
    CheckoutAbsent => "restore destination is absent",
    CheckoutPresent => "checkout exists for its recorded branch",
    QuarantineParent => "quarantine belongs to the recorded staging directory",
    QuarantinePrefix => "quarantine filename has the staged deletion prefix",
    QuarantineIdentity => "quarantine staged identity matches the checkout",
    SnapshotPresent => "checkout snapshot is recorded",
    QuarantineStaged => "pending quarantine reconciles to the staged checkout",
    QuarantineRemoved => "recorded quarantine reconciles to removed",
    WrittenAfterVerification => "entry is unchanged since the checkout was verified; the checkout is kept, move the named entry away and prune the worktrees again",
    ForeignEntry => "cleanup staging holds only recorded entries; inspect the named entry and remove it manually, then rerun the cleanup",
    StagedAbsent => "quarantined checkout has no staged checkout sibling",
    SingleCheckout => "staged checkout and recovery are not both present",
    StagedTreeDepth => "staged tree entry stays within the maximum depth",
    RegistrationMissing => "cleanup checkout has no matching worktree registration",
    CheckIntentPath => "intent path matches staging name",
    CheckPointerPath => "pointer path matches staging name",
    CheckStagingRoot => "staging root matches repository identity",
    CheckOrphanJournal => "journal has a published pointer",
    JournallessStagingIdentity => "journal-less pointer staging device and inode match; move the foreign staging directory aside before retrying",
}

impl MergeCleanupCheck {
    pub(crate) fn is_retried_by_prune(self) -> bool {
        matches!(
            self,
            Self::SnapshotUnmatched
                | Self::SnapshotLocked
                | Self::SnapshotMetadata
                | Self::SnapshotRegistration
                | Self::SnapshotHead
                | Self::SnapshotHeadUnreachable
                | Self::SnapshotIndex
        )
    }
}
