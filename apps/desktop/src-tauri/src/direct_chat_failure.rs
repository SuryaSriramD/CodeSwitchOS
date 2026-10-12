//! Classification consumes structured, retained provider observations only.
//! It never supplies retry, inference, writer-release or failover authority.
use super::FailureClass;
use serde_json::Value;

pub(super) fn codex(error: &Value) -> FailureClass {
    use FailureClass::*;
    let Some(info) = error.get("codexErrorInfo") else {
        return Unknown;
    };
    if let Some(kind) = info.as_str() {
        return match kind {
            "usageLimitExceeded" => UsageLimit,
            "rateLimitExceeded" => RateLimit,
            "contextWindowExceeded" => ContextLimit,
            "sessionBudgetExceeded" => BudgetLimit,
            "serverOverloaded" => Overloaded,
            "unauthorized" => Authentication,
            "cyberPolicy" | "misalignmentPolicyViolation" => Denied,
            "sandboxError" => Sandbox,
            "badRequest" => InvalidRequest,
            "internalServerError" => Server,
            _ => Unknown,
        };
    }
    let Some(fields) = info.as_object().filter(|fields| fields.len() == 1) else {
        return Unknown;
    };
    let (kind, detail) = fields.iter().next().expect("one error variant");
    let Some(detail) = detail.as_object() else {
        return Unknown;
    };
    if !matches!(
        kind.as_str(),
        "httpConnectionFailed"
            | "responseStreamConnectionFailed"
            | "responseStreamDisconnected"
            | "responseTooManyFailedAttempts"
    ) {
        return Unknown;
    }
    let status = match detail.get("httpStatusCode") {
        None | Some(Value::Null) => None,
        Some(value) => match value.as_u64().filter(|status| (100..=599).contains(status)) {
            Some(status) => Some(status),
            None => return Unknown,
        },
    };
    // A disconnected response can have unknown completed effects, regardless
    // of a status attached to its interrupted stream. In particular 429 never
    // establishes exhausted subscription usage.
    if kind == "responseStreamDisconnected" {
        return Transport;
    }
    match status {
        Some(401) => Authentication,
        Some(403) => Denied,
        Some(429) => RateLimit,
        Some(529) => Overloaded,
        Some(500..=599) => Server,
        Some(400..=499) => InvalidRequest,
        _ => Transport,
    }
}

/// Settlement is independently established by the native adapter. A structured
/// cause never overrides Stop, missing acknowledgment, or incomplete cleanup.
pub(super) fn outcome(
    completed: bool,
    stopped: bool,
    protocol_ok: bool,
    settled: bool,
    cause: Option<FailureClass>,
) -> Option<FailureClass> {
    if stopped {
        Some(FailureClass::Cancelled)
    } else if !protocol_ok {
        Some(FailureClass::Protocol)
    } else if !settled {
        Some(FailureClass::Transport)
    } else if completed {
        None
    } else {
        Some(cause.unwrap_or(FailureClass::Unknown))
    }
}
fn top_level(value: &Value, session: &str, kind: &str) -> bool {
    value["type"].as_str() == Some(kind)
        && value["session_id"].as_str() == Some(session)
        && !value
            .get("parent_tool_use_id")
            .is_some_and(|id| !id.is_null())
        && !value.get("agent_id").is_some_and(|id| !id.is_null())
}
pub(super) fn claude_terminal_scope(value: &Value, session: &str) -> bool {
    top_level(value, session, "result")
}
#[derive(Default)]
pub(super) struct ClaudeSignals {
    assistant: Option<FailureClass>,
    rejected: bool,
    credits_required: bool,
}
impl ClaudeSignals {
    pub(super) fn assistant(&mut self, value: &Value, session: &str) {
        if !top_level(value, session, "assistant") {
            return;
        }
        use FailureClass::*;
        let latest =
            value
                .get("error")
                .filter(|v| !v.is_null())
                .map(|error| match error.as_str() {
                    Some("authentication_failed" | "cloud_credential_error") => Authentication,
                    Some("oauth_org_not_allowed" | "account_on_hold") => Denied,
                    Some("billing_error") => Billing,
                    Some("rate_limit") => RateLimit,
                    Some("overloaded") => Overloaded,
                    Some("invalid_request") => InvalidRequest,
                    Some("model_not_found") => ModelUnavailable,
                    Some("server_error") => Server,
                    Some("max_output_tokens") => OutputLimit,
                    _ => Unknown,
                });
        // A later actual assistant response/error supersedes earlier quota
        // evidence, including a successful response without a typed error.
        if latest != Some(RateLimit) {
            self.credits_required = false;
            self.rejected = false;
        }
        self.assistant = latest;
    }
    pub(super) fn rate_limit(&mut self, value: &Value, session: &str) {
        if !top_level(value, session, "rate_limit_event") {
            return;
        }
        let identity = value["uuid"].as_str().is_some_and(|id| {
            uuid::Uuid::parse_str(id)
                .is_ok_and(|parsed| !parsed.is_nil() && parsed.to_string() == id)
        });
        self.rejected = identity && value["rate_limit_info"]["status"] == "rejected";
        self.credits_required =
            self.rejected && value["rate_limit_info"]["errorCode"] == "credits_required";
    }
    pub(super) fn result(&self, value: &Value, session: &str) -> FailureClass {
        use FailureClass::*;
        if !claude_terminal_scope(value, session) || value["is_error"] != true {
            return Unknown;
        }
        match value["subtype"].as_str() {
            Some("error_max_budget_usd") => BudgetLimit,
            Some("error_max_turns" | "error_max_structured_output_retries") => ExecutionLimit,
            Some("error_during_execution") => match self.assistant.as_ref() {
                Some(RateLimit) if self.credits_required => UsageLimit,
                Some(class) => class.clone(),
                None if self.rejected => RateLimit,
                None => Unknown,
            },
            _ => Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn codex_classifies_only_typed_codes_and_never_promotes_http_or_text_to_exhaustion() {
        for (kind, expected) in [
            ("usageLimitExceeded", FailureClass::UsageLimit),
            ("rateLimitExceeded", FailureClass::RateLimit),
            ("contextWindowExceeded", FailureClass::ContextLimit),
            ("sessionBudgetExceeded", FailureClass::BudgetLimit),
            ("serverOverloaded", FailureClass::Overloaded),
            ("unauthorized", FailureClass::Authentication),
            ("cyberPolicy", FailureClass::Denied),
            ("sandboxError", FailureClass::Sandbox),
        ] {
            assert_eq!(codex(&json!({"codexErrorInfo":kind})), expected);
        }
        for (status, expected) in [
            (401, FailureClass::Authentication),
            (403, FailureClass::Denied),
            (429, FailureClass::RateLimit),
            (529, FailureClass::Overloaded),
            (503, FailureClass::Server),
        ] {
            assert_eq!(
                codex(
                    &json!({"codexErrorInfo":{"httpConnectionFailed":{"httpStatusCode":status}}})
                ),
                expected
            );
            assert_eq!(
                codex(
                    &json!({"codexErrorInfo":{"responseStreamDisconnected":{"httpStatusCode":status}}})
                ),
                FailureClass::Transport
            );
        }
        for value in [
            json!({"message":"usageLimitExceeded"}),
            json!({"codexErrorInfo":"UsageLimitExceeded"}),
            json!({"codexErrorInfo":{"httpConnectionFailed":{"httpStatusCode":"429"}}}),
            json!({"codexErrorInfo":{"usageLimitExceeded":{},"rateLimitExceeded":{}}}),
        ] {
            assert_eq!(codex(&value), FailureClass::Unknown);
        }
    }
    fn assistant(error: &str) -> Value {
        json!({"type":"assistant","session_id":"session","parent_tool_use_id":null,"error":error})
    }
    fn limit(status: &str, code: &str) -> Value {
        json!({"type":"rate_limit_event","session_id":"session","uuid":uuid::Uuid::new_v4(),"rate_limit_info":{"status":status,"errorCode":code}})
    }
    fn terminal() -> Value {
        json!({"type":"result","session_id":"session","is_error":true,"subtype":"error_during_execution"})
    }
    #[test]
    fn claude_requires_correlated_typed_rejection_and_failed_terminal_result() {
        let mut signals = ClaudeSignals::default();
        signals.assistant(&assistant("rate_limit"), "session");
        assert_eq!(
            signals.result(&terminal(), "session"),
            FailureClass::RateLimit
        );
        signals.rate_limit(&limit("rejected", "credits_required"), "session");
        assert_eq!(
            signals.result(&terminal(), "session"),
            FailureClass::UsageLimit
        );
        for changed in [
            json!({"is_error":false}),
            json!({"session_id":"another"}),
            json!({"subtype":"success"}),
        ] {
            let mut result = terminal();
            for (k, v) in changed.as_object().unwrap() {
                result[k] = v.clone();
            }
            assert_eq!(signals.result(&result, "session"), FailureClass::Unknown);
        }
        for status in ["allowed", "allowed_warning", "unknown"] {
            signals.rate_limit(&limit(status, "credits_required"), "session");
            assert_eq!(
                signals.result(&terminal(), "session"),
                FailureClass::RateLimit
            );
        }
    }
    #[test]
    fn claude_billing_authentication_budget_and_subagent_errors_cannot_trigger_usage_failover() {
        for (code, expected) in [
            ("billing_error", FailureClass::Billing),
            ("authentication_failed", FailureClass::Authentication),
            ("account_on_hold", FailureClass::Denied),
            ("overloaded", FailureClass::Overloaded),
            ("max_output_tokens", FailureClass::OutputLimit),
        ] {
            let mut signals = ClaudeSignals::default();
            signals.rate_limit(&limit("rejected", "credits_required"), "session");
            signals.assistant(&assistant(code), "session");
            assert_eq!(signals.result(&terminal(), "session"), expected);
            let mut result = terminal();
            result["subtype"] = json!("error_max_budget_usd");
            assert_eq!(
                signals.result(&result, "session"),
                FailureClass::BudgetLimit
            );
        }
        let mut signals = ClaudeSignals::default();
        let mut nested_limit = limit("rejected", "credits_required");
        nested_limit["parent_tool_use_id"] = json!("tool");
        signals.rate_limit(&nested_limit, "session");
        let mut nested = assistant("rate_limit");
        nested["parent_tool_use_id"] = json!("tool");
        signals.assistant(&nested, "session");
        assert_eq!(
            signals.result(&terminal(), "session"),
            FailureClass::Unknown
        );
        signals.assistant(&assistant("rate_limit"), "session");
        signals.assistant(&json!({"type":"assistant","session_id":"session","message":{"content":"You've hit your usage limit"}}), "session");
        assert_eq!(
            signals.result(&terminal(), "session"),
            FailureClass::Unknown
        );
    }
}

#[cfg(test)]
mod settlement_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn rate_event_identity_and_current_assistant_are_required() {
        let terminal = json!({"type":"result","session_id":"session","is_error":true,"subtype":"error_during_execution"});
        for id in [
            "00000000-0000-0000-0000-000000000000",
            "not-a-uuid",
            "550E8400-E29B-41D4-A716-446655440000",
        ] {
            let mut signals = ClaudeSignals::default();
            signals.assistant(
                &json!({"type":"assistant","session_id":"session","error":"rate_limit"}),
                "session",
            );
            signals.rate_limit(&json!({"type":"rate_limit_event","session_id":"session","uuid":id,"rate_limit_info":{"status":"rejected","errorCode":"credits_required"}}), "session");
            assert_eq!(
                signals.result(&terminal, "session"),
                FailureClass::RateLimit
            );
        }
    }
    #[test]
    fn settlement_and_stop_precede_structured_causes() {
        assert_eq!(
            outcome(false, true, false, false, Some(FailureClass::UsageLimit)),
            Some(FailureClass::Cancelled)
        );
        assert_eq!(
            outcome(false, false, false, true, Some(FailureClass::UsageLimit)),
            Some(FailureClass::Protocol)
        );
        assert_eq!(
            outcome(false, false, true, false, Some(FailureClass::UsageLimit)),
            Some(FailureClass::Transport)
        );
        assert_eq!(
            outcome(true, false, true, true, Some(FailureClass::UsageLimit)),
            None
        );
        assert_eq!(
            outcome(false, false, true, true, None),
            Some(FailureClass::Unknown)
        );
    }
}
