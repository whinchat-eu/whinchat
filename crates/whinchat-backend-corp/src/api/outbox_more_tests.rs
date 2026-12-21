// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! A failed send as Teams words and handles it: the service's answer
//! sorted into retried or failed with its pipeline status, the failed
//! message's text, the pending icon's tooltip, and whether Retry is
//! offered.

use super::*;

#[test]
fn a_failed_sends_answer_is_sorted_as_teams_sorts_it() {
    let code = |c: &str| format!(r#"{{"subCode": "{c}"}}"#);
    let nested = |c: &str| {
        serde_json::json!({"message": format!(r#"{{"errorSubCode": "{c}"}}"#)}).to_string()
    };
    for (status, body, url, want) in [
        (
            None,
            String::new(),
            false,
            (Failure::Retryable, Some("REJECT_HTTP_ERROR")),
        ),
        (
            Some(400),
            code("MessageSizeExceeded"),
            false,
            (Failure::Terminal, Some("MessageTooLong")),
        ),
        (
            Some(400),
            nested("InvalidQuotedMessage"),
            false,
            (Failure::Terminal, Some("QUOTED_MESSAGE_VALIDATION_FAILED")),
        ),
        (
            Some(400),
            code("TenantExceedMessageLimit"),
            false,
            (
                Failure::Terminal,
                Some("TENANT_MESSAGE_SEND_LIMIT_EXCEEDED"),
            ),
        ),
        (
            Some(400),
            code("MoeraOnlyTenantExceedMessageLimit"),
            false,
            (
                Failure::Terminal,
                Some("MOERA_TENANT_MESSAGE_SEND_LIMIT_EXCEEDED"),
            ),
        ),
        (
            Some(400),
            code("ThreadedChatNotEligibleForConversion"),
            false,
            (
                Failure::Terminal,
                Some("THREADED_CHAT_NOT_ELIGIBLE_FOR_CONVERSION"),
            ),
        ),
        (Some(400), code("Other"), false, (Failure::Terminal, None)),
        (
            Some(429),
            String::new(),
            false,
            (Failure::Retryable, Some("SERVICE_THROTTLED")),
        ),
        (
            Some(455),
            String::new(),
            false,
            (Failure::Terminal, Some("THREAD_READ_ONLY")),
        ),
        (
            Some(403),
            String::new(),
            true,
            (Failure::Terminal, Some("QUARANTINE_URLS_BLOCKED")),
        ),
        (
            Some(403),
            "QuarantineURLsBlocked".to_string(),
            false,
            (Failure::Terminal, Some("QUARANTINE_URLS_BLOCKED")),
        ),
        (
            Some(403),
            String::new(),
            false,
            (Failure::Terminal, Some("SPAM_MESSAGE_DETECTED")),
        ),
        (
            Some(404),
            String::new(),
            false,
            (Failure::Terminal, Some("CONVERSATION_DELETED")),
        ),
        (
            Some(503),
            String::new(),
            false,
            (Failure::Retryable, Some("SERVICE_ISSUE_GENERIC")),
        ),
        (Some(401), String::new(), false, (Failure::Retryable, None)),
        (Some(418), String::new(), false, (Failure::Terminal, None)),
    ] {
        let got = classify(status, &body, url);
        assert_eq!((got.0, got.1.as_deref()), want, "{status:?} {body}");
    }
}

#[test]
fn a_failed_message_says_why_and_whether_it_can_be_retried() {
    for (pipeline, text, retry) in [
        (
            Some("MessageTooLong"),
            "Not sent: the message is too large.",
            true,
        ),
        (
            Some("CONVERSATION_DELETED"),
            "The message was not sent. Check your connection or try again later.",
            true,
        ),
        (
            Some("TENANT_MESSAGE_SEND_LIMIT_EXCEEDED"),
            "Message limit reached",
            false,
        ),
        (
            Some("MOERA_TENANT_MESSAGE_SEND_LIMIT_EXCEEDED"),
            "Message limit reached",
            false,
        ),
        (
            Some("SPAM_MESSAGE_DETECTED"),
            "This message might not meet Teams standards. Edit it, and try again.",
            true,
        ),
        (
            Some("QUARANTINE_URLS_BLOCKED"),
            "Links cannot be sent until the invitation is accepted.",
            true,
        ),
        (
            Some("THREADED_CHAT_NOT_ELIGIBLE_FOR_CONVERSION"),
            "Threaded replies are not available in this chat yet.",
            false,
        ),
        (Some("THREAD_READ_ONLY"), "Failed to send.", false),
        (None, "Failed to send.", true),
    ] {
        assert_eq!(failure_text(pipeline), text, "{pipeline:?}");
        assert_eq!(can_retry(pipeline), retry, "{pipeline:?}");
    }
    assert!(!can_retry(Some("FILE_UPLOAD_FAILED")));
}

#[test]
fn the_pending_icon_says_what_its_waiting_for() {
    assert_eq!(
        pending_tooltip(SendState::Sending, Some("SERVICE_THROTTLED")),
        "Sending..."
    );
    for (pipeline, text) in [
        (
            Some("REJECT_HTTP_ERROR"),
            "Retrying... The message is delayed by connection problems. Check your network.",
        ),
        (
            Some("DEPENDENT_OAM_ACTION"),
            "Waiting for an earlier action on this message to finish. It will be sent shortly.",
        ),
        (
            Some("SERVICE_THROTTLED"),
            "Retrying... There are too many requests right now. Please wait a little.",
        ),
        (
            Some("SERVICE_ISSUE_GENERIC"),
            "The service is temporarily unavailable. Sending will be retried automatically.",
        ),
        (None, "Retrying..."),
    ] {
        assert_eq!(
            pending_tooltip(SendState::Retrying, pipeline),
            text,
            "{pipeline:?}"
        );
    }
}
