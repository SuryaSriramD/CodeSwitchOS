//! Private data-only reuse by staged learning. No registry mutation or scope approval.
use super::*;

#[derive(Clone)]
pub(crate) struct Source {
    pub reference: SkillVersionRef,
    pub blob: BlobRef,
    pub import_source: SkillSource,
    pub head_source: SkillSource,
}
pub(crate) fn source(
    service: &CoordinatorService,
    project: Uuid,
    reference: &SkillVersionRef,
) -> Result<Source> {
    let saved = read_head(&service.store, project)?.ok_or_else(invalid)?;
    let version = exact(&saved.head, reference)?;
    let original = version_receipt(&service.store, &saved.head, version)?;
    Ok(Source {
        reference: reference.clone(),
        blob: version.blob.clone(),
        import_source: original.source,
        head_source: saved.source,
    })
}
pub(crate) fn authenticate_bytes(source: &Source, blobs: &BlobStore) -> Result<()> {
    candidate_bytes(
        &blobs.get(&source.blob).map_err(persist)?,
        &source.reference,
    )
}
pub(crate) fn candidate_bytes(bytes: &[u8], reference: &SkillVersionRef) -> Result<()> {
    let decoded = bundle::decode(bytes)?;
    if decoded.reference != *reference || decoded.canonical != bytes {
        return Err(invalid());
    }
    Ok(())
}
pub(crate) fn validate_reference(reference: &SkillVersionRef) -> Result<()> {
    bundle::validate_ref(reference)
}
pub(crate) fn prepared<'a>(
    p: &'a PreparedSkillImport,
    session: &CoreSession,
    scope: &SkillScope,
    reference: &SkillVersionRef,
) -> Result<&'a [u8]> {
    if p.core_instance != session.instance()
        || p.core_generation != session.generation()
        || p.view.project_id != scope.expected_project_id
        || p.view.project_revision != scope.expected_project_revision
        || p.view.reference != *reference
    {
        return Err(invalid());
    }
    Ok(&p.decoded.canonical)
}
pub(crate) const MAX_BYTES: usize = bundle::PORTABLE_MAX;
