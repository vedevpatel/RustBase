//! What each PostgreSQL failure says to the user, apart from how it is drawn.
//!
//! Every problem answers three questions: what happened, what to do next, and
//! whether trying again can help. It also names the form fields it is about,
//! so the dialog can mark them. The decision about *which* problem it is was
//! made earlier, from the error's structure (see `ConnectReason`); nothing here
//! reads a message. Nothing here can carry a password, a connection string or
//! raw server text, because every string is fixed.

use super::connection::{ConnectReason, ReadKind};

/// A field of the connection form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Host,
    Port,
    Database,
    User,
    Password,
    CaFile,
}

impl Field {
    /// The label the form shows, and the accessible name of its input.
    pub fn label(self) -> &'static str {
        match self {
            Self::Host => "Host",
            Self::Port => "Port",
            Self::Database => "Database",
            Self::User => "User",
            Self::Password => "Password",
            Self::CaFile => "TLS CA certificate (optional)",
        }
    }
}

/// Whether trying again can help.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Advice {
    /// The server or network may recover. The same settings can work later.
    Retry,
    /// Change something first. The same settings fail the same way.
    Edit,
    /// Either: a typo is as likely as an outage.
    Either,
}

/// A connection failure in words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Problem {
    /// What happened, as a short sentence ending in a full stop.
    pub what: &'static str,
    /// What to do about it.
    pub next: &'static str,
    /// The fields to mark, first one gets focus.
    pub fields: &'static [Field],
    pub advice: Advice,
}

pub fn connect_problem(reason: ConnectReason) -> Problem {
    use Advice::*;
    use ConnectReason::*;
    use Field as F;
    let (what, next, fields, advice): (_, _, &'static [Field], _) = match reason {
        PasswordRejected => (
            "Password rejected.",
            "Check the user and password, then try again.",
            &[F::Password, F::User],
            Edit,
        ),
        AccessDenied => (
            "Login refused.",
            "The role may not exist, or the server's access rules may not allow this user, \
             database or address. Check the user and database, or ask the server's administrator.",
            &[F::User, F::Database],
            Edit,
        ),
        PasswordNeeded => (
            "Password needed.",
            "Enter the password for this user.",
            &[F::Password],
            Edit,
        ),
        Credentials => (
            "Saved password unavailable.",
            "The OS keychain could not provide it for this user. Enter the password again.",
            &[F::Password],
            Edit,
        ),
        UnknownDatabase => (
            "Database not found.",
            "Check the database name.",
            &[F::Database],
            Edit,
        ),
        BadAddress => (
            "Host not found.",
            "Check the host name for typos and your network connection.",
            &[F::Host],
            Either,
        ),
        Unreachable => (
            "Server unreachable.",
            "Nothing answered at this host and port. Check the address, the port and your \
             network, then try again.",
            &[F::Host, F::Port],
            Retry,
        ),
        TimedOut => (
            "Connection timed out.",
            "The server did not answer in time. Check the host and port, and that the server \
             is running, then try again.",
            &[F::Host, F::Port],
            Retry,
        ),
        DiscoveryTimedOut => (
            "Connected, but listing tables timed out.",
            "The database was too slow to list its tables. Try again in a moment.",
            &[],
            Retry,
        ),
        Tls => (
            "Server identity not verified.",
            "The certificate did not verify for this host. Check that the host name matches \
             the certificate, or choose the CA certificate that signed it.",
            &[F::Host, F::CaFile],
            Edit,
        ),
        CaFile => (
            "Certificate file not usable.",
            "Choose a readable PEM certificate file, or leave the field empty to use the \
             system trust store.",
            &[F::CaFile],
            Edit,
        ),
        ServerUnavailable => (
            "Server unavailable.",
            "It may be starting, shutting down or out of connections. Wait a moment and try again.",
            &[],
            Retry,
        ),
        ServerRejected => (
            "The server refused the connection.",
            "PostgreSQL returned an error. Check the role's permissions on the server.",
            &[],
            Either,
        ),
        Internal => (
            "Something stopped inside RustBase.",
            "Try again. If it keeps happening, restart RustBase.",
            &[],
            Retry,
        ),
    };
    Problem {
        what,
        next,
        fields,
        advice,
    }
}

/// What the work area says when a read did not complete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadProblem {
    pub title: &'static str,
    pub detail: ReadDetail,
    /// The label of the recovery action.
    pub action: &'static str,
}

/// The second line, which for a timeout names the deadline that applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadDetail {
    TimedOut { seconds: u64 },
    Stopped,
    StoppedAndClosed { timed_out: Option<u64> },
    ServerCancelled,
    CancelFailed,
    Lost,
    Rejected,
}

impl ReadDetail {
    pub fn text(self) -> String {
        match self {
            Self::TimedOut { seconds } => format!(
                "The read took longer than {seconds} seconds, so it was stopped on the server. \
                 The connection is still open: try again, or pick another table."
            ),
            Self::Stopped => {
                "The read was stopped on the server. The connection is still open.".into()
            }
            Self::StoppedAndClosed { timed_out } => format!(
                "{}The connection was closed, because PostgreSQL cannot confirm that the stop \
                 request will not reach a later read. Reconnect to keep reading.",
                match timed_out {
                    Some(seconds) => format!(
                        "The read took longer than {seconds} seconds, so it was stopped on the server. "
                    ),
                    None => "The read was stopped on the server. ".into(),
                }
            ),
            Self::ServerCancelled => {
                "PostgreSQL cancelled the read: its statement timeout, or an administrator. \
                 The connection is still open."
                    .into()
            }
            Self::CancelFailed => {
                "PostgreSQL did not confirm the read had stopped, so the connection was closed. \
                 Reconnect to keep reading."
                    .into()
            }
            Self::Lost => "Showing saved table names. Reconnect to read current rows.".into(),
            Self::Rejected => {
                "The server refused this read. The connection is still open, so you can pick \
                 another table or try again."
                    .into()
            }
        }
    }
}

pub fn read_problem(kind: ReadKind) -> ReadProblem {
    match kind {
        ReadKind::TimedOut { seconds } => ReadProblem {
            title: "Read timed out",
            detail: ReadDetail::TimedOut { seconds },
            action: "Try again",
        },
        ReadKind::Stopped => ReadProblem {
            title: "Read stopped",
            detail: ReadDetail::Stopped,
            action: "Try again",
        },
        ReadKind::StoppedAndClosed { timed_out } => ReadProblem {
            title: if timed_out.is_some() {
                "Read timed out"
            } else {
                "Read stopped"
            },
            detail: ReadDetail::StoppedAndClosed { timed_out },
            action: "Reconnect",
        },
        ReadKind::ServerCancelled => ReadProblem {
            title: "Read cancelled by the server",
            detail: ReadDetail::ServerCancelled,
            action: "Try again",
        },
        ReadKind::CancelFailed { .. } => ReadProblem {
            title: "Could not stop the read",
            detail: ReadDetail::CancelFailed,
            action: "Reconnect",
        },
        ReadKind::Lost => ReadProblem {
            title: "Connection lost",
            detail: ReadDetail::Lost,
            action: "Reconnect",
        },
        ReadKind::Rejected | ReadKind::InvalidView => ReadProblem {
            title: "Could not read this table",
            detail: ReadDetail::Rejected,
            action: "Try again",
        },
    }
}

/// Whether a failure ends the session by itself: a lost connection, a stop
/// whose cancel may still be on its way, or one that could not be
/// confirmed. A stop that sent no cancel, and a server-cancelled read,
/// recovered and keep the session.
pub fn read_ends_session(kind: ReadKind) -> bool {
    matches!(
        kind,
        ReadKind::Lost | ReadKind::CancelFailed { .. } | ReadKind::StoppedAndClosed { .. }
    )
}

/// The one line shown above rows that a stopped read left on screen.
pub fn kept_rows_note(kind: ReadKind) -> String {
    let what = match kind {
        ReadKind::TimedOut { seconds } => {
            format!("The read took longer than {seconds} seconds and was stopped.")
        }
        ReadKind::ServerCancelled => "PostgreSQL cancelled the read.".into(),
        _ => "Stopped.".into(),
    };
    format!("{what} The rows shown are from before.")
}

#[cfg(test)]
mod tests {
    use super::*;

    const REASONS: [ConnectReason; 14] = [
        ConnectReason::PasswordRejected,
        ConnectReason::AccessDenied,
        ConnectReason::PasswordNeeded,
        ConnectReason::Credentials,
        ConnectReason::UnknownDatabase,
        ConnectReason::BadAddress,
        ConnectReason::Unreachable,
        ConnectReason::TimedOut,
        ConnectReason::DiscoveryTimedOut,
        ConnectReason::Tls,
        ConnectReason::CaFile,
        ConnectReason::ServerUnavailable,
        ConnectReason::ServerRejected,
        ConnectReason::Internal,
    ];

    #[test]
    fn every_reason_says_what_happened_and_what_to_do() {
        for reason in REASONS {
            let problem = connect_problem(reason);
            assert!(problem.what.ends_with('.'), "{reason:?}");
            assert!(problem.next.len() > 10, "{reason:?}");
        }
    }

    #[test]
    fn credential_and_configuration_problems_never_invite_a_blind_retry() {
        // Retrying a rejected password or a failed certificate check only
        // risks locking the role. These must ask for an edit.
        for reason in [
            ConnectReason::PasswordRejected,
            ConnectReason::AccessDenied,
            ConnectReason::PasswordNeeded,
            ConnectReason::Credentials,
            ConnectReason::UnknownDatabase,
            ConnectReason::Tls,
            ConnectReason::CaFile,
        ] {
            let problem = connect_problem(reason);
            assert_eq!(problem.advice, Advice::Edit, "{reason:?}");
            assert!(!problem.fields.is_empty(), "{reason:?} names no field");
        }
    }

    #[test]
    fn retryable_problems_are_network_failures() {
        for reason in [
            ConnectReason::Unreachable,
            ConnectReason::TimedOut,
            ConnectReason::DiscoveryTimedOut,
            ConnectReason::ServerUnavailable,
        ] {
            assert_eq!(connect_problem(reason).advice, Advice::Retry, "{reason:?}");
        }
    }

    #[test]
    fn a_read_timeout_is_not_reported_as_an_unreachable_server() {
        let timeout = read_problem(ReadKind::TimedOut { seconds: 8 });
        let lost = read_problem(ReadKind::Lost);
        assert_eq!(timeout.title, "Read timed out");
        assert!(timeout.detail.text().contains("8 seconds"));
        assert!(!timeout.detail.text().to_lowercase().contains("reach"));
        assert_ne!(timeout, lost);
        assert_eq!(lost.title, "Connection lost");
        assert!(lost.detail.text().contains("saved table names"));
    }

    #[test]
    fn a_recovered_stop_keeps_the_session_and_says_so() {
        use super::super::cancel::StopCause;
        for kind in [
            ReadKind::Stopped,
            ReadKind::TimedOut { seconds: 8 },
            ReadKind::ServerCancelled,
            ReadKind::Rejected,
            ReadKind::InvalidView,
        ] {
            assert!(!read_ends_session(kind), "{kind:?}");
            let text = read_problem(kind).detail.text();
            assert!(text.contains("still open"), "{kind:?}: {text}");
            assert!(!text.to_lowercase().contains("reach"), "{kind:?}");
        }
        for kind in [
            ReadKind::Lost,
            ReadKind::CancelFailed {
                cause: StopCause::User,
            },
        ] {
            assert!(read_ends_session(kind), "{kind:?}");
        }
        for kind in [
            ReadKind::StoppedAndClosed { timed_out: None },
            ReadKind::StoppedAndClosed { timed_out: Some(8) },
        ] {
            assert!(read_ends_session(kind), "{kind:?}");
            let text = read_problem(kind).detail.text();
            assert!(
                !text.contains("still open") && text.contains("Reconnect"),
                "{kind:?}: {text}"
            );
        }
        let closed = read_problem(ReadKind::StoppedAndClosed { timed_out: Some(8) });
        assert_eq!(closed.title, "Read timed out");
        assert!(closed.detail.text().contains("8 seconds"));
        // 57014 alone does not say who cancelled: neither cause is claimed.
        let server = read_problem(ReadKind::ServerCancelled).detail.text();
        assert!(server.contains("statement timeout, or an administrator"));
    }
}
