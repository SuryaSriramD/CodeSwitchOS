# Actual runtime-probe publication ownership

Root-based source patch against 0201d16d8d97ff8adf34e2339007603e8f228b2d. SHA-256: `b50dac8a78af776e17634ac700f9badcd05fa679bfb5580b8fa39e22bd8ca3d8`.

The actual runtime-probe intent and observation publishers and managed authorization/Stop publishers now inventory their exact retained job project. The authorization job-index companion is attributed to the same project. Existing workspace/volume record keys are retained as logical managed-resource references with unknown physical size; they do not prove physical reachability, deletion eligibility or runtime qualification. Original bytes, event scope, guards and original-first recovery remain unchanged.

Actual managed probe and Stop regressions additionally authenticate original ownership, event ownership, the exact authorization companion and logical references. Learning specialist reviewed source; helpers were moved before the test module after its layout finding. Rustfmt and root git apply --check passed. No Cargo or native tests were run in this specialist checkout. Central scopes: `runtime_probe::tests::`, `managed_runtime_probe::tests::`.
