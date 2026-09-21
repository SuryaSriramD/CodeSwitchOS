            if scenario.startswith("worker_input_transport"):
                # This is synthetic provider-side pipe evidence, not model
                # execution or an authorization to perform another tool action.
                with open("worker-input-turns.jsonl", "ab") as marker:
                    marker.write(line)
                request_id = 9007199254740993 if scenario.endswith("_numeric") else "worker-input-87"
                send({"id": request_id, "method": "item/tool/requestUserInput", "params": {
                    "threadId": session, "turnId": "native-turn", "itemId": "input-item",
                    "isBlocking": True, "questions": [
                        {"id": "direction", "header": "Direction", "question": "Which fixture direction?",
                         "isOther": False, "isSecret": False, "options": [
                             {"label": "Inspect", "description": "Review synthetic evidence"},
                             {"label": "Wait", "description": "Retain synthetic work"}]},
                        {"id": "notes", "header": "Notes", "question": "Add fixture notes",
                         "isOther": True, "isSecret": False, "options": None}]}})

                def invalidate_input():
                    while not os.path.exists("invalidate-input"):
                        time.sleep(0.005)
                    send({"method": "serverRequest/resolved", "params": {
                        "threadId": session, "requestId": request_id}})
                    with open("input-invalidation-emitted", "wb") as marker:
                        marker.write(b"original request resolved")

                if scenario == "worker_input_transport_resolved":
                    threading.Thread(target=invalidate_input, daemon=True).start()
                for raw_reply in sys.stdin.buffer:
                    reply = json.loads(raw_reply)
                    assert reply["id"] == request_id
                    assert set(reply["result"]["answers"]) == {"direction", "notes"}
                    with open("worker-input-replies.jsonl", "ab") as marker:
                        marker.write(raw_reply)
                    send({"method": "serverRequest/resolved", "params": {
                        "threadId": session, "requestId": request_id}})
                    if scenario == "worker_input_transport_late_stop":
                        # The helper holds the full actual input receipt until
                        # the test stops this original child and drains output.
                        while True:
                            time.sleep(0.005)
                    send({"method": "item/agentMessage/delta", "params": {
                        "threadId": session, "turnId": "native-turn", "itemId": "message",
                        "delta": "Synthetic answer received on original turn"}})
                    send({"method": "turn/completed", "params": {
                        "threadId": session, "turn": {"id": "native-turn", "status": "completed"}}})
                    return
                return
