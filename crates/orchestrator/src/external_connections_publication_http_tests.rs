use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::atomic::{AtomicUsize, Ordering},
};
fn local_client() -> reqwest::Client {
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls_configuration().unwrap())
        .no_proxy()
        .http1_only()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .pool_max_idle_per_host(0)
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap()
}
fn server(
    response: Vec<u8>,
    allow_peer_reset: bool,
) -> (SocketAddr, JoinHandle<()>, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&count);
    let thread = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // Darwin accepts the listener's O_NONBLOCK property. The
                    // fixture's timed reads need an explicitly blocking socket;
                    // otherwise a not-yet-ready EOF reports WouldBlock at once.
                    stream.set_nonblocking(false).unwrap();
                    #[cfg(unix)]
                    {
                        use std::os::fd::AsRawFd;
                        // SAFETY: query the flags of this live owned descriptor.
                        let flags = unsafe { libc::fcntl(stream.as_raw_fd(), libc::F_GETFL) };
                        assert!(flags >= 0, "original socket flags unavailable");
                        assert_eq!(flags & libc::O_NONBLOCK, 0);
                    }
                    observed.fetch_add(1, Ordering::SeqCst);
                    let remaining = || {
                        deadline
                            .checked_duration_since(Instant::now())
                            .filter(|d| !d.is_zero())
                            .expect("original local HTTP fixture deadline elapsed")
                    };
                    stream
                        .set_read_timeout(Some(remaining().min(Duration::from_secs(2))))
                        .unwrap();
                    stream
                        .set_write_timeout(Some(remaining().min(Duration::from_secs(2))))
                        .unwrap();
                    let mut request = Vec::new();
                    let mut byte = [0; 1];
                    while !request.ends_with(b"\r\n\r\n") && request.len() < 16384 {
                        stream
                            .set_read_timeout(Some(remaining().min(Duration::from_secs(2))))
                            .unwrap();
                        stream
                            .read_exact(&mut byte)
                            .expect("original request headers incomplete");
                        request.push(byte[0]);
                    }
                    assert!(
                        request.ends_with(b"\r\n\r\n"),
                        "original request header bound exceeded"
                    );
                    let headers = std::str::from_utf8(&request).unwrap();
                    let mut content_length = None;
                    for line in headers
                        .split("\r\n")
                        .skip(1)
                        .filter(|line| !line.is_empty())
                    {
                        let (name, value) = line
                            .split_once(':')
                            .expect("invalid original request header");
                        assert!(
                            !name.eq_ignore_ascii_case("transfer-encoding"),
                            "unsupported fixture transfer coding"
                        );
                        if name.eq_ignore_ascii_case("content-length") {
                            assert!(content_length.is_none(), "duplicate fixture content length");
                            let length = value
                                .trim()
                                .parse::<usize>()
                                .expect("invalid fixture content length");
                            assert!(length <= 16384, "fixture request body bound exceeded");
                            content_length = Some(length);
                        }
                    }
                    let mut body = vec![0; content_length.unwrap_or(0)];
                    let mut read = 0;
                    while read < body.len() {
                        stream
                            .set_read_timeout(Some(remaining().min(Duration::from_secs(2))))
                            .unwrap();
                        let received = stream
                            .read(&mut body[read..])
                            .expect("original request body read failed");
                        assert!(received > 0, "original request body incomplete");
                        read += received;
                    }
                    let mut written = 0;
                    while written < response.len() {
                        stream
                            .set_write_timeout(Some(remaining().min(Duration::from_secs(2))))
                            .unwrap();
                        let sent = stream
                            .write(&response[written..])
                            .expect("original fixture response write failed");
                        assert!(sent > 0, "original fixture response incomplete");
                        written += sent;
                    }
                    // Close only the response direction. Dropping the full socket
                    // while the client is finishing its request can reset a valid
                    // response. Retain this same socket until the client closes;
                    // no second connection or deadline is created.
                    stream.shutdown(std::net::Shutdown::Write).unwrap();
                    stream
                        .set_read_timeout(Some(remaining().min(Duration::from_secs(2))))
                        .unwrap();
                    match stream.read(&mut byte) {
                        Ok(0) => {}
                        Err(error)
                            if allow_peer_reset
                                && error.kind() == std::io::ErrorKind::ConnectionReset => {}
                        Ok(_) => panic!("unexpected bytes after complete original request"),
                        Err(error) => panic!(
                            "original client closure was not observed: {:?}",
                            error.kind()
                        ),
                    }
                    // This fixture owns exactly one connection. The client must
                    // not retry redirects, truncation or an uncertain response.
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < deadline,
                        "original local HTTP request did not arrive"
                    );
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(e) => panic!("owned local listener failed: {e}"),
            }
        }
    });
    (address, thread, count)
}
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}
#[test]
fn exact_native_rest_routes_do_not_admit_foreign_urls_or_broad_ref_queries() {
    let (_directory, _service, _core, preview, bundle) = publication::test_workflow_fixture();
    let plan = publication_rest::freeze(&bundle, &preview).unwrap();
    let client = local_client();
    for index in 0..plan.request_count() {
        let original = plan.request(index).unwrap();
        let fixed =
            FixedRequest::from_preview(&preview, &original, PublicationHttpRoute::SubmitNext)
                .unwrap();
        assert_eq!(fixed.url.as_str(), format!("{ENDPOINT}{}", original.path()));
        assert_eq!(fixed.body, original.body());
        assert_eq!(fixed.method, reqwest::Method::POST);
        let inspected =
            FixedRequest::from_preview(&preview, &original, PublicationHttpRoute::InspectOriginal)
                .unwrap();
        assert_eq!(inspected.method, reqwest::Method::GET);
        assert!(inspected.body.is_empty());
        assert_eq!(inspected.url.host_str(), Some(HOST));
        match original.kind() {
            PublicationRestKind::NewBranch => assert!(inspected
                .url
                .path()
                .ends_with(&format!("/git/ref/heads/{}", preview.head_branch))),
            PublicationRestKind::DraftPullRequest => {
                let pairs = inspected
                    .url
                    .query_pairs()
                    .collect::<std::collections::BTreeMap<_, _>>();
                assert_eq!(
                    pairs.get("head").unwrap(),
                    &format!("{}:{}", preview.owner, preview.head_branch)
                );
                assert_eq!(pairs.get("base").unwrap(), &preview.base_branch);
                assert_eq!(pairs.get("state").unwrap(), "all");
                assert_eq!(pairs.len(), 5);
            }
            _ => assert!(inspected.url.path().ends_with(original.expected_oid())),
        }
    }
    for url in [
        "http://api.github.com/repos/o/r",
        "https://api.github.com:8443/repos/o/r",
        "https://token@api.github.com/repos/o/r",
        "https://other.invalid/repos/o/r",
        "https://api.github.com/repos/o/r#ignored",
    ] {
        let fixed = FixedRequest {
            configuration_digest: "a".repeat(64),
            method: reqwest::Method::POST,
            url: url.parse().unwrap(),
            body: vec![],
        };
        assert!(fixed
            .build(
                &client,
                reqwest::header::HeaderValue::from_static("Bearer wire-fixture")
            )
            .is_err());
    }
}
#[test]
fn bounded_complete_original_http_body_and_peer_are_required() {
    let runtime = runtime();
    for (response,success) in [
        (b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_vec(),true),
        (b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 3\r\nConnection: close\r\n\r\n{}".to_vec(),false),
        (b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),false),
        (b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_vec(),false),
        (b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: gzip\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_vec(),false),
        (b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nLink: <https://other.invalid>; rel=next\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]".to_vec(),false),
        (format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",MAX_RESPONSE+1).into_bytes(),false),
    ] {
        let (address,thread,count)=server(response, !success);let client=local_client();
        let request=client.get(format!("http://{address}/original")).build().unwrap();
        let result = runtime.block_on(async {
            let result = exchange(client, request, address).await;
            // Reqwest's original connection task must remain polled until the
            // server observes EOF. Retain and join this same server, under the
            // server's unchanged absolute three-second deadline.
            tokio::task::spawn_blocking(move || thread.join())
                .await
                .unwrap()
                .unwrap();
            result
        });
        assert_eq!(count.load(Ordering::SeqCst),1);assert_eq!(result.is_ok(),success);
    }
    let (address,thread,_)=server(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_vec(), true);
    let client = local_client();
    let request = client
        .get(format!("http://{address}/original"))
        .build()
        .unwrap();
    runtime.block_on(async {
        assert!(exchange(client, request, "127.0.0.2:443".parse().unwrap())
            .await
            .is_err());
        tokio::task::spawn_blocking(move || thread.join())
            .await
            .unwrap()
            .unwrap();
    });
}
#[test]
fn lost_handoff_reply_keeps_exact_child_and_second_start_is_rejected() {
    let (address,thread,count)=server(b"HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_vec(), false);
    let runtime = runtime();
    let original = Uuid::new_v4();
    let approval = Uuid::new_v4();
    let slot = ExchangeSlot {
        original: Uuid::new_v4(),
        state: Mutex::new(ExchangeState::Prepared),
    };
    runtime.block_on(async {
        let make = || {
            let client = local_client();
            let request = client
                .post(format!("http://{address}/original"))
                .build()
                .unwrap();
            ExchangeStart {
                client,
                request,
                peer: address,
                original,
                approval,
                request_digest: "a".repeat(64),
                route: PublicationResponseRoute::Submission,
            }
        };
        // Simulate a caller losing the returned acknowledgment. The native slot
        // retains the actual child; no second worker is created to recover it.
        let _lost_ack = begin_exchange(
            &mut slot.state.lock().unwrap(),
            make(),
            SessionControl::new(),
        );
        assert!(begin_exchange(
            &mut slot.state.lock().unwrap(),
            make(),
            SessionControl::new()
        )
        .is_err());
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if join_child(&slot).is_ok() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .unwrap();
        join_child(&slot).unwrap();
        tokio::task::spawn_blocking(move || thread.join())
            .await
            .unwrap()
            .unwrap();
    });
    assert_eq!(count.load(Ordering::SeqCst), 1);
    let state = slot.state.lock().unwrap();
    let ExchangeState::Joined(Some(response)) = &*state else {
        panic!("original joined response missing")
    };
    assert_eq!(response.original, original);
    assert_eq!(response.approval, approval);
    assert_eq!(response.status, 201);
    assert_eq!(response.body, b"{}");
}
#[test]
fn stop_before_dequeue_refuses_first_poll_and_wakes_same_unreleased_thread() {
    let latch = SessionControl::new();
    let stop = PublicationStop {
        control: SessionControl::new(),
        workflow: VolumeCancellation::default(),
        startup: Arc::new(Mutex::new(Some((Uuid::new_v4(), latch.clone())))),
    };
    let waiter = latch.clone();
    let thread = std::thread::spawn(move || waiter.wait_for_release());
    stop.stop();
    assert!(!thread.join().unwrap());
    assert!(latch.release_original().is_err());
    let client = local_client();
    let request = client.post("http://127.0.0.1:1/never").build().unwrap();
    let mut state = ExchangeState::Prepared;
    assert!(begin_exchange(
        &mut state,
        ExchangeStart {
            client,
            request,
            peer: "127.0.0.1:1".parse().unwrap(),
            original: Uuid::new_v4(),
            approval: Uuid::new_v4(),
            request_digest: "a".repeat(64),
            route: PublicationResponseRoute::Submission
        },
        stop.control
    )
    .is_err());
    assert!(matches!(state, ExchangeState::Prepared));
}
#[test]
fn production_client_rejects_unqualified_endpoint_before_any_request() {
    for peer in [
        "127.0.0.1:443",
        "192.168.1.1:443",
        "1.1.1.1:80",
        "[::1]:443",
    ] {
        assert!(client(peer.parse().unwrap()).is_err());
    }
}

#[test]
fn original_startup_check_does_not_hold_negative_stop_behind_actual_store() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(
        codeswitch_storage::Store::open(directory.path().join("publication-stop.db"), &[81; 32])
            .unwrap(),
    );
    let held = store.dispatch_guard().unwrap();
    let original = Uuid::new_v4();
    let latch = SessionControl::new();
    let stop = PublicationStop {
        control: SessionControl::new(),
        workflow: VolumeCancellation::default(),
        startup: Arc::new(Mutex::new(Some((original, latch.clone())))),
    };
    let worker_stop = stop.clone();
    let worker_store = Arc::clone(&store);
    let (ready, waiting) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        require_startup(&worker_stop, original).unwrap();
        ready.send(()).unwrap();
        let gate = worker_store.dispatch_guard().unwrap();
        // Same production startup/source ordering before the original journal.
        assert!(worker_stop.stopped());
        drop(gate);
        require_startup(&worker_stop, original).unwrap();
    });
    waiting.recv_timeout(Duration::from_secs(1)).unwrap();
    let (sent, received) = std::sync::mpsc::channel();
    let stopping = stop.clone();
    let negative = std::thread::spawn(move || {
        stopping.stop();
        sent.send(()).unwrap();
    });
    let responsive = received.recv_timeout(Duration::from_secs(1));
    // Release even on assertion failure, preserving owned fixture thread cleanup.
    drop(held);
    negative.join().unwrap();
    worker.join().unwrap();
    responsive.expect("independent Stop must return while the real Store is held");
    assert!(stop.stopped());
    assert!(latch.release_original().is_err());
}
