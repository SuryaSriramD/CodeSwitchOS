//! One local preparation borrowed from this exact downloaded artifact. The
//! original worker retains the returned owner; no serialized recipe is accepted.
use super::*;

impl ReleaseDownload<'_> {
    pub fn prepare_original_bundle(&mut self) -> Result<super::super::BundlePreparation<'_>> {
        if self.preparation_attempted {
            return Err(refusal("original local preparation was already claimed"));
        }
        // Even constructor/measurement/persistence uncertainty consumes this
        // claim. Recovery may inspect the original; it cannot reconstruct it.
        self.preparation_attempted = true;
        if !self.body_complete {
            return Err(refusal("original artifact transfer is incomplete"));
        }
        let (core, helper, trust) = self.stage.original_preparation_inputs()?;
        self.stage.prepare_bundle(&core, helper, trust)
    }
}
