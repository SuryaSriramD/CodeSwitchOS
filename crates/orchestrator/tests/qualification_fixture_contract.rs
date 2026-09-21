//! The durable reservation and physical builder must name the same fixed bytes.
use codeswitch_orchestrator::native_qualification_experiment::SyntheticExperimentFixture;
use codeswitch_workspace::BoundaryCanariesV1;

#[test]
fn reserved_manifest_matches_the_fixed_physical_fixture_contract() {
    let reserved = SyntheticExperimentFixture::boundary_canaries_v1();
    let physical = BoundaryCanariesV1::fixed();
    assert_eq!(
        serde_json::to_value(reserved.manifest()).unwrap(),
        serde_json::to_value(physical.manifest()).unwrap(),
    );
}
