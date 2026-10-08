//! Same-snapshot fixed inference heads. These bytes are consistency evidence,
//! never original-command authentication, native settlement or quiescence.
//! Consumers must join the independently complete dense P/Q original capture.
use super::*;
use hmac::{Hmac, Mac};
use std::{collections::BTreeSet, time::Instant};

const MAX_HEADS: usize = 4096;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const EXECUTION: &str = "execution.authority.v1";
const ADMISSION: &str = "execution.admission.v1";
const PREFIXES: &[&str] = &[
    "worker.request.v1.",
    "worker.request.command.v1.",
    "supervisor.request.v1.",
    "native.worker.setup.v1:",
    "native.dispatch.v1.",
    "supervisor.native.setup.v1.",
    "supervisor.native.evidence.v1.",
];

pub struct InferenceHeadEvidence {
    key: String,
    projection: Option<Projection>,
    inventory: Option<(String, String, String)>,
}
impl InferenceHeadEvidence {
    pub fn key(&self) -> &str {
        &self.key
    }
    /// A captured mutable head, not an authenticated original or live owner.
    pub fn projection(&self) -> Option<&Projection> {
        self.projection.as_ref()
    }
    fn binding(&self) -> Value {
        serde_json::json!([self.key, self.projection, self.inventory])
    }
}

/// No constructor, Clone or Serde. The original Store/guard must be retained.
pub struct InferenceHeadObservation {
    instance: Uuid,
    entries: Vec<InferenceHeadEvidence>,
    execution: InferenceHeadEvidence,
    seal: Vec<u8>,
}
impl InferenceHeadObservation {
    pub fn entries(&self) -> &[InferenceHeadEvidence] {
        &self.entries
    }
    pub fn execution_projection(&self) -> Option<&Projection> {
        self.execution.projection()
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/inference-current-heads/v1\0");
        mac.update(self.instance.as_bytes());
        for entry in self.entries.iter().chain(std::iter::once(&self.execution)) {
            let bytes = serde_json::to_vec(&entry.binding())?;
            mac.update(&(bytes.len() as u64).to_le_bytes());
            mac.update(&bytes);
        }
        Ok(mac)
    }
}
struct Budget {
    at: Instant,
    bytes: usize,
}
impl Budget {
    fn new() -> Self {
        Self {
            at: Instant::now(),
            bytes: 0,
        }
    }
    fn add(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self.bytes.checked_add(bytes).ok_or(Error::InvalidInput)?;
        if self.bytes > MAX_BYTES || self.at.elapsed() > Duration::from_secs(5) {
            return Err(Error::InvalidInput);
        }
        Ok(())
    }
}
fn end(prefix: &str) -> String {
    let mut bytes = prefix.as_bytes().to_vec();
    *bytes.last_mut().expect("fixed nonempty ASCII prefix") += 1;
    String::from_utf8(bytes).expect("fixed ASCII prefix")
}
fn names(c: &Connection, budget: &mut Budget) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for prefix in PREFIXES {
        for sql in [
            "SELECT projection_key FROM projections WHERE projection_key>=?1 AND projection_key<?2 ORDER BY projection_key LIMIT ?3",
            "SELECT record_id FROM data_inventory_records WHERE record_kind='projection' AND record_id>=?1 AND record_id<?2 ORDER BY record_id LIMIT ?3",
        ] {
            let mut statement = c.prepare(sql)?;
            let mut rows = statement.query(params![prefix, end(prefix), MAX_HEADS as u64 + 1])?;
            let mut count = 0;
            while let Some(row) = rows.next()? {
                let name = row.get_ref(0)?.as_str().map_err(|_| Error::IntegrityFailed)?;
                if name.len() > 256 { return Err(Error::InvalidInput); }
                budget.add(name.len())?;
                count += 1;
                names.insert(name.to_owned());
                if count > MAX_HEADS || names.len() > MAX_HEADS { return Err(Error::InvalidInput); }
            }
        }
    }
    let exists: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM projections WHERE projection_key=?1) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1)",
        [ADMISSION], |r| r.get(0))?;
    if exists {
        names.insert(ADMISSION.into());
    }
    if names.len() > MAX_HEADS {
        return Err(Error::InvalidInput);
    }
    Ok(names)
}
fn entry(c: &Connection, key: &str, budget: &mut Budget) -> Result<InferenceHeadEvidence> {
    let mut statement =
        c.prepare("SELECT revision,value_json FROM projections WHERE projection_key=?1")?;
    let mut rows = statement.query([key])?;
    let projection = if let Some(row) = rows.next()? {
        let bytes = row
            .get_ref(1)?
            .as_str()
            .map_err(|_| Error::IntegrityFailed)?;
        if bytes.len() > MAX_COMMIT_BYTES {
            return Err(Error::InvalidInput);
        }
        budget.add(bytes.len())?;
        Some(Projection {
            revision: row.get(0)?,
            value: serde_json::from_str(bytes)?,
        })
    } else {
        None
    };
    let mut statement = c.prepare("SELECT origin_command_id,content_hash,ownership_json FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1")?;
    let mut rows = statement.query([key])?;
    let inventory = if let Some(row) = rows.next()? {
        let origin = row
            .get_ref(0)?
            .as_str()
            .map_err(|_| Error::IntegrityFailed)?;
        let hash = row
            .get_ref(1)?
            .as_str()
            .map_err(|_| Error::IntegrityFailed)?;
        let ownership = row
            .get_ref(2)?
            .as_str()
            .map_err(|_| Error::IntegrityFailed)?;
        if origin.len() > 256 || hash.len() > 64 || ownership.len() > 1024 * 1024 {
            return Err(Error::InvalidInput);
        }
        budget.add(origin.len() + hash.len() + ownership.len())?;
        Some((origin.to_owned(), hash.to_owned(), ownership.to_owned()))
    } else {
        None
    };
    Ok(InferenceHeadEvidence {
        key: key.into(),
        projection,
        inventory,
    })
}
fn capture(c: &Connection, instance: Uuid, key: &[u8; 32]) -> Result<InferenceHeadObservation> {
    let mut budget = Budget::new();
    let mut entries = vec![];
    for name in names(c, &mut budget)? {
        entries.push(entry(c, &name, &mut budget)?);
    }
    let execution = entry(c, EXECUTION, &mut budget)?;
    budget.add(0)?;
    let mut observation = InferenceHeadObservation {
        instance,
        entries,
        execution,
        seal: vec![],
    };
    observation.seal = observation.mac(key)?.finalize().into_bytes().to_vec();
    Ok(observation)
}
impl Store {
    pub fn observe_inference_heads(
        &self,
        guard: &DispatchGuard<'_>,
    ) -> Result<InferenceHeadObservation> {
        self.dispatch_gate.validate(guard)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let observation = capture(&tx, self.archive_instance, &self.key)?;
        tx.commit()?;
        Ok(observation)
    }
    pub fn validate_inference_heads(
        &self,
        guard: &DispatchGuard<'_>,
        original: &InferenceHeadObservation,
    ) -> Result<()> {
        self.dispatch_gate.validate(guard)?;
        if original.instance != self.archive_instance {
            return Err(Error::IntegrityFailed);
        }
        original
            .mac(&self.key)?
            .verify_slice(&original.seal)
            .map_err(|_| Error::IntegrityFailed)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        if capture(&tx, self.archive_instance, &self.key)?.seal != original.seal {
            return Err(Error::IntegrityFailed);
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "execution_inference_heads_tests.rs"]
mod tests;
