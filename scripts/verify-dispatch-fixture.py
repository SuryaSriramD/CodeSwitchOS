#!/usr/bin/env python3
"""Opt-in native fixture integration; no providers, Keychain or user repositories."""
import argparse
import datetime
import json
import os
from pathlib import Path
import select
import subprocess
import tempfile
import time


def run_json(command):
    result = subprocess.run(command, capture_output=True, timeout=20)
    if result.returncode != 0:
        raise RuntimeError(f"Fixture failed: {result.stderr.decode(errors='replace')}")
    return [json.loads(line) for line in result.stdout.splitlines() if line]


def verify_recovery(binary, directory):
    recovered = run_json([binary, "recover", str(directory)])[-1]
    assert recovered["redispatched"] is False
    assert recovered["inferenceCalls"] == 0
    assert len(recovered["runs"]) == 1
    run = recovered["runs"][0]
    assert run["leaseState"] == "reconciliationRequired"
    assert len(run["actions"]) == 1
    assert next(iter(run["actions"].values()))["state"] == "unknown"
    return recovered


def exists(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False


def supervisor_recovery(binary, directory):
    recovered = run_json([binary, "recover", str(directory)])[-1]
    assert recovered["projectWriters"] == 0 and recovered["lastWriterGeneration"] == 0
    assert recovered["redispatched"] is False and recovered["inferenceCalls"] == 0
    assert len(recovered["supervisorRuns"]) == 1
    run = recovered["supervisorRuns"][0]
    assert run["state"] == "reconciliationRequired"
    assert len(run["actions"]) == 1
    assert next(iter(run["actions"].values()))["state"] == "unknown"
    assert run["deliveries"] == [{"state": "included", "recoveryRequired": True}]
    return recovered


def verify_supervisor(binary, helper):
    normal_dir = Path(tempfile.mkdtemp(prefix="codeswitch-supervisor-duplex-"))
    normal = run_json([binary, "run", helper, str(normal_dir)])
    observed = normal[-1]
    assert observed["exactEcho"] is True and observed["inputClosed"] is True
    assert observed["streamComplete"] is True and observed["stopReason"] == "processExited"
    assert observed["outputEvents"] > 0 and observed["contextState"] == "included"
    assert observed["contextRecoveryRequired"] is True and observed["actionState"] == "unknown"
    assert observed["projectWriters"] == 0 and observed["inferenceCalls"] == 0
    assert observed["providerRun"] is False
    normal_recovery = supervisor_recovery(binary, normal_dir)
    crash_dir = Path(tempfile.mkdtemp(prefix="codeswitch-supervisor-duplex-crash-"))
    process = subprocess.Popen([binary, "run", helper, str(crash_dir), "hold"],
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0)
    observations = []
    action_pid = None
    try:
        deadline = time.monotonic() + 20
        included = False
        while time.monotonic() < deadline:
            readable, _, _ = select.select([process.stdout], [], [], 0.25)
            if not readable:
                if process.poll() is not None:
                    raise RuntimeError("Supervisor fixture ended before inclusion crash boundary")
                continue
            line = process.stdout.readline()
            if not line:
                raise RuntimeError("Supervisor fixture closed its output")
            item = json.loads(line)
            observations.append(item)
            if item["state"] == "started":
                action_pid = item["fixtureProcessId"]
            if item["state"] == "contextIncluded":
                included = True
                break
        assert included and action_pid is not None
        process.kill()  # Exact owned coordinator; exercises watchdog without Drop.
        assert process.wait(timeout=5) == -9
        deadline = time.monotonic() + 4
        while exists(action_pid) and time.monotonic() < deadline:
            time.sleep(0.02)
        assert not exists(action_pid), "Supervisor fixture action survived coordinator SIGKILL"
        crash_recovery = supervisor_recovery(binary, crash_dir)
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)
        process.stdout.close()
        process.stderr.close()
    return {
        "scope": "Synthetic draft supervisor with duplex cat transport; no project writer or inference",
        "normal": {"directory": str(normal_dir), "observations": normal, "recovery": normal_recovery},
        "coordinatorSigkillAfterInclusion": {"directory": str(crash_dir), "observations": observations,
                                           "ownedActionStopped": True, "recovery": crash_recovery},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary")
    parser.add_argument("helper")
    parser.add_argument("--report", required=True)
    parser.add_argument("--supervisor-binary")
    args = parser.parse_args()
    binary = str(Path(args.binary).resolve(strict=True))
    helper = str(Path(args.helper).resolve(strict=True))
    normal_dir = Path(tempfile.mkdtemp(prefix="codeswitch-dispatch-normal-"))
    normal = run_json([binary, "run", helper, str(normal_dir)])
    observed = normal[-1]
    assert observed["state"] == "observed" and observed["exactEcho"] is True
    assert observed["contextState"] == "included"
    assert observed["contextRecoveryRequired"] is True
    assert observed["actionState"] == "unknown" and observed["writerReleased"] is False
    assert observed["inferenceCalls"] == 0
    normal_recovery = verify_recovery(binary, normal_dir)

    crash_dir = Path(tempfile.mkdtemp(prefix="codeswitch-dispatch-crash-"))
    process = subprocess.Popen([binary, "run", helper, str(crash_dir), "hold"],
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0)
    started = None
    before_crash = []
    try:
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            readable, _, _ = select.select([process.stdout], [], [], 0.25)
            if not readable:
                if process.poll() is not None:
                    raise RuntimeError("Fixture ended before crash boundary")
                continue
            line = process.stdout.readline()
            if not line:
                raise RuntimeError("Fixture closed output before crash boundary")
            item = json.loads(line)
            before_crash.append(item)
            if item["state"] == "started":
                started = item
                break
        if started is None:
            raise RuntimeError("Fixture did not reach the observed-spawn crash boundary")
        process.kill()  # exact owned coordinator handle; SIGKILL, no destructor cleanup
        assert process.wait(timeout=5) == -9
        deadline = time.monotonic() + 4
        while exists(started["fixtureProcessId"]) and time.monotonic() < deadline:
            time.sleep(0.02)
        assert not exists(started["fixtureProcessId"]), "Fixture action survived coordinator SIGKILL"
        crash_recovery = verify_recovery(binary, crash_dir)
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)
        process.stdout.close()
        process.stderr.close()

    report = {
        "verifiedAt": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "scope": "Synthetic coordinator/context/runner integration; not native provider or full-app qualification",
        "inferenceCalls": 0,
        "normal": {"directory": str(normal_dir), "observations": normal, "recovery": normal_recovery},
        "coordinatorSigkill": {"directory": str(crash_dir), "observations": before_crash,
                               "ownedActionStopped": True, "recovery": crash_recovery},
        "limitations": ["Synthetic local repositories; managed APFS mount tested separately",
                        "No real provider, billing, containment, live stream or actual acknowledgment qualification",
                        "No writer released; effects intentionally remain unknown pending reconciliation"],
    }
    if args.supervisor_binary:
        supervisor_binary = str(Path(args.supervisor_binary).resolve(strict=True))
        report["supervisorDuplex"] = verify_supervisor(supervisor_binary, helper)
    Path(args.report).write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"passed": True, "report": str(Path(args.report).resolve()),
                      "normalExactEcho": True, "coordinatorSigkillRecovered": True, "inferenceCalls": 0}))


if __name__ == "__main__":
    main()
