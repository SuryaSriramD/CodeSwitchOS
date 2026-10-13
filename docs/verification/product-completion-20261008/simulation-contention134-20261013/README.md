# Simulation final-boundary contention recovery

Apply after the complete simulation-owner132-root89 artifact (patch 54e7a217), not directly to native134 source. Three source files only.

The retained worker now waits only on a typed WouldBlock at its final runtime/activity/control boundary, under the existing original 120-second bound. Every refused attempt drops all acquired source/Store/ledger/control guards before a one-millisecond wait. It retains the same prepared owner and never repeats preparation, spawns another original, or retries the fixed commit. Invalid, poisoned or replaced sources and commit errors remain terminal. The fixed effect-entered bit and unknown-postcommit no-ACK rule are unchanged.

Fresh lower dispatch checks the same owner's Stop/deadline before waiting for Store. Exact historical original receipt recovery remains available after Stop. Four real-owner fixtures cover ledger/control contention, Stop with no effect, poison/replacement refusal, and stopped historical recovery with zero new writes. The test release latch also wakes on sender destruction.

Git specialist reviewed source and fixture custody clear. Rustfmt and patch apply-check pass. Native tests have not run; no execution, qualification or completion gate is claimed.
