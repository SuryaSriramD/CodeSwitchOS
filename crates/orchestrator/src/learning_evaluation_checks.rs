use super::*;
impl CoordinatorService {
    pub fn begin_learning_evaluation_checks(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        project: Uuid,
        id: Uuid,
        arm: EvaluationArm,
        parent: &Path,
    ) -> Result<PreparedLearningChecks> {
        let lifecycle = {
            let _dispatch = self.store.dispatch_guard().map_err(fail)?;
            working_copy::check_session(self, session)?;
            crate::project_lifecycle::active_project_fence(&self.store, project)?
        };
        let mut ledger = load(self, session, project)?;
        let r = record_mut(&mut ledger, id)?;
        latest(self, session, &r.view.candidate)?;
        current_checks(self, session, r)?;
        if !["awaitingChecks", "checking"].contains(&r.view.phase.as_str())
            || r.view
                .arms
                .iter()
                .any(|a| a.phase != "completed" && a.phase != "checked")
            || !r.view.arms[arm.index()].checks.is_empty()
        {
            return Err(invalid(
                "Wait for both provider outputs, then run each arm's checks once.",
            ));
        }
        let binding = r.view.arms[arm.index()]
            .working_copy
            .clone()
            .ok_or_else(|| invalid("Evaluation copy is unavailable."))?;
        let bytes = blobs
            .get(
                r.outputs[arm.index()]
                    .as_ref()
                    .ok_or_else(|| invalid("Immutable output is unavailable."))?,
            )
            .map_err(fail)?;
        let output = codeswitch_workspace::Snapshot::read_archive(&mut bytes.as_slice(), limits())
            .map_err(fail)?;
        let writer = self.reserve_working_copy_writer(session, &binding, Uuid::new_v4())?;
        let captured = (|| {
            self.verify_managed_root(output.source_root())?;
            if output.source_root() != writer.root_path {
                return Err(invalid(
                    "Captured output belongs to a different evaluation copy.",
                ));
            }
            if !output.verify_source().map_err(fail)?.is_clean() {
                return Err(invalid("Evaluation output changed after capture."));
            }
            capture_baseline(&writer.root_path, limits()).map_err(fail)
        })();
        self.finish_direct_chat_writer(session, &writer, true)?;
        let baseline = captured?;
        r.view.phase = "checking".into();
        r.view.arms[arm.index()].phase = "checking".into();
        r.view.message =
            "Running the exact reviewed checks in fresh copies of the captured outputs.".into();
        let original = r.original.clone();
        let digest = r.view.review_digest.clone();
        let checks = r
            .checks
            .iter()
            .map(|c| PeerCheckExecution {
                check_id: c.id,
                definition_hash: c.hash.clone(),
                authorization_generation: c.generation,
                definition: c.definition.clone(),
            })
            .collect();
        save_with_output_fence(
            self,
            session,
            project,
            &mut ledger,
            Some(lifecycle.generation),
        )?;
        let outcome = (|| {
            #[cfg(test)]
            super::tests::check_materialization::before_materialization(self, project)?;
            let (copy, baseline_commit) = self.materialize_evaluation_check_copy(
                session, &original, &binding, &baseline, parent, &lifecycle,
            )?;
            let writer =
                self.reserve_working_copy_writer(session, &copy.binding, Uuid::new_v4())?;
            Ok(PreparedLearningChecks {
                evaluation_id: id,
                arm,
                root: copy.root,
                checks,
                project,
                writer,
                baseline_commit,
                review_digest: digest,
            })
        })();
        if let Err(error) = &outcome {
            let r = record_mut(&mut ledger, id)?;
            r.view.phase = "recoveryRequired".into();
            r.view.message=format!("Check preparation was interrupted: {error}. Inspect retained state before further action.");
            let _ = save_with_output_fence(
                self,
                session,
                project,
                &mut ledger,
                Some(lifecycle.generation),
            );
        }
        outcome
    }
    pub fn learning_evaluation_check_preflight(
        &self,
        session: &CoreSession,
        owner: &PreparedLearningChecks,
        check: &PeerCheckExecution,
    ) -> Result<()> {
        self.verify_managed_root(&owner.root)?;
        self.project_activity_writer(session, &owner.writer)?;
        let ledger = load(self, session, owner.project)?;
        let r = record(&ledger, owner.evaluation_id)?;
        if r.view.phase != "checking"
            || r.view.review_digest != owner.review_digest
            || r.view.arms[owner.arm.index()].phase != "checking"
        {
            return Err(invalid("Evaluation check ownership changed."));
        }
        latest(self, session, &r.view.candidate)?;
        current_checks(self, session, r)?;
        if !r.checks.iter().any(|c| {
            c.id == check.check_id
                && c.hash == check.definition_hash
                && c.generation == check.authorization_generation
                && c.definition == check.definition
        }) {
            return Err(invalid(
                "Check definition differs from the reviewed evaluation.",
            ));
        }
        Ok(())
    }
    pub fn finish_learning_evaluation_checks(
        &self,
        session: &CoreSession,
        owner: &PreparedLearningChecks,
        mut results: Vec<PeerCheckResult>,
        settled: bool,
    ) -> Result<LearningEvaluationView> {
        self.verify_managed_root(&owner.root)?;
        self.project_activity_writer(session, &owner.writer)?;
        let mut ledger = load(self, session, owner.project)?;
        let r = record_mut(&mut ledger, owner.evaluation_id)?;
        if r.view.phase != "checking"
            || r.view.review_digest != owner.review_digest
            || r.view.arms[owner.arm.index()].phase != "checking"
        {
            return Err(invalid("Evaluation check owner changed."));
        }
        if results.len() > owner.checks.len()
            || results
                .iter()
                .map(|r| r.check_id)
                .collect::<BTreeSet<_>>()
                .len()
                != results.len()
            || results.iter().any(|r| {
                r.passed && (!r.settled || r.exit_code != Some(0))
                    || !owner.checks.iter().any(|c| {
                        c.check_id == r.check_id
                            && c.definition_hash == r.definition_hash
                            && c.authorization_generation == r.authorization_generation
                    })
            })
        {
            return Err(invalid(
                "Check evidence does not match the admitted definitions.",
            ));
        }
        let unchanged = (|| {
            let engine = GitEngine::discover().map_err(fail)?;
            let repo = engine.open(&owner.root).map_err(fail)?;
            let status = engine.status(&repo).map_err(fail)?;
            Ok::<_, Error>(
                status.head.as_deref() == Some(&owner.baseline_commit)
                    && status.entries.iter().all(|e| e.index_status == "?"),
            )
        })()
        .unwrap_or(false);
        if !unchanged {
            for result in &mut results {
                result.passed = false;
                result.output.push_str(
                    "\nChecks modified tracked reviewed content; this result cannot certify it.",
                );
            }
        }
        r.view.arms[owner.arm.index()].checks = results;
        r.view.arms[owner.arm.index()].phase = if settled {
            "checked"
        } else {
            "recoveryRequired"
        }
        .into();
        if !settled {
            r.view.phase = "recoveryRequired".into();
            r.view.message="Check process settlement is unknown. Its copy remains reserved; no retry or promotion is allowed.".into();
        } else if r.view.arms[owner.arm.index()].checks.len() != r.checks.len()
            || r.view.arms[owner.arm.index()]
                .checks
                .iter()
                .any(|c| c.exit_code.is_none())
        {
            r.view.phase = "inconclusive".into();
            r.view.message="A reviewed check was stopped or could not execute. This comparison cannot support promotion.".into();
        } else if r.view.arms.iter().all(|a| a.phase == "checked") {
            let same_runtime = r.view.arms[0]
                .runtime
                .as_ref()
                .is_some_and(|v| !v.is_empty() && Some(v) == r.view.arms[1].runtime.as_ref());
            let same_model = r.view.arms[0]
                .model
                .as_ref()
                .is_some_and(|v| !v.is_empty() && Some(v) == r.view.arms[1].model.as_ref());
            let baseline_complete = r.view.arms[0].checks.len() == r.checks.len()
                && r.view.arms[0]
                    .checks
                    .iter()
                    .all(|c| c.settled && c.exit_code.is_some());
            let candidate_passes = r.view.arms[1].checks.len() == r.checks.len()
                && r.view.arms[1]
                    .checks
                    .iter()
                    .all(|c| c.passed && c.settled && c.exit_code == Some(0));
            if same_runtime && same_model && baseline_complete && candidate_passes {
                r.view.phase = "evaluated".into();
                r.view.message=format!("Comparison evidence is available: baseline {}/{} checks passed; candidate {}/{} passed. Review actual outputs and decide whether to promote; this does not establish general improvement.",r.view.arms[0].checks.iter().filter(|c|c.passed).count(),r.checks.len(),r.view.arms[1].checks.iter().filter(|c|c.passed).count(),r.checks.len());
            } else {
                r.view.phase = "inconclusive".into();
                r.view.message="Comparison is inconclusive: runtime/model identity must match, baseline results must settle and all candidate checks must pass. No promotion is available.".into();
            }
        } else {
            r.view.phase = "awaitingChecks".into();
            r.view.message =
                "One arm's checks are retained; run the other arm's reviewed checks.".into();
        }
        let view = r.view.clone();
        save(self, session, owner.project, &mut ledger)?;
        self.finish_direct_chat_writer(session, &owner.writer, settled)?;
        Ok(view)
    }
    pub fn mark_learning_evaluation_interrupted(
        &self,
        session: &CoreSession,
        project: Uuid,
        id: Uuid,
    ) -> Result<()> {
        let mut ledger = load(self, session, project)?;
        let r = record_mut(&mut ledger, id)?;
        if ["preparing", "checking"].contains(&r.view.phase.as_str()) {
            r.view.phase = "recoveryRequired".into();
            r.view.message="An evaluation owner was interrupted. Retained copies and process reservations need inspection; no automatic replay is permitted.".into();
            save(self, session, project, &mut ledger)?;
        }
        Ok(())
    }
}
