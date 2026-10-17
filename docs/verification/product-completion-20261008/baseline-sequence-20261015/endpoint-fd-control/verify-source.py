#!/usr/bin/env python3
"""Source-only fixture comparison. Does not compile, launch or probe anything."""
from pathlib import Path
import hashlib
import json

base = Path(__file__).resolve().parent
manifest = json.loads((base / "manifest.json").read_text())
root = Path(manifest["repository"])
for entry in manifest["files"]:
    path = base / entry["path"]
    assert hashlib.sha256(path.read_bytes()).hexdigest() == entry["sha256"], str(path)
for entry in manifest["inputs"]:
    path = Path(entry["path"])
    if not path.is_absolute():
        path = root / path
    assert hashlib.sha256(path.read_bytes()).hexdigest() == entry["sha256"], str(path)
original = (root / "crates/providers/src/ordinary_endpoint_fileport_fixture.c").read_text()
control = (base / "fd-control-fixture.c").read_text()
original_probe = (root / "crates/providers/src/ordinary_endpoint_fileport_probe.c").read_text()
control_probe = (base / "fd-control-probe.c").read_text()

def section(text, start, end):
    a = text.index(start)
    return text[a:text.index(end, a)]

unchanged = []
for start, end in [
    ("static int same_socket(", "/* Fixed diagnostics"),
    ("/* Fixed diagnostics", "static int assigned_ipv4("),
    ("static int assigned_ipv4(", "static int stop_and_reap("),
    ("static int stop_and_reap(", "static int single_threaded("),
    ("static int single_threaded(", "/* All IPC waits"),
    ("/* All IPC waits", "static int fileport_child("),
]:
    control_end = end.replace("fileport_child", "fd_control_child")
    assert section(original, start, end) == section(control, start, control_end), start
    unchanged.append(start)
original_child = section(original, "static int fileport_child(", "static int spawn_child(")
control_child = section(control, "static int fd_control_child(", "static int spawn_child(")
assert original_child.replace("fileport_child", "fd_control_child") == control_child
unchanged.append("original child body apart from function name")
for start, end in [
    ("    uint32_t candidates[3]", "    if (mode == 1) {"),
    ("    result = 0;\n    for (int reuse = 0; reuse <= 1;", "done:"),
]:
    control_end = "    /* One checked release." if "mode == 1" in end else end
    assert section(original, start, end) == section(control, start, control_end), start
    unchanged.append(start)
assert section(original_probe, "#include", "int codeswitch_fileport_probe_parent(") == section(control_probe, "#include", "int codeswitch_fd_control_probe_parent(")
assert section(original_probe, "    posix_spawnattr_t attributes;", "    return result;\n}") == section(control_probe, "    posix_spawnattr_t attributes;", "    return result;\n}")
assert "#define CS_PROBE_WAIT_MS 3000" in control
assert "#define CS_PROBE_WAIT_MS 3000" in control_probe
assert "#define CS_PROBE_OUTER_MS (3 * CS_PROBE_WAIT_MS)" in control_probe
assert control.count("proc_pidfdinfo(") == 1
assert control.count("inspect_original_fd(transferred") == 2
for entry in manifest["files"]:
    if not entry["path"].endswith(".c"):
        continue
    path = base / entry["path"]
    text = path.read_text()
    assert "fileport" not in text and "mach_port_" not in text, str(path)
print(json.dumps({"sourceDigestsVerified": True, "unchangedSections": unchanged,
                  "portApisInControl": False, "compiled": False, "executed": False}, indent=2))
