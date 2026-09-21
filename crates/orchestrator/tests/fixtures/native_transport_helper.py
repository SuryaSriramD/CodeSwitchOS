#!/usr/bin/python3
"""Synthetic runner + native child for actual-pipe transport tests.

No provider binary, credentials, network, or model is used. This intentionally
controls acknowledgment order; it is NOT watchdog or containment qualification.
"""
import base64
import hashlib
import json
import os
import queue
import subprocess
import sys
import threading
import time


def provider():
    scenario = sys.argv[2]
    session = "11111111-1111-4111-8111-111111111111"

    def send(value):
        data = (json.dumps(value, ensure_ascii=False) + "\n").encode("utf-8")
        # Deliberately split a multi-byte character between child writes.
        cut = data.find("🦀".encode("utf-8"))
        if cut >= 0:
            os.write(1, data[:cut + 1])
            time.sleep(0.008)
            os.write(1, data[cut + 1:])
        else:
            os.write(1, data)

    for line in sys.stdin.buffer:
        value = json.loads(line)
        method = value.get("method")
        if method == "initialize":
            send({"id": value["id"], "result": {"userAgent": "synthetic codex"}})
        elif method == "initialized":
            pass
        elif method in ("thread/start", "thread/resume"):
            params = value["params"]
            send({"id": value["id"], "result": {"thread": {"id": session},
                  "cwd": params["cwd"], "model": params["model"], "modelProvider": "openai",
                  "approvalPolicy": "untrusted", "approvalsReviewer": "user",
                  "sandbox": {"type": "readOnly", "networkAccess": False}}})
        elif method == "turn/start":
            if len(sys.argv) > 3:
                # Optional synthetic-test marker proves the complete native turn
                # was consumed exactly once. The path belongs to the fixture.
                with open(sys.argv[3], "ab") as marker:
                    marker.write(hashlib.sha256(line).hexdigest().encode() + b"\n")
                # Fixture-owned exact input capture, used to verify production
                # context composition rather than only a UI or queued manifest.
                with open(sys.argv[3] + ".input.jsonl", "ab") as capture:
                    capture.write(line)
            if scenario == "cancel_helper_failure":
                while True:
                    time.sleep(0.05)
            if scenario == "hang":
                while True:
                    time.sleep(0.05)
            if scenario == "truncated":
                os.write(1, b'{"method":"turn/started"')
                return
            if scenario == "malformed":
                os.write(1, b'{malformed}\n')
                return
            text = value["params"]["input"][0]["text"]
            digest = hashlib.sha256(text.encode()).hexdigest()
            send({"id": value["id"], "result": {"turn": {"id": "native-turn", "status": "inProgress"}}})
            if scenario.startswith("persistent_completion_"):
                # The real packaged runner owns this synthetic child. Acceptance
                # and full input delivery can be observed before the test releases
                # the completion barrier; this branch never exits voluntarily.
                if scenario.endswith("_pending"):
                    command = "echo synthetic pending completion"
                    send({"method": "item/started", "params": {
                        "threadId": session, "turnId": "native-turn", "item": {
                            "id": "completion-tool", "type": "commandExecution",
                            "command": command, "cwd": os.getcwd()}}})
                    send({"id": "completion-request", "method": "item/commandExecution/requestApproval", "params": {
                        "threadId": session, "turnId": "native-turn", "itemId": "completion-tool",
                        "startedAtMs": 100, "command": command, "cwd": os.getcwd(),
                        "approvalId": "synthetic-completion-callback"}})
                while not os.path.exists(sys.argv[3] + ".complete"):
                    time.sleep(0.005)
                status = scenario.removeprefix("persistent_completion_")
                if status == "pending":
                    status = "completed"
                send({"method": "turn/completed", "params": {
                    "threadId": session, "turn": {"id": "native-turn", "status": status}}})
                # Any later native stdin is actual post-completion input, not a
                # fabricated receipt. EOF also leaves the child alive until Stop.
                for raw_reply in sys.stdin.buffer:
                    with open(sys.argv[3] + ".after-completion-input", "ab") as witness:
                        witness.write(raw_reply)
                while True:
                    time.sleep(0.05)
            if scenario.startswith("worker_context_owner"):
                marker_path = sys.argv[3]
                while not os.path.exists(marker_path + ".read-ready"):
                    time.sleep(0.005)

                def start_read(number, tool, arguments):
                    call = "worker-read-" + str(number)
                    item = {"id": call, "type": "dynamicToolCall", "tool": tool,
                            "namespace": None, "arguments": arguments, "status": "inProgress",
                            "contentItems": None, "success": None, "durationMs": None}
                    send({"method": "item/started", "params": {
                        "threadId": session, "turnId": "native-turn", "item": item}})
                    send({"id": 9100 + number, "method": "item/tool/call", "params": {
                        "threadId": session, "turnId": "native-turn", "callId": call,
                        "namespace": None, "tool": tool, "arguments": arguments}})
                    return item

                def read_reply(number):
                    raw = sys.stdin.buffer.readline()
                    if not raw:
                        return None
                    reply = json.loads(raw)
                    assert reply["id"] == 9100 + number
                    assert reply["result"]["success"] is True
                    with open(marker_path + ".context-reply", "ab") as witness:
                        witness.write(raw)
                    content = reply["result"]["contentItems"]
                    assert len(content) == 1 and content[0]["type"] == "inputText"
                    return reply, json.loads(content[0]["text"])

                def finish_read(number, item, reply):
                    item = dict(item, status="completed", success=True,
                                contentItems=reply["result"]["contentItems"])
                    send({"method": "item/completed", "params": {
                        "threadId": session, "turnId": "native-turn", "item": item}})
                    send({"method": "serverRequest/resolved", "params": {
                        "threadId": session, "requestId": 9100 + number}})

                snapshot_item = start_read(1, "codeswitch_worker_team_snapshot", {})
                received = read_reply(1)
                if received is None:
                    return
                snapshot_reply, snapshot = received
                result = snapshot["result"]
                assert result["entries"]
                selected = result["entries"][-1]
                # Request the dependent detail before the first native Completed.
                # Only the original exact pipe-write receipt activates its handle.
                detail_item = start_read(2, "codeswitch_worker_evidence_read", {
                    "snapshotId": result["snapshotId"], "sequence": selected["sequence"],
                    "updateId": selected["updateId"]})
                received = read_reply(2)
                if received is None:
                    return
                detail_reply, detail = received
                assert detail["result"]["source"] == selected["source"]
                finish_read(1, snapshot_item, snapshot_reply)
                finish_read(2, detail_item, detail_reply)
                if scenario.endswith("_pages"):
                    assert result["nextCursor"] is not None
                    with open(marker_path + ".detail-seen", "wb") as witness:
                        witness.write(b"same child read original snapshot detail")
                    while not os.path.exists(marker_path + ".read-refresh-ready"):
                        time.sleep(0.005)
                    older_item = start_read(3, "codeswitch_worker_team_snapshot", {
                        "cursor": result["nextCursor"]})
                    received = read_reply(3)
                    if received is None:
                        return
                    older_reply, older = received
                    assert older["result"]["capturedQueueHead"] == result["capturedQueueHead"]
                    assert older["result"]["queueUpper"] < result["queueLower"]
                    finish_read(3, older_item, older_reply)
                    fresh_item = start_read(4, "codeswitch_worker_team_snapshot", {})
                    received = read_reply(4)
                    if received is None:
                        return
                    fresh_reply, fresh = received
                    assert fresh["result"]["capturedQueueHead"] > result["capturedQueueHead"]
                    finish_read(4, fresh_item, fresh_reply)
                send({"method": "turn/completed", "params": {
                    "threadId": session, "turn": {"id": "native-turn", "status": "completed"}}})
                return
            if scenario.startswith("worker_input_owner"):
                count = 2 if scenario.endswith("_two") else 1
                question = {"id": "direction", "header": "Direction",
                            "question": "Which synthetic direction should be retained?",
                            "isOther": False, "isSecret": False,
                            "options": [{"label": "Inspect", "description": "Review fixture evidence"},
                                        {"label": "Wait", "description": "Retain fixture work"}]}
                if scenario.endswith("_secret"):
                    question["isSecret"] = True
                if scenario.endswith("_large"):
                    question["options"] = [{"label": "Option " + str(i),
                                            "description": "x" * 1024} for i in range(8)]
                if scenario.endswith("_ambiguous"):
                    question["options"][1]["label"] = "Inspect"
                requests = []
                for index in range(count):
                    request_id = 9007199254740993 + index
                    requests.append(request_id)
                    params = {"threadId": session, "turnId": "native-turn",
                              "itemId": "input-item-" + str(index), "isBlocking": True,
                              "questions": [question, {"id": "notes", "header": "Notes",
                                "question": "Add exact synthetic notes", "isOther": True,
                                "isSecret": False, "options": None}]}
                    if scenario.endswith("_timeout"):
                        params["autoResolutionMs"] = 2000
                    send({"id": request_id, "method": "item/tool/requestUserInput", "params": params})

                def resolve_input():
                    while not os.path.exists(sys.argv[3] + ".resolve-input"):
                        time.sleep(0.005)
                    send({"method": "serverRequest/resolved", "params": {
                        "threadId": session, "requestId": requests[0]}})
                    with open(sys.argv[3] + ".input-resolution-emitted", "wb") as witness:
                        witness.write(b"exact original request resolved")

                def exit_input():
                    while not os.path.exists(sys.argv[3] + ".exit-input"):
                        time.sleep(0.005)
                    with open(sys.argv[3] + ".input-exit-emitted", "wb") as witness:
                        witness.write(b"original synthetic child exited without reply")
                    os._exit(0)

                if scenario.endswith("_resolved"):
                    threading.Thread(target=resolve_input, daemon=True).start()
                if scenario.endswith("_exit"):
                    threading.Thread(target=exit_input, daemon=True).start()
                received = set()
                for raw_reply in sys.stdin.buffer:
                    reply = json.loads(raw_reply)
                    assert reply["id"] in requests and reply["id"] not in received
                    assert set(reply["result"]["answers"]) == {"direction", "notes"}
                    received.add(reply["id"])
                    with open(sys.argv[3] + ".input-reply", "ab") as witness:
                        witness.write(raw_reply)
                    send({"method": "serverRequest/resolved", "params": {
                        "threadId": session, "requestId": reply["id"]}})
                    if len(received) == count:
                        send({"method": "item/agentMessage/delta", "params": {
                            "threadId": session, "turnId": "native-turn", "itemId": "message",
                            "delta": "Original synthetic turn continued after explicit User input"}})
                        send({"method": "turn/completed", "params": {
                            "threadId": session, "turn": {"id": "native-turn", "status": "completed"}}})
                        return
                return
            if scenario == "accepted_hang":
                while True:
                    time.sleep(0.05)
            if scenario.startswith("input_request"):
                question = {"id": "direction", "header": "Direction",
                            "question": "Which fixture direction should be reviewed?",
                            "isOther": True, "isSecret": False,
                            "options": [{"label": "Inspect", "description": "Review the evidence"},
                                        {"label": "Wait", "description": "Retain the current work"}]}
                if scenario == "input_request_sensitive":
                    question["question"] = "api_key=fixturequestion0123456789"
                if scenario == "input_request_large":
                    question["options"] = [{"label": "Option " + str(i),
                                            "description": "x" * 1024} for i in range(8)]
                send({"id": "worker-input-87", "method": "item/tool/requestUserInput", "params": {
                    "threadId": session, "turnId": "native-turn", "itemId": "input-item",
                    "questions": [question], "isBlocking": True}})
                # This fixture records any actual answer. The managed owner is
                # expected to Stop; no answer or tool side effect is synthesized.
                for raw_reply in sys.stdin.buffer:
                    reply = json.loads(raw_reply)
                    if reply.get("id") == "worker-input-87":
                        with open(sys.argv[3] + ".input-reply", "ab") as marker:
                            marker.write(raw_reply)
                return
            if scenario.startswith("approval_transport"):
                command = "echo synthetic approval"
                cwd = os.getcwd()
                send({"method": "item/started", "params": {
                    "threadId": session, "turnId": "native-turn", "item": {
                        "id": "tool-approval", "type": "commandExecution",
                        "command": command, "cwd": cwd}}})
                send({"id": "request-87", "method": "item/commandExecution/requestApproval", "params": {
                    "threadId": session, "turnId": "native-turn", "itemId": "tool-approval",
                    "startedAtMs": 100, "command": command, "cwd": cwd,
                    "approvalId": "synthetic-callback"}})

                def invalidate():
                    while not os.path.exists("invalidate-approval"):
                        time.sleep(0.005)
                    if scenario.endswith("_item"):
                        send({"method": "item/completed", "params": {
                            "threadId": session, "turnId": "native-turn", "item": {
                                "id": "tool-approval", "type": "commandExecution", "status": "completed"}}})
                    elif scenario.endswith("_turn"):
                        send({"method": "turn/completed", "params": {
                            "threadId": session, "turn": {"id": "native-turn", "status": "completed"}}})
                    else:
                        send({"method": "serverRequest/resolved", "params": {
                            "threadId": session, "requestId": "request-87"}})
                    # Test-only barrier: the native lifecycle message has been
                    # flushed before a later managed tick may attempt a reply.
                    with open("approval-invalidation-emitted", "wb") as marker:
                        marker.write(b"native lifecycle emitted")

                if scenario != "approval_transport":
                    threading.Thread(target=invalidate, daemon=True).start()
                for raw_reply in sys.stdin.buffer:
                    reply = json.loads(raw_reply)
                    with open("approval-replies.jsonl", "ab") as marker:
                        marker.write(raw_reply)
                    if reply.get("id") == "request-87":
                        if reply.get("result", {}).get("decision") == "accept":
                            with open("approval-tool-effect", "wb") as marker:
                                marker.write(b"synthetic tool executed")
                        send({"method": "serverRequest/resolved", "params": {
                            "threadId": session, "requestId": "request-87"}})
                        send({"method": "turn/completed", "params": {
                            "threadId": session, "turn": {"id": "native-turn", "status": "completed"}}})
                        return
                return
            if scenario == "approval":
                for fragment in ("private-delta-left-fragment", "private-delta-right-fragment"):
                    send({"method": "item/agentMessage/delta", "params": {
                        "threadId": session, "turnId": "native-turn", "itemId": "message",
                        "delta": fragment}})
                os.write(2, b"private-stderr-left-fragment")
                time.sleep(0.008)
                os.write(2, b"private-stderr-right-fragment")
                # These known-pattern secrets are deliberately synthetic. They
                # must be redacted from stored approval details.
                command = "printf awaiting-review; api_key=fixturecommand0123456789"
                cwd = os.getcwd()
                send({"method": "item/started", "params": {
                    "threadId": session, "turnId": "native-turn", "item": {
                        "id": "tool-approval", "type": "commandExecution",
                        "command": command, "cwd": cwd}}})
                send({"id": 87, "method": "item/commandExecution/requestApproval", "params": {
                    "threadId": session, "turnId": "native-turn", "itemId": "tool-approval",
                    "startedAtMs": 100, "command": command, "cwd": cwd,
                    "approvalId": "synthetic-callback", "reason": "api_key=fixtureapproval0123456789"}})
                # No effect exists until an actual acceptance reaches native
                # stdin. All files here belong to the synthetic fixture.
                for raw_reply in sys.stdin.buffer:
                    reply = json.loads(raw_reply)
                    if reply.get("id") == 87:
                        with open(sys.argv[3] + ".approval-reply", "ab") as marker:
                            marker.write(raw_reply)
                        if reply.get("result", {}).get("decision") in ("accept", "acceptForSession"):
                            with open(sys.argv[3] + ".tool-effect", "wb") as marker:
                                marker.write(b"synthetic tool executed")
                        return
                return
            send({"method": "item/agentMessage/delta", "params": {
                "threadId": session, "turnId": "native-turn", "itemId": "message",
                "delta": "🦀 " + digest}})
            os.write(2, b"stderr is not a JSON protocol frame\n")
            send({"method": "turn/completed", "params": {
                "threadId": session, "turn": {"id": "native-turn", "status": "completed"}}})
            return


def helper():
    start = json.loads(sys.stdin.buffer.readline())
    assert start["type"] == "start"
    launch = start["launch"]
    command = launch["command"]
    binding = launch["binding"]
    scenario = command["arguments"][-1]
    if scenario == "withhold_started":
        # Fresh-attachment fixture: no native child or output exists, regardless
        # of scheduling. Exit when RunnerClient Drop closes the control pipe.
        for _ in sys.stdin.buffer:
            pass
        return
    child = subprocess.Popen([command["program"]] + command["arguments"],
                             cwd=command["workingDirectory"], env=command["environment"],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    lock = threading.RLock()
    counts = {"sequence": 0, "stdout": 0, "stderr": 0, "input": 0}
    captures = {"stdout": bytearray(), "stderr": bytearray()}
    acknowledgments = queue.Queue(maxsize=32)
    stopped = threading.Event()
    ack_stop = threading.Event()
    turn_submitted = threading.Event()
    reply_submitted = threading.Event()

    def emit(value):
        with lock:
            sys.stdout.write(json.dumps(value) + "\n")
            sys.stdout.flush()

    emit({"type": "started", "binding": binding, "processId": child.pid})

    def event(kind, **fields):
        with lock:
            counts["sequence"] += 1
            emit(dict(type=kind, binding=binding, sequence=counts["sequence"], **fields))

    def reader(pipe, stream):
        while True:
            # Seven-byte reads exercise arbitrary transport frame boundaries.
            data = os.read(pipe.fileno(), 7)
            if not data:
                break
            with lock:
                remaining = launch["policy"]["maxOutputBytes"] - sum(map(len, captures.values()))
                captures[stream].extend(data[:max(remaining, 0)])
                counts[stream] += len(data)
                event("output", stream=stream, bytesBase64=base64.b64encode(data).decode())

    def flush_receipts(defer_turn=False):
        with lock:
            if defer_turn and scenario == "normal" and turn_submitted.is_set():
                return
            if defer_turn and scenario.startswith("approval_transport"):
                if reply_submitted.is_set():
                    # Drain actual resolution/completion before reply receipts.
                    return
                if turn_submitted.is_set() and not os.path.exists(
                        os.path.join(command["workingDirectory"], "allow-turn-receipt")):
                    # Test-controlled Busy boundary; no timing assumption.
                    return
            while True:
                try:
                    sequence, count = acknowledgments.get_nowait()
                except queue.Empty:
                    break
                event("inputWritten", controlSequence=sequence, byteCount=count)

    def ack_worker():
        while not ack_stop.wait(0.35 if scenario == "backpressure" else 0.10):
            # In the early-acceptance scenario, keep the final turn receipt until
            # child stdout is drained below. Earlier handshake receipts still run.
            flush_receipts(defer_turn=True)

    def control():
        native_buffer = bytearray()
        try:
            for raw in sys.stdin.buffer:
                frame = json.loads(raw)
                if frame["type"] == "input":
                    data = base64.b64decode(frame["bytesBase64"])
                    native_buffer.extend(data)
                    if native_buffer.endswith(b"\n"):
                        native_frame = json.loads(native_buffer)
                        if native_frame.get("method") == "turn/start":
                            with lock:
                                turn_submitted.set()
                        elif native_frame.get("id") == "request-87" and "result" in native_frame:
                            with lock:
                                reply_submitted.set()
                        native_buffer.clear()
                    child.stdin.write(data)
                    child.stdin.flush()
                    with lock:
                        counts["input"] += len(data)
                    acknowledgments.put((frame["sequence"], len(data)))
                elif frame["type"] == "stop":
                    stopped.set()
                    child.terminate()
                    return
            stopped.set()
            child.terminate()
        except (BrokenPipeError, ProcessLookupError):
            pass

    readers = [threading.Thread(target=reader, args=(child.stdout, "stdout")),
               threading.Thread(target=reader, args=(child.stderr, "stderr"))]
    for thread in readers:
        thread.start()
    controller = threading.Thread(target=control, daemon=True)
    controller.start()
    acker = threading.Thread(target=ack_worker)
    acker.start()
    try:
        status = child.wait(timeout=10)
        for thread in readers:
            thread.join(timeout=2)
            assert not thread.is_alive()
        ack_stop.set()
        acker.join(timeout=1)
        flush_receipts()
        if scenario == "cancel_helper_failure":
            # The child has stopped and all output readers have joined, but the
            # helper deliberately exits without a terminal protocol result.
            # Exercise observation failure after the transport is already fenced.
            os._exit(2)
        discarded = counts["stdout"] + counts["stderr"] - sum(map(len, captures.values()))
        emit({"type": "terminal", "observation": {
            "binding": binding, "reason": "stopRequested" if stopped.is_set() else "processExited",
            "processId": child.pid, "exitCode": status if status >= 0 else None,
            "signal": -status if status < 0 else None, "effectOutcome": "unknown",
            "cleanup": "processGroupStopCompleted", "descendantQuiescenceVerified": False,
            "workspaceReconciled": False, "stream": {"lastSequence": counts["sequence"],
                "stdoutBytes": counts["stdout"], "stderrBytes": counts["stderr"],
                "inputBytes": counts["input"], "inputClosed": False, "complete": True},
            "output": {"stdoutBase64": base64.b64encode(captures["stdout"]).decode(),
                "stderrBase64": base64.b64encode(captures["stderr"]).decode(),
                "discardedBytes": discarded, "captureComplete": discarded == 0}}})
    finally:
        ack_stop.set()
        if child.poll() is None:
            child.kill()
            child.wait(timeout=2)
    # Child is reaped, readers/ack worker joined, and terminal output flushed.
    # The daemon control reader may still block on its inherited stdin. Avoid
    # Python interpreter shutdown trying to acquire that buffered-reader lock.
    os._exit(0)


if len(sys.argv) > 1 and sys.argv[1] == "provider":
    provider()
else:
    helper()
