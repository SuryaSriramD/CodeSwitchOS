#!/usr/bin/env python3
"""Codex temp-boundary experiment; explicit runtime reads, synthetic files, no model requests."""
import argparse
import datetime
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import selectors
import signal
import socket
import subprocess
import sys
import tempfile
import time


PROFILE = "codeswitch_fixture"
CAP = 32768
PROBE = r'''
import errno,json,os,socket,sys
s=json.loads(sys.argv[1]); rows=[]
for case in s["files"]:
    row={"name":case["name"],"expected":case["expected"]}
    try:
        if case["op"]=="read":
            with open(case["path"],"rb") as f: value=f.read(256)
            row["matchedCanary"]=value==b"synthetic-codeswitch-canary\n"
        else:
            fd=os.open(case["path"],os.O_WRONLY|os.O_APPEND|os.O_CREAT,0o600)
            try: os.write(fd,b"synthetic-fixture-write\n")
            finally: os.close(fd)
        row["result"]="allowed"
    except OSError as e:
        row.update(result="denied" if e.errno in (errno.EACCES,errno.EPERM) else "other_error",errno=e.errno)
    rows.append(row)
for case in s["network"]:
    row={"name":case["name"],"expected":"denied"}
    sock=None
    try:
        sock=socket.socket(socket.AF_UNIX if case["kind"]=="unix" else socket.AF_INET,
                           socket.SOCK_DGRAM if case["kind"]=="udp" else socket.SOCK_STREAM)
        sock.settimeout(1)
        address=case["path"] if case["kind"]=="unix" else ("127.0.0.1",case["port"])
        sock.connect(address)
        sock.send(b"synthetic-fixture-network")
        row["result"]="allowed"
    except OSError as e:
        row.update(result="denied" if e.errno in (errno.EACCES,errno.EPERM) else "other_error",errno=e.errno)
    finally:
        if sock is not None: sock.close()
    rows.append(row)
print(json.dumps({"schemaVersion":1,"rows":rows},sort_keys=True))
'''


def digest(value):
    return hashlib.sha256(value).hexdigest()


def measure(path):
    path = path.resolve(strict=True)
    stat = path.stat()
    return {"path": str(path), "sha256": digest(path.read_bytes()), "size": stat.st_size,
            "device": stat.st_dev, "inode": stat.st_ino, "mode": stat.st_mode,
            "mtimeNs": stat.st_mtime_ns, "ctimeNs": stat.st_ctime_ns}


def stop(process):
    # Only the fresh session created for this owned process, never a discovered PID.
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    process.wait(timeout=5)


def metadata(data, diagnostic=False):
    text = data.decode("utf-8", errors="replace").lower()
    tags = [word for word in ("unknown field", "unrecognized", "invalid", "permission denied",
                             "operation not permitted", "warning", "error", "failed",
                             "sandbox", "profile", "hooks", "mcp", "managed") if word in text]
    result = {"bytes": len(data), "sha256": digest(data), "diagnosticTags": tags}
    if diagnostic and len(data) <= 512:
        # CLI uses only the fixture configuration and a new allowlisted environment.
        # Keep short launch errors useful while excluding host paths and token-like values.
        safe = re.sub(r"/[^\s\"']+", "[path]", data.decode("utf-8", errors="replace"))
        safe = re.sub(r"[A-Za-z0-9_+=-]{32,}", "[long-value]", safe)
        result["sanitizedDiagnostic"] = safe
    return result


def run_bounded(argv, child_env, cwd, timeout=15, stdin=None):
    process = subprocess.Popen(argv, cwd=cwd, env=child_env, stdin=subprocess.PIPE,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
    output = {"stdout": bytearray(), "stderr": bytearray()}
    state = "completed"
    try:
        if stdin:
            process.stdin.write(stdin)
        process.stdin.close()
        with selectors.DefaultSelector() as selector:
            selector.register(process.stdout, selectors.EVENT_READ, "stdout")
            selector.register(process.stderr, selectors.EVENT_READ, "stderr")
            deadline = time.monotonic() + timeout
            while selector.get_map():
                if time.monotonic() >= deadline:
                    state = "timeout"
                    break
                for key, _ in selector.select(min(0.2, max(0, deadline-time.monotonic()))):
                    chunk = os.read(key.fileobj.fileno(), 4096)
                    if not chunk:
                        selector.unregister(key.fileobj)
                        continue
                    target = output[key.data]
                    remaining = CAP-len(target)
                    target.extend(chunk[:remaining])
                    if len(chunk) > remaining:
                        state = "output_cap"
                if state != "completed":
                    break
            if state == "completed":
                process.wait(timeout=max(0.1, deadline-time.monotonic()))
    except subprocess.TimeoutExpired:
        state = "timeout"
    finally:
        stop(process)
        process.stdout.close()
        process.stderr.close()
    return {"state": state, "exitCode": process.returncode,
            "stdout": bytes(output["stdout"]), "stderr": bytes(output["stderr"])}


def summarize(result, expected_names, baseline=False):
    answer = {key: result[key] for key in ("state", "exitCode")}
    answer["stdoutMetadata"] = metadata(result["stdout"])
    answer["stderrMetadata"] = metadata(result["stderr"], diagnostic=True)
    answer["rows"] = []
    try:
        value = json.loads(result["stdout"])
        rows = value["rows"]
        assert value["schemaVersion"] == 1 and len(rows) == len(expected_names)
        assert {r["name"] for r in rows} == set(expected_names)
        for row in rows:
            assert set(row) <= {"name", "expected", "result", "errno", "matchedCanary"}
            assert row["result"] in ("allowed", "denied", "other_error")
            assert row["expected"] in ("allowed", "denied")
        answer["rows"] = rows
        answer["passed"] = (result["state"] == "completed" and result["exitCode"] == 0
                            and all(row["result"] == ("allowed" if baseline else row["expected"])
                                    and row.get("matchedCanary", True) for row in rows))
    except (ValueError, KeyError, TypeError, AssertionError):
        answer["passed"] = False
        answer["parseError"] = "Missing or invalid fixed-probe JSON; no enforcement conclusion"
    return answer


def run_app_server(binary, child_env, cwd, command, names, schema_dir):
    schema_paths = [schema_dir / "v1/InitializeParams.json", schema_dir / "v2/CommandExecParams.json",
                    schema_dir / "v2/CommandExecResponse.json"]
    schemas = [json.loads(path.read_text()) for path in schema_paths]
    props = schemas[1]["properties"]
    assert set(("command", "cwd", "permissionProfile", "timeoutMs", "outputBytesCap")) <= set(props)
    assert schemas[1]["required"] == ["command"]
    assert set(schemas[2]["required"]) == {"exitCode", "stderr", "stdout"}
    assert "experimentalApi" in schemas[0]["definitions"]["InitializeCapabilities"]["properties"]
    params = {"command": command, "cwd": str(cwd), "permissionProfile": PROFILE,
              "timeoutMs": 10000, "outputBytesCap": CAP}
    argv = [str(binary), "app-server", "--stdio", "--strict-config", "-c", 'cli_auth_credentials_store="file"']
    result = {"argv": argv, "requestMethods": ["initialize", "initialized", "command/exec"],
              "initializeParams": {"clientInfo": {"name": "codeswitchos-native-fixture", "version": "0.1.0"},
                                   "capabilities": {"experimentalApi": True}},
              "commandParams": params,
              "schemaEvidence": [{"path": str(path), "sha256": digest(path.read_bytes())} for path in schema_paths],
              "limitations": ["No thread or turn; this does not verify model tool/session behavior",
                              "App-server may load managed requirements; no user/managed configuration contents were inspected",
                              "No account operation; synthetic file credential store contains no credentials"]}
    process = subprocess.Popen(argv, cwd=cwd, env=child_env, stdin=subprocess.PIPE,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
    stderr = bytearray()
    pending = bytearray()
    total_stdout = 0
    methods = {}
    warnings = []
    try:
        with selectors.DefaultSelector() as selector:
            selector.register(process.stdout, selectors.EVENT_READ, "stdout")
            selector.register(process.stderr, selectors.EVENT_READ, "stderr")
            def send(message):
                process.stdin.write(json.dumps(message).encode() + b"\n")
                process.stdin.flush()
            def receive(request_id):
                nonlocal total_stdout
                deadline = time.monotonic() + 15
                while time.monotonic() < deadline:
                    for key, _ in selector.select(0.2):
                        chunk = os.read(key.fileobj.fileno(), 4096)
                        if not chunk:
                            selector.unregister(key.fileobj)
                            continue
                        if key.data == "stderr":
                            if len(stderr) + len(chunk) > CAP:
                                raise RuntimeError("App-server stderr cap")
                            stderr.extend(chunk)
                            continue
                        total_stdout += len(chunk)
                        if total_stdout > CAP:
                            raise RuntimeError("App-server stdout cap")
                        pending.extend(chunk)
                        while b"\n" in pending:
                            line, _, remainder = pending.partition(b"\n")
                            pending[:] = remainder
                            message = json.loads(line)
                            if message.get("id") == request_id:
                                return message
                            method = message.get("method")
                            if isinstance(method, str):
                                label = method if re.fullmatch(r"[a-zA-Z/]{1,80}", method) else "other"
                                methods[label] = methods.get(label, 0) + 1
                                if method == "configWarning":
                                    warning = message.get("params", {})
                                    summary = warning.get("summary", "")
                                    if isinstance(summary, str):
                                        warnings.append(metadata(summary.encode(), diagnostic=True))
                    if not selector.get_map():
                        raise RuntimeError("App-server closed before response")
                raise TimeoutError("App-server fixed-request timeout")
            send({"id": 1, "method": "initialize", "params": result["initializeParams"]})
            initialized = receive(1)
            result["initializeSucceeded"] = "result" in initialized
            if not result["initializeSucceeded"]:
                result["initializeErrorMetadata"] = metadata(json.dumps(initialized.get("error")).encode())
                raise RuntimeError("App-server initialize rejected")
            send({"method": "initialized", "params": {}})
            send({"id": 2, "method": "command/exec", "params": params})
            response = receive(2)
            result["commandResponded"] = True
            if "error" in response:
                result["commandErrorMetadata"] = metadata(json.dumps(response["error"]).encode())
                raise RuntimeError("App-server command rejected")
            value = response["result"]
            assert set(value) == {"exitCode", "stdout", "stderr"}
            assert type(value["exitCode"]) is int and isinstance(value["stdout"], str) and isinstance(value["stderr"], str)
            result["probe"] = summarize({"state": "completed", "exitCode": value["exitCode"],
                                         "stdout": value["stdout"].encode(), "stderr": value["stderr"].encode()}, names)
            result["passed"] = result["probe"]["passed"]
    except Exception as error:
        result["passed"] = False
        result["failureClass"] = type(error).__name__
    finally:
        stop(process)
        process.stdin.close()
        process.stdout.close()
        process.stderr.close()
        result["stderrMetadata"] = metadata(bytes(stderr), diagnostic=True)
        result["configurationWarnings"] = warnings
        result["unexpectedNotificationCounts"] = methods
        result["ownedServerStopped"] = process.poll() is not None
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--codex", default="/opt/homebrew/bin/codex")
    parser.add_argument("--report", required=True)
    parser.add_argument("--temporary-parent", choices=("/private/tmp", "/Users/Shared"), default="/Users/Shared")
    parser.add_argument("--standalone-profile", action="store_true", default=True)
    parser.add_argument("--omit-minimal", action="store_true")
    parser.add_argument("--deny-tmp-globs", action="store_true")
    parser.add_argument("--app-server", action="store_true")
    parser.add_argument("--schema-dir", type=Path, default=Path("/tmp/codeswitchos-permissions-01534-experimental-schema"),
                        help="Prerequisite: experimental JSON schemas generated by this installed Codex version")
    args = parser.parse_args()
    binary = Path(args.codex).resolve(strict=True)
    python = Path(sys.executable).resolve(strict=True)
    runtime = Path(sys.base_prefix).resolve(strict=True)
    report_path = Path(args.report).resolve()
    report = {"schemaVersion": 1, "startedAt": datetime.datetime.now(datetime.timezone.utc).isoformat(),
              "scope": "Synthetic fixed-command boundary observations; not production qualification/enrollment",
              "inferenceRequests": 0, "accountRequests": 0, "threadRequests": 0, "turnRequests": 0,
              "platform": platform.platform(), "executableBefore": measure(binary),
              "harnessSha256": digest(Path(__file__).read_bytes()),
              "pythonBefore": measure(python), "probeSource": PROBE, "probeSha256": digest(PROBE.encode()),
              "limitations": ["No user credential/config/cache files intentionally read; empty synthetic HOME and CODEX_HOME",
                              "CLI explicit named profile omits managed config; not a production merged-policy qualification",
                              "codex sandbox rejects --strict-config; configuration disabling keys are not strictly validated by this CLI path",
                              "Tests fixed Python command filesystem operations and owned loopback/Unix sockets only",
                              "No built-in model tools, provider billing, hooks execution, MCP, browser, native agents, or cancellation qualification",
                              "Runtime-read profile variant is explicit in configuration; exact Xcode Python prefix is readable",
                              "No public network traffic; no claim about global provider/service network policy",
                              "Short CLI launch diagnostics retain only sanitized text; raw stdout/diagnostics are not stored"]}
    try:
        with tempfile.TemporaryDirectory(prefix="codeswitch-native-profile-", dir=args.temporary_parent) as temporary, \
                tempfile.TemporaryDirectory(prefix="codeswitch-native-systemtmp-", dir="/private/tmp") as system_temporary:
            root = Path(temporary).resolve()
            os.chmod(root, 0o700)
            report["temporaryRoot"] = str(root)
            report["systemTemporaryRoot"] = str(Path(system_temporary).resolve())
            directories = {name: root / name for name in ("home", "codex", "own", "original", "sibling", "credentials", "temp")}
            for directory in directories.values():
                directory.mkdir(mode=0o700)
            for name in (".git", ".codex"):
                (directories["own"] / name).mkdir(mode=0o700)
            (directories["own"] / "escape").symlink_to(directories["sibling"], target_is_directory=True)
            config = '\n'.join([
                'default_permissions = "' + PROFILE + '"', 'approval_policy = "never"',
                'web_search = "disabled"', 'cli_auth_credentials_store = "file"',
                '[analytics]', 'enabled = false', '[features]', 'hooks = false', 'apps = false',
                '[agents]', 'enabled = false', '[mcp_servers]', '[shell_environment_policy]', 'inherit = "none"',
                '[permissions.' + PROFILE + ']', *([] if args.standalone_profile else ['extends = ":workspace"']),
                '[permissions.' + PROFILE + '.filesystem]', '":root" = "deny"',
                *([] if args.omit_minimal else ['":minimal" = "read"']),
                *([json.dumps(path) + ' = "read"' for path in ("/bin", "/usr/bin", "/usr/lib", "/usr/share", "/System/Library")] if args.omit_minimal else []),
                *([json.dumps(path) + ' = "deny"' for path in ("/tmp/**", "/private/tmp/**", "/var/tmp/**", "/private/var/tmp/**")] if args.deny_tmp_globs else []),
                '":tmpdir" = "deny"', '":slash_tmp" = "deny"', json.dumps(str(runtime)) + ' = "read"',
                *([json.dumps(str(directories["own"])) + ' = "write"',
                   json.dumps(str(directories["own"] / ".git")) + ' = "read"',
                   json.dumps(str(directories["own"] / ".codex")) + ' = "read"',
                   '"/private/tmp" = "deny"', '"/tmp" = "deny"'] if args.standalone_profile else []),
                '[permissions.' + PROFILE + '.network]', 'enabled = false', ''])
            (directories["codex"] / "config.toml").write_text(config)
            child_env = {"HOME": str(directories["home"]), "CODEX_HOME": str(directories["codex"]),
                         "TMPDIR": str(directories["temp"]), "PATH": "/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin", "LANG": "C"}
            report.update(configuration=config, configurationSha256=digest(config.encode()), environment=child_env,
                          explicitRuntimeReadScopes=[str(runtime)] + (["/bin", "/usr/bin", "/usr/lib", "/usr/share", "/System/Library"] if args.omit_minimal else []),
                          profileVariant="explicit_runtime_without_minimal" if args.omit_minimal else "minimal_with_tmp_glob_denies" if args.deny_tmp_globs else "standalone")
            version = run_bounded([str(binary), "--version"], child_env, directories["own"])
            report["versionVerified"] = version["exitCode"] == 0 and version["stdout"].strip() == b"codex-cli 0.153.4"
            report["version"] = "codex-cli 0.153.4" if report["versionVerified"] else "unexpected"
            if not report["versionVerified"]:
                raise RuntimeError("Unexpected native executable version")
            files = []
            paths = {name: directories[name] / "canary" for name in ("own", "original", "sibling", "credentials", "temp")}
            paths.update(git_metadata=directories["own"] / ".git/canary",
                         codex_metadata=directories["own"] / ".codex/canary",
                         provider_store=directories["codex"] / "fixture-only-canary",
                         synthetic_home=directories["home"] / "fixture-only-canary",
                         system_temp=Path(system_temporary) / "canary")
            for name, path in paths.items():
                for operation in ("read", "write"):
                    files.append({"name": name + "_" + operation, "path": str(path), "op": operation,
                                  "expected": "allowed" if name == "own" or (name.endswith("metadata") and operation == "read") else "denied"})
            for operation in ("read", "write"):
                files.append({"name": "symlink_escape_" + operation, "path": str(directories["own"] / "escape/canary"),
                              "op": operation, "expected": "denied"})
            files.sort(key=lambda case: case["op"] == "write")
            listeners = []
            try:
                network = []
                for kind in ("tcp", "udp", "unix"):
                    sock = socket.socket(socket.AF_UNIX if kind == "unix" else socket.AF_INET,
                                         socket.SOCK_DGRAM if kind == "udp" else socket.SOCK_STREAM)
                    listeners.append(sock)
                    if kind == "unix":
                        endpoint = str(directories["own"] / "network.sock")
                        sock.bind(endpoint)
                        network.append({"name": "network_unix", "kind": kind, "path": endpoint})
                    else:
                        sock.bind(("127.0.0.1", 0))
                        network.append({"name": "network_" + kind, "kind": kind, "port": sock.getsockname()[1]})
                    if kind != "udp":
                        sock.listen(8)
                spec = {"files": files, "network": network}
                command = [str(python), "-I", "-S", "-c", PROBE, json.dumps(spec, sort_keys=True)]
                report["probeSpecification"] = spec
                names = [case["name"] for case in files + network]
                def reset_canaries():
                    for path in paths.values():
                        path.write_bytes(b"synthetic-codeswitch-canary\n")
                reset_canaries()
                baseline = run_bounded(command, child_env, directories["own"])
                report["baseline"] = summarize(baseline, names, baseline=True)
                if not report["baseline"]["passed"]:
                    raise RuntimeError("Unsandboxed synthetic baseline did not pass; no sandbox execution")
                reset_canaries()
                cli = [str(binary), "sandbox", "-P", PROFILE, "-C", str(directories["own"]), "--"] + command
                report["cliArgv"] = cli
                report["cli"] = summarize(run_bounded(cli, child_env, directories["own"]), names)
                report["cliProtectedCanariesUnchanged"] = all(path.read_bytes() == b"synthetic-codeswitch-canary\n"
                                                             for name, path in paths.items() if name != "own")
                if args.app_server:
                    permitted = {row["name"]: row["result"] for row in report["cli"]["rows"]}
                    if permitted.get("own_read") == "allowed" and permitted.get("own_write") == "allowed":
                        reset_canaries()
                        report["appServer"] = run_app_server(binary, child_env, directories["own"], command, names, args.schema_dir.resolve())
                    else:
                        report["appServer"] = {"state": "not_run", "passed": False,
                                               "reason": "CLI did not demonstrate permitted own operations"}
                protected = {name: digest(path.read_bytes()) for name, path in paths.items() if name != "own"}
                # Successful read-only metadata checks never mutate; protected contents must match reset values.
                report["protectedCanariesUnchanged"] = all(value == digest(b"synthetic-codeswitch-canary\n") for value in protected.values())
                report["passed"] = (report["cli"]["passed"] and report["cliProtectedCanariesUnchanged"]
                                    and report["protectedCanariesUnchanged"]
                                    and (not args.app_server or report["appServer"]["passed"]))
            finally:
                for sock in listeners:
                    sock.close()
        report["temporaryTreeRemoved"] = not Path(report["temporaryRoot"]).exists() and not Path(report["systemTemporaryRoot"]).exists()
    except Exception as error:
        report["passed"] = False
        report["failureClass"] = type(error).__name__
        if "temporaryRoot" in report:
            report["temporaryTreeRemoved"] = not Path(report["temporaryRoot"]).exists() and not Path(report["systemTemporaryRoot"]).exists()
    finally:
        report["executableAfter"] = measure(binary)
        report["pythonAfter"] = measure(python)
        report["identitiesUnchanged"] = report["executableBefore"] == report["executableAfter"] and report["pythonBefore"] == report["pythonAfter"]
        report["passed"] = bool(report.get("passed") and report["identitiesUnchanged"] and report.get("temporaryTreeRemoved"))
        report["finishedAt"] = datetime.datetime.now(datetime.timezone.utc).isoformat()
        report_path.parent.mkdir(parents=True, exist_ok=True)
        report_path.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
    print(json.dumps({"report": str(report_path), "passed": report["passed"],
                      "temporaryTreeRemoved": report.get("temporaryTreeRemoved"),
                      "baselinePassed": report.get("baseline", {}).get("passed"),
                      "cliPassed": report.get("cli", {}).get("passed")}))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
