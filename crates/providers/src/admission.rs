use crate::ProviderKind;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InferenceMode {
    DirectedTurn,
    Unattended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AuthenticationMode {
    ProviderSubscription,
    ApiOrCloud,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChargeExposure {
    /// Proven for the exact effective configuration, not inferred from a login label.
    SubscriptionOnly,
    Unknown,
    Metered,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BillingEvidence {
    pub provider: ProviderKind,
    pub account_id: String,
    pub binding_revision: u64,
    pub authentication: AuthenticationMode,
    pub charge_exposure: ChargeExposure,
    pub credential_precedence_verified: bool,
    pub native_profile_qualified: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnAcknowledgment {
    pub id: String,
    pub turn_id: String,
    pub account_id: String,
    pub binding_revision: u64,
    pub expires_at_ms: u64,
    pub consumed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InferenceRequest {
    pub provider: ProviderKind,
    pub turn_id: String,
    pub account_id: String,
    pub binding_revision: u64,
    pub mode: InferenceMode,
    pub now_ms: u64,
    pub acknowledgment: Option<TurnAcknowledgment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionDecision {
    /// The durable core must consume this atomically with its execution reservation.
    pub consume_acknowledgment: Option<String>,
    pub automatic_api_fallback_allowed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AdmissionError {
    #[error("provider, account or configuration binding changed")]
    BindingMismatch,
    #[error("the native execution profile has not passed qualification")]
    ProfileUnqualified,
    #[error("effective credential precedence is not verified")]
    CredentialPrecedenceUnknown,
    #[error("subscription authentication must be verified; API billing fallback is disabled")]
    SubscriptionRequired,
    #[error("metered API or cloud execution is outside this subscription connector")]
    MeteredExecutionDisabled,
    #[error("unattended inference is blocked while charge exposure is unknown")]
    UnknownUnattendedCharge,
    #[error("this directed turn needs a fresh, matching acknowledgment")]
    FreshAcknowledgmentRequired,
}

/// Pure policy decision, NOT an execution grant. Call inside the core admission
/// transaction, which also reserves hierarchy budgets and consumes acknowledgments.
pub fn admit_inference(
    request: &InferenceRequest,
    evidence: &BillingEvidence,
) -> Result<AdmissionDecision, AdmissionError> {
    if request.provider != evidence.provider
        || request.account_id.is_empty()
        || request.turn_id.is_empty()
        || request.account_id != evidence.account_id
        || request.binding_revision != evidence.binding_revision
    {
        return Err(AdmissionError::BindingMismatch);
    }
    if !evidence.native_profile_qualified {
        return Err(AdmissionError::ProfileUnqualified);
    }
    if !evidence.credential_precedence_verified {
        return Err(AdmissionError::CredentialPrecedenceUnknown);
    }
    if evidence.authentication != AuthenticationMode::ProviderSubscription {
        return Err(AdmissionError::SubscriptionRequired);
    }
    let acknowledgment = match evidence.charge_exposure {
        ChargeExposure::SubscriptionOnly => None,
        ChargeExposure::Metered => return Err(AdmissionError::MeteredExecutionDisabled),
        ChargeExposure::Unknown => {
            if request.mode == InferenceMode::Unattended {
                return Err(AdmissionError::UnknownUnattendedCharge);
            }
            let ack = request.acknowledgment.as_ref().filter(|ack| {
                !ack.id.is_empty()
                    && !ack.consumed
                    && ack.turn_id == request.turn_id
                    && ack.account_id == request.account_id
                    && ack.binding_revision == request.binding_revision
                    && ack.expires_at_ms > request.now_ms
            });
            Some(
                ack.ok_or(AdmissionError::FreshAcknowledgmentRequired)?
                    .id
                    .clone(),
            )
        }
    };
    Ok(AdmissionDecision {
        consume_acknowledgment: acknowledgment,
        automatic_api_fallback_allowed: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (InferenceRequest, BillingEvidence) {
        (
            InferenceRequest {
                provider: ProviderKind::Claude,
                turn_id: "turn-1".into(),
                account_id: "account-1".into(),
                binding_revision: 4,
                mode: InferenceMode::Unattended,
                now_ms: 100,
                acknowledgment: None,
            },
            BillingEvidence {
                provider: ProviderKind::Claude,
                account_id: "account-1".into(),
                binding_revision: 4,
                authentication: AuthenticationMode::ProviderSubscription,
                charge_exposure: ChargeExposure::Unknown,
                credential_precedence_verified: true,
                native_profile_qualified: true,
            },
        )
    }

    #[test]
    fn unknown_charge_never_admits_unattended_work() {
        let (mut request, evidence) = fixture();
        request.acknowledgment = Some(TurnAcknowledgment {
            id: "ack".into(),
            turn_id: "turn-1".into(),
            account_id: "account-1".into(),
            binding_revision: 4,
            expires_at_ms: 101,
            consumed: false,
        });
        assert_eq!(
            admit_inference(&request, &evidence),
            Err(AdmissionError::UnknownUnattendedCharge)
        );
        request.mode = InferenceMode::DirectedTurn;
        assert_eq!(
            admit_inference(&request, &evidence)
                .unwrap()
                .consume_acknowledgment,
            Some("ack".into())
        );
        request.acknowledgment.as_mut().unwrap().consumed = true;
        assert_eq!(
            admit_inference(&request, &evidence),
            Err(AdmissionError::FreshAcknowledgmentRequired)
        );
    }

    #[test]
    fn acknowledgment_cannot_cross_turn_account_revision_or_expiry() {
        let (mut request, evidence) = fixture();
        request.mode = InferenceMode::DirectedTurn;
        let valid = TurnAcknowledgment {
            id: "ack".into(),
            turn_id: "turn-1".into(),
            account_id: "account-1".into(),
            binding_revision: 4,
            expires_at_ms: 101,
            consumed: false,
        };
        for variant in 0..5 {
            let mut ack = valid.clone();
            match variant {
                0 => ack.turn_id = "other".into(),
                1 => ack.account_id = "other".into(),
                2 => ack.binding_revision = 3,
                3 => ack.expires_at_ms = 100,
                _ => ack.id.clear(),
            }
            request.acknowledgment = Some(ack);
            assert_eq!(
                admit_inference(&request, &evidence),
                Err(AdmissionError::FreshAcknowledgmentRequired)
            );
        }
    }

    #[test]
    fn subscription_label_does_not_prove_precedence_or_profile() {
        let (request, mut evidence) = fixture();
        evidence.charge_exposure = ChargeExposure::SubscriptionOnly;
        assert!(
            !admit_inference(&request, &evidence)
                .unwrap()
                .automatic_api_fallback_allowed
        );
        evidence.native_profile_qualified = false;
        assert_eq!(
            admit_inference(&request, &evidence),
            Err(AdmissionError::ProfileUnqualified)
        );
        evidence.native_profile_qualified = true;
        evidence.credential_precedence_verified = false;
        assert_eq!(
            admit_inference(&request, &evidence),
            Err(AdmissionError::CredentialPrecedenceUnknown)
        );
        evidence.credential_precedence_verified = true;
        evidence.authentication = AuthenticationMode::ApiOrCloud;
        assert_eq!(
            admit_inference(&request, &evidence),
            Err(AdmissionError::SubscriptionRequired)
        );
        evidence.authentication = AuthenticationMode::ProviderSubscription;
        evidence.charge_exposure = ChargeExposure::Metered;
        assert_eq!(
            admit_inference(&request, &evidence),
            Err(AdmissionError::MeteredExecutionDisabled)
        );
    }
}
