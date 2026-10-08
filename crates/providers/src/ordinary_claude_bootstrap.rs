//! Pinned 2.1.283 initialize/get_settings observation. Initialization reports an
//! organization NAME, not the saved connection's orgId. No accepting account
//! binding can be manufactured by comparing that name or an external auth probe.
use super::{BootstrapObservation, MetadataProtocol};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io;

pub(super) struct ClaudeBootstrap {
    pid: u32,
    step: usize,
    account_digest: Option<String>,
    settings_digest: Option<String>,
}
impl ClaudeBootstrap {
    pub(super) fn new(pid: u32) -> Self {
        Self {
            pid,
            step: 0,
            account_digest: None,
            settings_digest: None,
        }
    }
}
impl MetadataProtocol for ClaudeBootstrap {
    fn input(&self) -> Option<Value> {
        Some(match self.step {
            0 => {
                json!({"type":"control_request","request_id":"codeswitch-startup-initialize","request":{"subtype":"initialize","hooks":null}})
            }
            1 => {
                json!({"type":"control_request","request_id":"codeswitch-startup-settings","request":{"subtype":"get_settings"}})
            }
            _ => return None,
        })
    }
    fn written(&mut self) -> bool {
        true
    }
    fn response(&mut self, value: Value) -> io::Result<()> {
        let expected = match self.step {
            0 => "codeswitch-startup-initialize",
            1 => "codeswitch-startup-settings",
            _ => return Err(super::invalid("Unexpected Claude startup reply")),
        };
        if value["type"] != "control_response"
            || value["response"]["request_id"] != expected
            || value["response"]["subtype"] != "success"
        {
            return Err(super::invalid("Uncorrelated Claude startup reply"));
        }
        let result = &value["response"]["response"];
        if !result.is_object() {
            return Err(super::invalid("Missing Claude startup result"));
        }
        match self.step {
            0 => {
                let account = &result["account"];
                if result["pid"].as_u64() != Some(u64::from(self.pid))
                    || account["apiProvider"] != "firstParty"
                    || account["email"]
                        .as_str()
                        .is_none_or(|s| s.is_empty() || s.len() > 1024)
                    || account.get("apiKeySource").is_some_and(|s| !s.is_null())
                    || account.get("tokenSource").is_some_and(|s| !s.is_null())
                    || !matches!(
                        account["subscriptionType"].as_str(),
                        Some("pro" | "max" | "team" | "enterprise")
                    )
                {
                    return Err(super::invalid(
                        "Claude did not report an eligible native subscription route",
                    ));
                }
                self.account_digest = Some(hash(
                    &json!({"provider":"claude","email":account["email"],"organizationName":account["organization"],"subscription":account["subscriptionType"]}),
                )?);
                self.step = 1;
            }
            1 => {
                let effective = result["effective"]
                    .as_object()
                    .ok_or_else(|| super::invalid("Claude effective settings are unavailable"))?;
                if !result["sources"].is_array()
                    || !result["applied"].is_object()
                    || result
                        .get("errors")
                        .is_some_and(|v| !v.is_null() && v != &json!([]))
                {
                    return Err(super::invalid("Claude settings are incomplete or invalid"));
                }
                // This rejects known conflicting routes. Absence is not proof
                // of all environment/keychain/helper precedence or containment.
                for key in [
                    "apiKeyHelper",
                    "awsAuthRefresh",
                    "awsCredentialExport",
                    "forceLoginMethod",
                    "forcedLoginMethod",
                    "env",
                ] {
                    if effective.get(key).is_some_and(|v| !v.is_null()) {
                        return Err(super::invalid(
                            "Claude settings include an unqualified credential route",
                        ));
                    }
                }
                self.settings_digest = Some(hash(
                    &json!({"applied":result["applied"],"sourceCount":result["sources"].as_array().map(Vec::len)}),
                )?);
                self.step = 2;
            }
            _ => return Err(super::invalid("Unexpected Claude startup reply")),
        }
        Ok(())
    }
    fn observation(&self) -> io::Result<Option<BootstrapObservation>> {
        if self.step != 2 {
            return Ok(None);
        }
        Ok(Some(BootstrapObservation::ClaudeExactAccountUnavailable {
            account_observation_digest: self
                .account_digest
                .clone()
                .ok_or_else(|| super::invalid("Missing account observation"))?,
            settings_observation_digest: self
                .settings_digest
                .clone()
                .ok_or_else(|| super::invalid("Missing settings observation"))?,
        }))
    }
}
fn hash(value: &Value) -> io::Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(super::invalid)?)
    ))
}
