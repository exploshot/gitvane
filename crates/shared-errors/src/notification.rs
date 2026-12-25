#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, thiserror::Error,
)]
pub enum NotificationRejection {
    #[error("the system has no notification service for GitVane")]
    NoService,
    #[error("the system does not allow notifications from GitVane")]
    PermissionRefused,
    #[error("the notification points to no place GitVane knows")]
    TargetUnknown,
    #[error("the notification lock of this profile cannot be taken")]
    LockUnavailable,
}
