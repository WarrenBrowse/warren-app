//! The handlers that send the community-forum requests for the GUI.

use crate::warren_forum_login::{ForumCall, ForumCallError, ForumLoginAnswer};
use crate::*;

impl Daemon {
    /// Approves the community-forum login `sid` as the mobile clients do
    /// (forum login v3, [`crate::warren_forum_login`]): the daemon logs in to
    /// warren-connect under the wallet's session, sends the approval itself,
    /// and replies with the broker's answer. Replies `None` when no identity
    /// is bootstrapped, the sid is malformed (the gRPC layer refuses one
    /// first) or the broker went unanswered.
    ///
    /// **No-log policy**: the `sid`, the wallet and the session are never
    /// logged.
    pub(crate) fn on_sign_forum_login(
        &self,
        tx: oneshot::Sender<Option<ForumLoginAnswer>>,
        sid: String,
    ) {
        self.send_forum_call(
            ForumCall::Login { sid },
            "sign_forum_login",
            move |answer| {
                if tx.send(answer.ok()).is_err() {
                    log::warn!("Unable to send sign_forum_login to the daemon command sender");
                }
            },
        );
    }

    /// Reads the community-forum notifications. The body is fixed and
    /// carries nothing: warren-connect derives the account from the session,
    /// so there is no field a caller could point elsewhere.
    pub(crate) fn on_sign_forum_notifications(
        &self,
        tx: oneshot::Sender<Result<ForumLoginAnswer, ForumCallError>>,
    ) {
        self.reply_forum_call(tx, ForumCall::Notifications, "sign_forum_notifications");
    }

    /// Marks the caller's own forum notification list seen.
    pub(crate) fn on_sign_forum_notifications_seen(
        &self,
        tx: oneshot::Sender<Result<ForumLoginAnswer, ForumCallError>>,
    ) {
        self.reply_forum_call(
            tx,
            ForumCall::NotificationsSeen,
            "sign_forum_notifications_seen",
        );
    }

    /// Sends the logs a forum page asked for under `sid`. The `sid` and
    /// `log_gz` are validated upstream in the gRPC layer and again here.
    ///
    /// **No-log policy**: the `sid` and the log content are never logged.
    pub(crate) fn on_sign_forum_attach_logs(
        &self,
        tx: oneshot::Sender<Result<ForumLoginAnswer, ForumCallError>>,
        sid: String,
        topic_id: u64,
        log_gz: Vec<u8>,
    ) {
        self.reply_forum_call(
            tx,
            ForumCall::AttachLogs {
                sid,
                topic_id,
                log_gz,
            },
            "sign_forum_attach_logs",
        );
    }

    /// Files the in-app report, over the body the mobile FFI share
    /// (`warren_forum::report_body`).
    ///
    /// **No-log policy**: the report text and the log content are never
    /// logged; only the class of a refusal.
    pub(crate) fn on_sign_forum_report(
        &self,
        tx: oneshot::Sender<Result<ForumLoginAnswer, ForumCallError>>,
        report_json: String,
        log_gz: Option<Vec<u8>>,
    ) {
        self.reply_forum_call(
            tx,
            ForumCall::Report {
                report_json,
                log_gz,
            },
            "sign_forum_report",
        );
    }

    /// Sends new logs for one of the reporter's own topics. The broker
    /// checks that the session's account authored the topic.
    ///
    /// **No-log policy**: the topic id and the log content are never logged;
    /// a topic id next to a wallet is the link the pairwise forum handle
    /// exists to break.
    pub(crate) fn on_sign_forum_report_logs(
        &self,
        tx: oneshot::Sender<Result<ForumLoginAnswer, ForumCallError>>,
        topic_id: u64,
        log_gz: Vec<u8>,
    ) {
        self.reply_forum_call(
            tx,
            ForumCall::ReportLogs { topic_id, log_gz },
            "sign_forum_report_logs",
        );
    }

    /// Sends `call` and replies with the broker's answer or the class of the
    /// refusal.
    fn reply_forum_call(
        &self,
        tx: oneshot::Sender<Result<ForumLoginAnswer, ForumCallError>>,
        call: ForumCall,
        flow: &'static str,
    ) {
        self.send_forum_call(call, flow, move |answer| {
            if tx.send(answer).is_err() {
                log::warn!("Unable to send {flow} to the daemon command sender");
            }
        });
    }

    /// The one place a community-forum request leaves the daemon: refuses
    /// at once when no identity is bootstrapped, then sends `call` off the
    /// daemon loop at the broker's clock, under the wallet's forum session
    /// ([`crate::warren_forum_login::call_as`]), and hands the outcome to
    /// `reply`.
    ///
    /// **No-log policy**: the request, the wallet and the session are never
    /// logged, only whether it was answered and the class of a refusal.
    fn send_forum_call(
        &self,
        call: ForumCall,
        flow: &'static str,
        reply: impl FnOnce(Result<ForumLoginAnswer, ForumCallError>) + Send + 'static,
    ) {
        if !self.warren_identity.has_user_identity() {
            log::debug!("{flow}: not sent (no identity)");
            reply(Err(ForumCallError::NoIdentity));
            return;
        }
        let seed = self.warren_identity.seed_handle();
        tokio::spawn(async move {
            let answer = crate::warren_forum_login::call_as(&seed, &call, flow).await;
            match &answer {
                Ok(_) => log::debug!("{flow}: answered"),
                Err(err) => log::debug!("{flow}: not answered ({err})"),
            }
            reply(answer);
        });
    }
}
