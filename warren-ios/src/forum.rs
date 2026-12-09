//! Community-forum wallet login (`POST /v1/forum/login`) and the
//! forum page's attach-logs upload (`POST /v1/forum/attach-logs`), iOS side.
//!
//! The wire bytes, deep-link validation, session URLs, the login to
//! warren-connect under authentication `/v2` and outcome mapping are
//! single-sourced in the shared [`warren_forum`] crate (host-tested there and
//! reused by Android). The network requests that consume them are iOS-gated
//! in `warren_forum_ffi`, which builds each request through
//! [`warren_forum::send_authenticated`] from the seed-derived identity.

// Consumed only by the iOS-gated network module (`warren_forum_ffi`), so the
// host test build would flag these re-exports as unused. The host/sid
// validators are not re-exported: the shared builders already validate
// internally and no iOS caller consumes them directly.
#[cfg(target_os = "ios")]
pub use warren_forum::{
    CodeKind, CodePlacement, FailReason, ForumAttachOutcome, ForumLoginOutcome,
    ForumNotificationsOutcome, ForumRequestError, SessionPreflight, SignedForumRequest,
    attach_envelope, attach_outcome_for_response, build_attach_cancel_url, build_attach_meta_url,
    build_attach_status_url, build_cancel_url, build_status_url, classify_code_probe,
    classify_status_preflight, clock_offset_secs, code_placement_envelope, connect_host, envelope,
    notifications_envelope, notifications_outcome_for_response, outcome_for_response, place_code,
    refuse_before_transport, seen_envelope, seen_outcome_for_response, timestamp_with_offset,
    upload_deadline,
};
