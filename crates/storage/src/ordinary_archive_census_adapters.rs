//! Typed per-original observations consumed by the retained command-page driver.
//! Expected body references are ownership evidence, not physical reachability,
//! global request joins, content DTO qualification, or execution authority.
use super::*;
use commit_engine::execution_receipts::census_range::surfaces::{
    AdapterOriginal, Fact as SurfaceFact,
};
use publication::{blob_intent, mutation_blob_intent};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Fact {
    source_fact_digest: String,
    detail: Detail,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
enum Detail {
    NoArchiveWritesOrPublicationEvent,
    FrozenSource {
        namespace: SourceNamespace,
        revision: u64,
    },
    CensusControl {
        epoch: Uuid,
        run: Uuid,
        revision: u64,
    },
    OccupiedRequest(Box<RequestFact>),
    RequestChild(Box<publication::census::RequestChild>),
    OtherPublication(Box<publication::census::OtherPublication>),
    OtherChild(Box<publication::census::OtherChild>),
    AppendBlobIntent(Box<BodyIntent>),
    MutationBlobIntent {
        publication: Uuid,
        intent: Box<BodyIntent>,
    },
    Pending,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RequestFact {
    identity: RequestIdentity,
    root_digest: String,
    publication_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    publication: Option<publication::census::RequestPublication>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BodyIntent {
    epoch: Uuid,
    identity: RequestIdentity,
    event_sequence: u64,
    expected_blobs: Vec<BlobRef>,
}
impl BodyIntent {
    fn validate(&self) -> Result<()> {
        self.identity.validate()?;
        if self.epoch.is_nil() || self.event_sequence == 0 || self.expected_blobs.len() > 3 {
            return Err(Error::IntegrityFailed);
        }
        let mut previous: Option<&str> = None;
        for blob in &self.expected_blobs {
            if !hash(&blob.hash)
                || blob.size > MAX_BODY_BYTES
                || previous.is_some_and(|v| v >= blob.hash.as_str())
            {
                return Err(Error::IntegrityFailed);
            }
            previous = Some(&blob.hash);
        }
        Ok(())
    }
}
impl Fact {
    pub fn blocked(&self) -> bool {
        matches!(
            self.detail,
            Detail::Pending
                | Detail::OccupiedRequest(_)
                | Detail::RequestChild(_)
                | Detail::OtherPublication(_)
                | Detail::OtherChild(_)
                | Detail::AppendBlobIntent(_)
                | Detail::MutationBlobIntent { .. }
        )
    }
    pub fn validate(&self, source: &SurfaceFact) -> Result<()> {
        if self.source_fact_digest != pages::digest(source)? {
            return Err(Error::IntegrityFailed);
        }
        match &self.detail {
            Detail::FrozenSource { revision, .. } if *revision == 0 => Err(Error::IntegrityFailed),
            Detail::CensusControl {
                epoch,
                run,
                revision,
            } if epoch.is_nil() || run.is_nil() || *revision == 0 => Err(Error::IntegrityFailed),
            Detail::OccupiedRequest(request) => {
                request.identity.validate()?;
                if !hash(&request.root_digest)
                    || request
                        .publication_digest
                        .as_ref()
                        .is_some_and(|v| !hash(v))
                {
                    return Err(Error::IntegrityFailed);
                }
                if let Some(publication) = &request.publication {
                    publication.validate(&ProtectedRequestRecord {
                        format: 1,
                        identity: request.identity.clone(),
                        provenance: RequestProvenance::Live,
                        publication_digest: request.publication_digest.clone(),
                    })?;
                }
                Ok(())
            }
            Detail::RequestChild(child) => child.validate(),
            Detail::OtherPublication(parent) => parent.validate(),
            Detail::OtherChild(child) => child.validate(),
            Detail::AppendBlobIntent(intent) => intent.validate(),
            Detail::MutationBlobIntent {
                publication,
                intent,
            } => {
                if publication.is_nil() {
                    return Err(Error::IntegrityFailed);
                }
                intent.validate()
            }
            _ => Ok(()),
        }
    }
}
/// Selection by namespace only chooses a decoder. That decoder authenticates
/// the unchanged native recipe and source identity before a typed fact exists.
pub(super) fn observe(
    c: &Connection,
    key: &[u8; 32],
    manifest: &Manifest,
    source: &SurfaceFact,
    original: AdapterOriginal,
    b: &mut proof::Budget,
) -> Result<Fact> {
    let detail = if !original.concerns_archive {
        Detail::NoArchiveWritesOrPublicationEvent
    } else if let Some(namespace) = [SourceNamespace::Journal, SourceNamespace::OutboxStages]
        .into_iter()
        .find(|v| v.key() == original.primary)
    {
        let frozen = match namespace {
            SourceNamespace::Journal => &manifest.freeze.manifest.journal,
            SourceNamespace::OutboxStages => &manifest.freeze.manifest.outbox_stages,
        };
        if original.result.revision > frozen.through_revision {
            return Err(Error::IntegrityFailed);
        }
        let receipt = proof::source(c, key, manifest, namespace, original.result.revision, b)?;
        if receipt.command_id != original.command || receipt.revision != original.result.revision {
            return Err(Error::IntegrityFailed);
        }
        Detail::FrozenSource {
            namespace,
            revision: receipt.revision,
        }
    } else if original
        .primary
        .starts_with("ordinary.archive.v1.census-run.")
    {
        let recipe = proof::record(c, key, &original.primary, &original.command, b)?;
        if recipe.record.revision != original.result.revision {
            return Err(Error::IntegrityFailed);
        }
        Detail::CensusControl {
            epoch: recipe.record.manifest.epoch,
            run: recipe.record.manifest.run,
            revision: recipe.record.revision,
        }
    } else if original.primary.starts_with("ordinary.archive.v1.request.") {
        if original.projection_json.len() > 1024 * 1024 {
            return Err(Error::InvalidInput);
        }
        b.add(original.projection_json.len())?;
        let record: ProtectedRequestRecord = serde_json::from_str(&original.projection_json)?;
        record.validate()?;
        if record.identity.request_key() != original.primary {
            return Err(Error::IntegrityFailed);
        }
        let root_digest = request_claims::census_point::authenticate_original(
            c,
            key,
            request_claims::census_point::RootBinding {
                epoch: manifest.epoch,
                revision: manifest.root_revision,
                command: &manifest.root_command,
            },
            &record,
            &original.command,
            &mut |n| b.add(n),
        )?;
        let publication =
            publication::census::request(c, key, &record, &original.command, &mut |n| b.add(n))?;
        Detail::OccupiedRequest(Box::new(RequestFact {
            identity: record.identity,
            root_digest,
            publication_digest: record.publication_digest,
            publication,
        }))
    } else if original
        .primary
        .starts_with("ordinary.archive.v1.publication.")
        || original
            .primary
            .starts_with("ordinary.archive.v1.metadata.")
    {
        Detail::OtherPublication(Box::new(publication::census::other_parent(
            c,
            key,
            &original,
            &mut |n| b.add(n),
        )?))
    } else if original.command.starts_with("ordinary-record:") {
        if let Some(child) = publication::census::request_child(
            c,
            key,
            request_claims::census_point::RootBinding {
                epoch: manifest.epoch,
                revision: manifest.root_revision,
                command: &manifest.root_command,
            },
            &original,
            &mut |n| b.add(n),
        )? {
            Detail::RequestChild(Box::new(child))
        } else if let Some(child) =
            publication::census::other_child(c, key, &original, &mut |n| b.add(n))?
        {
            Detail::OtherChild(Box::new(child))
        } else {
            Detail::Pending
        }
    } else if blob_intent::family(&original.primary) {
        let (record, result) =
            blob_intent::read_in_charged(c, key, &original.primary, &original.command, &mut |n| {
                b.add(n)
            })?
            .ok_or(Error::IntegrityFailed)?;
        if result != original.result || record.epoch != manifest.epoch {
            return Err(Error::IntegrityFailed);
        }
        Detail::AppendBlobIntent(Box::new(BodyIntent {
            epoch: record.epoch,
            identity: record.identity.clone(),
            event_sequence: result.first_sequence.ok_or(Error::IntegrityFailed)?,
            expected_blobs: record.census_expected_blobs()?,
        }))
    } else if mutation_blob_intent::family(&original.primary) {
        let (record, result) = mutation_blob_intent::read_in_charged(
            c,
            key,
            &original.primary,
            &original.command,
            &mut |n| b.add(n),
        )?
        .ok_or(Error::IntegrityFailed)?;
        if result != original.result || record.epoch != manifest.epoch {
            return Err(Error::IntegrityFailed);
        }
        Detail::MutationBlobIntent {
            publication: record.publication,
            intent: Box::new(BodyIntent {
                epoch: record.epoch,
                identity: record.original.identity.clone(),
                event_sequence: result.first_sequence.ok_or(Error::IntegrityFailed)?,
                expected_blobs: record.census_expected_blobs()?,
            }),
        }
    } else {
        Detail::Pending
    };
    let fact = Fact {
        source_fact_digest: pages::digest(source)?,
        detail,
    };
    b.serialized(&fact)?;
    fact.validate(source)?;
    Ok(fact)
}
