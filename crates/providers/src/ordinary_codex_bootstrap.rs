//! Exact same-process Codex metadata. This produces observations, never a grant.
use super::{BootstrapObservation, MetadataProtocol};
use crate::connection::ordinary::codex_credential_route;
use serde_json::{json, Value};
use std::{io, path::Path};

pub(super) struct CodexBootstrap {
    root: String,
    home: String,
    step: usize,
    account: Option<Value>,
    configuration: Option<Value>,
    responses_base: Option<String>,
}
impl CodexBootstrap {
    pub(super) fn new(root: &Path, home: &Path, responses_base: Option<&str>) -> io::Result<Self> {
        if !root.is_absolute() || !home.is_absolute() {
            return Err(super::invalid("Original startup paths are unavailable"));
        }
        Ok(Self {
            root: root
                .to_str()
                .ok_or_else(|| super::invalid("Invalid root"))?
                .into(),
            home: home
                .to_str()
                .ok_or_else(|| super::invalid("Invalid home"))?
                .into(),
            step: 0,
            account: None,
            configuration: None,
            responses_base: responses_base.map(str::to_owned),
        })
    }
    fn route(
        &self,
        account: &Value,
        configuration: &Value,
    ) -> Result<(String, String), crate::connection::ConnectionError> {
        match self.responses_base.as_deref() {
            Some(base) => crate::ordinary_startup::responses_recipe::credential_route(
                account,
                configuration,
                base,
            ),
            None => codex_credential_route(account, configuration),
        }
    }
}
impl MetadataProtocol for CodexBootstrap {
    fn input(&self) -> Option<Value> {
        Some(match self.step {
            0 => {
                json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"codeswitchos","version":"0.1.0"},"capabilities":{"experimentalApi":true}}})
            }
            1 => json!({"method":"initialized"}),
            2 => json!({"id":2,"method":"account/read","params":{"refreshToken":false}}),
            3 => {
                json!({"id":5,"method":"config/read","params":{"includeLayers":false,"cwd":self.root}})
            }
            4 => json!({"id":6,"method":"account/read","params":{"refreshToken":false}}),
            _ => return None,
        })
    }
    fn written(&mut self) -> bool {
        if self.step == 1 {
            self.step = 2;
            false
        } else {
            true
        }
    }
    fn response(&mut self, value: Value) -> io::Result<()> {
        let object = value
            .as_object()
            .ok_or_else(|| super::invalid("Invalid metadata"))?;
        let id = match self.step {
            0 => 1,
            2 => 2,
            3 => 5,
            4 => 6,
            _ => return Err(super::invalid("Unexpected metadata reply")),
        };
        if object.len() != 2 || value["id"] != id || !object.contains_key("result") {
            return Err(super::invalid("Uncorrelated metadata reply"));
        }
        let result = &value["result"];
        match self.step {
            0 => {
                if result["codexHome"] != self.home
                    || result["platformFamily"] != "unix"
                    || result["platformOs"] != "macos"
                    || result["userAgent"].as_str().is_none_or(|s| {
                        s.is_empty() || s.len() > 1024 || s.chars().any(char::is_control)
                    })
                {
                    return Err(super::invalid("The original Codex startup binding changed"));
                }
                self.step = 1;
            }
            2 => {
                self.account = Some(result.clone());
                self.step = 3;
            }
            3 => {
                self.configuration = Some(result.clone());
                self.step = 4;
            }
            4 => {
                if self.account.as_ref() != Some(result) {
                    return Err(super::invalid("The Codex account changed during startup"));
                }
                let configuration = self
                    .configuration
                    .as_ref()
                    .ok_or_else(|| super::invalid("Missing effective configuration"))?;
                self.route(result, configuration).map_err(super::invalid)?;
                self.step = 5;
            }
            _ => return Err(super::invalid("Unexpected metadata reply")),
        }
        Ok(())
    }
    fn observation(&self) -> io::Result<Option<BootstrapObservation>> {
        if self.step != 5 {
            return Ok(None);
        }
        let (account, credentials) = self
            .route(
                self.account
                    .as_ref()
                    .ok_or_else(|| super::invalid("Missing account"))?,
                self.configuration
                    .as_ref()
                    .ok_or_else(|| super::invalid("Missing configuration"))?,
            )
            .map_err(super::invalid)?;
        Ok(Some(BootstrapObservation::Codex {
            native_account: account,
            credential_digest: credentials,
        }))
    }
}
