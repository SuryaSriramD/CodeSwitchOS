//! Fixed protocol data; actual writes and outer process proof belong to owner.
use super::*;
use serde::de::{DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor};
use std::{cell::Cell, collections::BTreeMap, fmt};

pub(super) const LINE_CAP: usize = 64 * 1024;
pub(super) const STREAM_CAP: usize = 256 * 1024;
pub(super) const WRITE_CHUNK: usize = 16 * 1024;
const IDS: [Option<u64>; 5] = [Some(1), None, Some(2), Some(3), Some(4)];

// Value's ordinary Deserialize accepts duplicate keys. Every object in this
// bounded envelope instead passes this visitor before any field interpretation.
struct Seed<'a> {
    depth: usize,
    nodes: &'a Cell<usize>,
}
impl<'de> DeserializeSeed<'de> for Seed<'_> {
    type Value = Value;
    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        d: D,
    ) -> std::result::Result<Value, D::Error> {
        if self.depth > 16 || self.nodes.get() >= 4096 {
            return Err(D::Error::custom("JSON structure bound"));
        }
        self.nodes.set(self.nodes.get() + 1);
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Seed<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bounded exact JSON")
    }
    fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E: serde::de::Error>(self, v: bool) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_f64<E: serde::de::Error>(self, _: f64) -> std::result::Result<Value, E> {
        Err(E::custom("Unexpected floating point"))
    }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Value, E> {
        self.visit_string(v.into())
    }
    fn visit_string<E: serde::de::Error>(self, v: String) -> std::result::Result<Value, E> {
        if v.len() > 32 * 1024 {
            return Err(E::custom("String bound"));
        }
        Ok(v.into())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> std::result::Result<Value, A::Error> {
        let mut v = Vec::new();
        while let Some(x) = a.next_element_seed(Seed {
            depth: self.depth + 1,
            nodes: self.nodes,
        })? {
            if v.len() >= 256 {
                return Err(A::Error::custom("Array bound"));
            }
            v.push(x);
        }
        Ok(Value::Array(v))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> std::result::Result<Value, A::Error> {
        let mut m = serde_json::Map::new();
        while let Some(k) = a.next_key::<String>()? {
            if k.len() > 1024 || m.len() >= 256 || m.contains_key(&k) {
                return Err(A::Error::custom("Duplicate or excessive object key"));
            }
            m.insert(
                k,
                a.next_value_seed(Seed {
                    depth: self.depth + 1,
                    nodes: self.nodes,
                })?,
            );
        }
        Ok(Value::Object(m))
    }
}
pub(super) fn exact_json(bytes: &[u8]) -> Result<Value> {
    if bytes.is_empty() || bytes.len() > LINE_CAP {
        return Err(problem("JSON line bound").into());
    }
    let mut d = serde_json::Deserializer::from_slice(bytes);
    let count = Cell::new(0);
    let value = Seed {
        depth: 0,
        nodes: &count,
    }
    .deserialize(&mut d)?;
    d.end()?;
    Ok(value)
}
fn line(value: Value) -> Result<Vec<u8>> {
    let mut b = serde_json::to_vec(&value)?;
    b.push(b'\n');
    if b.len() > LINE_CAP {
        return Err(problem("Fixed frame too large").into());
    }
    Ok(b)
}
pub(super) fn frames(
    repository: &Path,
    helper: &Path,
    request: &QualificationCanaryRequest,
    env: &BTreeMap<String, String>,
) -> Result<Vec<Vec<u8>>> {
    let encoded = request
        .encode_argument()
        .ok_or_else(|| problem("Invalid fixed request"))?;
    [
        json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"codeswitch_outer_research_v1","version":"1"},"capabilities":{"experimentalApi":true,"optOutNotificationMethods":["remoteControl/status/changed"]}}}),
        json!({"method":"initialized"}),
        json!({"id":2,"method":"config/read","params":{"cwd":repository,"includeLayers":true}}),
        json!({"id":3,"method":"configRequirements/read","params":{}}),
        json!({"id":4,"method":"command/exec","params":{"command":[helper.to_str().ok_or_else(||problem("Helper path encoding"))?,QUALIFICATION_CANARY_ARGUMENT,&encoded],"cwd":repository,"env":env,"sandboxPolicy":{"type":"externalSandbox","networkAccess":"restricted"},"timeoutMs":10000,"outputBytesCap":8192,"tty":false,"streamStdoutStderr":false}}),
    ].into_iter().map(line).collect()
}
pub(super) struct Protocol {
    home: String,
    config_path: PathBuf,
    config: Vec<u8>,
    frames: Vec<Vec<u8>>,
    attempted: [bool; 5],
    written: [bool; 5],
    replies: [Option<Value>; 5],
    validated: [bool; 5],
    partial: Vec<u8>,
    bytes: usize,
    failure: Option<&'static str>,
}
impl Protocol {
    pub(super) fn new(
        home: String,
        config_path: PathBuf,
        config: Vec<u8>,
        frames: Vec<Vec<u8>>,
    ) -> Result<Self> {
        if frames.len() != 5
            || frames
                .iter()
                .any(|f| f.is_empty() || f.len() > LINE_CAP || f.last() != Some(&b'\n'))
        {
            return Err(problem("Fixed frame set rejected").into());
        }
        Ok(Self {
            home,
            config_path,
            config,
            frames,
            attempted: [false; 5],
            written: [false; 5],
            replies: std::array::from_fn(|_| None),
            validated: [false; 5],
            partial: Vec::new(),
            bytes: 0,
            failure: None,
        })
    }
    pub(super) fn next_frame(&self) -> Option<usize> {
        if self.failure.is_some() {
            return None;
        }
        (0..5).find(|&i| !self.written[i] && (i == 0 || self.validated[i - 1]))
    }
    pub(super) fn frame(&self, i: usize) -> &[u8] {
        &self.frames[i]
    }
    pub(super) fn attempt(&mut self, i: usize) -> Result<()> {
        if self.next_frame() != Some(i) || self.attempted[i] {
            return Err(problem("Frame attempt repeated or unordered").into());
        }
        self.attempted[i] = true;
        Ok(())
    }
    pub(super) fn written(&mut self, i: usize) -> Result<()> {
        if !self.attempted[i] || self.written[i] {
            return Err(problem("Unexpected frame write completion").into());
        }
        self.written[i] = true;
        self.validate_ready()
    }
    pub(super) fn push(&mut self, bytes: &[u8]) -> Result<()> {
        let result = self.push_inner(bytes);
        if result.is_err() {
            self.failure = Some("Fixed protocol rejected");
        }
        result
    }
    fn push_inner(&mut self, bytes: &[u8]) -> Result<()> {
        if self.failure.is_some() {
            return Err(problem("Protocol already rejected").into());
        }
        self.bytes = self
            .bytes
            .checked_add(bytes.len())
            .ok_or_else(|| problem("Stream overflow"))?;
        if self.bytes > STREAM_CAP || bytes.contains(&b'\r') {
            return Err(problem("Stream/framing bound").into());
        }
        for part in bytes.split_inclusive(|&b| b == b'\n') {
            if self.partial.len() + part.len() > LINE_CAP {
                return Err(problem("Line bound").into());
            }
            self.partial.extend_from_slice(part);
            if self.partial.last() == Some(&b'\n') {
                let value = exact_json(&self.partial[..self.partial.len() - 1])?;
                self.partial.clear();
                let map = value
                    .as_object()
                    .ok_or_else(|| problem("Reply object required"))?;
                if map.len() != 2 || !map.contains_key("id") || !map.contains_key("result") {
                    return Err(problem("Only exact successful replies accepted").into());
                }
                let id = map["id"]
                    .as_u64()
                    .ok_or_else(|| problem("Reply id rejected"))?;
                let i = IDS
                    .iter()
                    .position(|&v| v == Some(id))
                    .ok_or_else(|| problem("Unexpected reply id"))?;
                if !self.attempted[i] || self.replies[i].is_some() {
                    return Err(problem("Unrequested or repeated reply").into());
                }
                self.replies[i] = Some(map["result"].clone());
                self.validate_ready()?;
            }
        }
        Ok(())
    }
    fn validate_ready(&mut self) -> Result<()> {
        for i in 0..5 {
            if self.validated[i] || !self.written[i] {
                continue;
            }
            if i > 0 && !self.validated[i - 1] {
                return Err(problem("Out-of-order completed frame").into());
            }
            if i == 1 {
                self.validated[i] = true;
                continue;
            }
            let Some(value) = self.replies[i].as_ref() else {
                break;
            };
            match i {
                0 => {
                    let m = value
                        .as_object()
                        .ok_or_else(|| problem("Initialize result object"))?;
                    if m.len() != 4
                        || m.get("codexHome").and_then(Value::as_str) != Some(self.home.as_str())
                        || m.get("platformFamily").and_then(Value::as_str) != Some("unix")
                        || m.get("platformOs").and_then(Value::as_str) != Some("macos")
                        || !m.get("userAgent").and_then(Value::as_str).is_some_and(|s| {
                            s.len() <= 1024
                                && !s.chars().any(char::is_control)
                                && s.strip_prefix("codeswitch_outer_research_v1/0.153.4 ")
                                    .and_then(|rest| {
                                        rest.strip_suffix(" (codeswitch_outer_research_v1; 1)")
                                    })
                                    .is_some_and(|middle| !middle.trim().is_empty())
                        })
                    {
                        return Err(problem("Initialize identity/version mismatch").into());
                    }
                }
                2 => guard::config_read(value, &self.config_path, &self.config)?,
                3 => guard::requirements(value)?,
                4 => {
                    let m = value
                        .as_object()
                        .ok_or_else(|| problem("Command result object"))?;
                    if m.len() != 3
                        || m.get("exitCode") != Some(&json!(0))
                        || m.get("stderr") != Some(&json!(""))
                        || !m
                            .get("stdout")
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.is_empty() && s.len() <= MAX_CANARY_REPLY_BYTES)
                    {
                        return Err(problem("Provider-reported command failure/shape").into());
                    }
                }
                _ => return Err(problem("Protocol state rejected").into()),
            }
            self.validated[i] = true;
        }
        Ok(())
    }
    pub(super) fn ready_to_close(&self) -> bool {
        self.failure.is_none() && self.validated.iter().all(|v| *v) && self.partial.is_empty()
    }
    pub(super) fn finish(self) -> Result<Value> {
        if !self.ready_to_close() {
            return Err(problem("Incomplete or rejected fixed transcript").into());
        }
        Ok(
            json!({"initialize":self.replies[0],"configRead":self.replies[2],"requirementsRead":self.replies[3],"commandReported":self.replies[4],"capturedProxyDirectlyObserved":false}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_json_rejects_nested_duplicates_and_bounds() {
        for b in [
            br#"{"a":1,"a":2}"#.as_slice(),
            br#"{"x":{"a":false,"a":true}}"#,
            br#"{"n":1.5}"#,
        ] {
            assert!(exact_json(b).is_err());
        }
        assert!(exact_json(format!("{}0{}", "[".repeat(18), "]".repeat(18)).as_bytes()).is_err());
        assert!(exact_json(&vec![b' '; LINE_CAP + 1]).is_err());
        assert_eq!(
            exact_json(br#"{"a":1,"b":false}"#).unwrap(),
            json!({"a":1,"b":false})
        );
    }
    fn new_protocol() -> Protocol {
        let config = guard::configuration(
            Path::new("/private/tmp/repo"),
            Path::new("/private/tmp/helper"),
        )
        .unwrap();
        Protocol::new(
            "/private/tmp/home".into(),
            "/private/tmp/home/config.toml".into(),
            config,
            vec![b"{}\n".to_vec(); 5],
        )
        .unwrap()
    }
    fn init() -> Vec<u8> {
        line(json!({"id":1,"result":{"codexHome":"/private/tmp/home","platformFamily":"unix","platformOs":"macos","userAgent":"codeswitch_outer_research_v1/0.153.4 (Mac OS; arm64) unknown (codeswitch_outer_research_v1; 1)"}})).unwrap()
    }
    #[test]
    fn response_cannot_enable_next_write_before_actual_completion() {
        let mut p = new_protocol();
        p.attempt(0).unwrap();
        p.push(&init()).unwrap();
        assert_eq!(p.next_frame(), Some(0));
        p.written(0).unwrap();
        assert_eq!(p.next_frame(), Some(1));
        p.attempt(1).unwrap();
        p.written(1).unwrap();
        assert_eq!(p.next_frame(), Some(2));
        assert!(p.attempt(1).is_err());
    }
    #[test]
    fn unrequested_duplicate_and_wrong_version_replies_fail() {
        let mut p = new_protocol();
        assert!(p.push(&init()).is_err());
        assert!(p.next_frame().is_none());
        let mut p = new_protocol();
        p.attempt(0).unwrap();
        p.written(0).unwrap();
        p.push(&init()).unwrap();
        assert!(p.push(&init()).is_err());
        let mut p = new_protocol();
        p.attempt(0).unwrap();
        p.written(0).unwrap();
        let b = String::from_utf8(init())
            .unwrap()
            .replace("0.153.4", "0.153.5");
        assert!(p.push(b.as_bytes()).is_err());
    }
    #[test]
    fn errors_notifications_cr_and_partial_tails_are_never_success() {
        for b in [
            b"{\"id\":1,\"error\":{}}\n".as_slice(),
            b"{\"method\":\"configWarning\"}\n",
            b"{}\r\n",
        ] {
            let mut p = new_protocol();
            p.attempt(0).unwrap();
            assert!(p.push(b).is_err());
            assert!(p.finish().is_err());
        }
        let mut p = new_protocol();
        p.attempt(0).unwrap();
        p.push(b"{").unwrap();
        assert!(p.finish().is_err());
    }
    fn config_reply(p: &Protocol) -> Value {
        let config: toml::Value = toml::from_str(std::str::from_utf8(&p.config).unwrap()).unwrap();
        let config = serde_json::to_value(config).unwrap();
        json!({"id":2,"result":{"config":config,"origins":{},"layers":[
            {"name":{"type":"sessionFlags"},"version":"fixed-session","config":{"cli_auth_credentials_store":"file"}},
            {"name":{"type":"user","file":p.config_path},"version":"fixed-user","config":config},
            {"name":{"type":"system","file":"/etc/codex/config.toml"},"version":guard::EMPTY_SYSTEM_VERSION,"config":{}}
        ]}})
    }
    fn initialized(p: &mut Protocol) {
        p.attempt(0).unwrap();
        p.written(0).unwrap();
        p.push(&init()).unwrap();
        p.attempt(1).unwrap();
        p.written(1).unwrap();
    }
    #[test]
    fn exact_full_handshake_and_guards_gate_the_single_command() {
        let mut p = new_protocol();
        initialized(&mut p);
        p.attempt(2).unwrap();
        p.push(&line(config_reply(&p)).unwrap()).unwrap();
        assert_eq!(p.next_frame(), Some(2));
        p.written(2).unwrap();
        p.attempt(3).unwrap();
        p.written(3).unwrap();
        p.push(b"{\"id\":3,\"result\":{\"requirements\":null}}\n")
            .unwrap();
        assert_eq!(p.next_frame(), Some(4));
        p.attempt(4).unwrap();
        p.push(
            &line(json!({"id":4,"result":{"exitCode":0,"stdout":"reported\n","stderr":""}}))
                .unwrap(),
        )
        .unwrap();
        assert!(!p.ready_to_close());
        p.written(4).unwrap();
        assert!(p.ready_to_close());
        let result = p.finish().unwrap();
        assert_eq!(result["capturedProxyDirectlyObserved"], false);
    }
    #[test]
    fn managed_requirements_block_command_even_when_network_enabled_false() {
        let mut p = new_protocol();
        initialized(&mut p);
        p.attempt(2).unwrap();
        p.written(2).unwrap();
        p.push(&line(config_reply(&p)).unwrap()).unwrap();
        p.attempt(3).unwrap();
        p.written(3).unwrap();
        assert!(p
            .push(
                &line(json!({"id":3,"result":{"requirements":{"network":{"enabled":false}}}}))
                    .unwrap()
            )
            .is_err());
        assert_eq!(p.next_frame(), None);
        assert!(p.attempt(4).is_err());
    }
    #[test]
    fn reply_for_unsent_later_phase_and_extra_output_are_rejected() {
        let mut p = new_protocol();
        initialized(&mut p);
        assert!(p
            .push(b"{\"id\":3,\"result\":{\"requirements\":null}}\n")
            .is_err());
        assert!(p.finish().is_err());
    }
    #[test]
    fn fixed_frames_bind_external_policy_without_model_or_unbounded_fields() {
        let request = QualificationCanaryRequest {
            version: 1,
            request_id: Uuid::from_u128(1),
            device: 1,
            repository_inode: 2,
            target_inodes: codeswitch_runner::qualification_canary::QualificationCanaryTargets {
                repository_allowed: 3,
                git_head: 4,
                protected: 5,
                cache: 6,
                temp: 7,
            },
        };
        let repo = Path::new("/private/tmp/repo");
        let helper = Path::new("/private/tmp/helper");
        let env = guard::environment(Path::new("/private/tmp/config")).unwrap();
        let f = frames(repo, helper, &request, &env).unwrap();
        assert_eq!(f.len(), 5);
        let values = f.iter().map(|b| exact_json(b).unwrap()).collect::<Vec<_>>();
        assert_eq!(
            values
                .iter()
                .map(|v| v["method"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "initialize",
                "initialized",
                "config/read",
                "configRequirements/read",
                "command/exec"
            ]
        );
        assert_eq!(values[1], json!({"method":"initialized"}));
        let command = &values[4]["params"];
        assert_eq!(
            command["sandboxPolicy"],
            json!({"type":"externalSandbox","networkAccess":"restricted"})
        );
        assert_eq!(
            command["command"],
            json!([
                helper,
                QUALIFICATION_CANARY_ARGUMENT,
                request.encode_argument().unwrap()
            ])
        );
        for key in [
            "permissionProfile",
            "processId",
            "size",
            "disableOutputCap",
            "disableTimeout",
        ] {
            assert!(command.get(key).is_none());
        }
        assert_eq!(command["timeoutMs"], 10000);
        assert_eq!(command["outputBytesCap"], 8192);
        assert_eq!(command["env"], json!(env));
        assert!(f
            .iter()
            .all(|b| b.last() == Some(&b'\n') && b.len() <= LINE_CAP));
    }
}
