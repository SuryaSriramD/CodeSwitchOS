use super::*;

fn request(credential: &ProxyCredential) -> Vec<u8> {
    format!("CONNECT chatgpt.com:443 HTTP/1.1\r\nHost: chatgpt.com:443\r\nProxy-Authorization: {}\r\n\r\n", credential.header_value()).into_bytes()
}
fn extension(kind: u16, bytes: &[u8]) -> Vec<u8> {
    [
        kind.to_be_bytes().as_slice(),
        &(bytes.len() as u16).to_be_bytes(),
        bytes,
    ]
    .concat()
}
fn sni(host: &[u8]) -> Vec<u8> {
    let entry = [
        vec![0],
        (host.len() as u16).to_be_bytes().to_vec(),
        host.to_vec(),
    ]
    .concat();
    extension(
        0,
        &[((entry.len()) as u16).to_be_bytes().to_vec(), entry].concat(),
    )
}
fn hello(extensions: &[u8], fragments: usize) -> Vec<u8> {
    let body = [
        vec![3, 3],
        vec![7; 32],
        vec![0, 0, 2, 0x13, 1, 1, 0],
        (extensions.len() as u16).to_be_bytes().to_vec(),
        extensions.to_vec(),
    ]
    .concat();
    let mut message = vec![1, 0, (body.len() >> 8) as u8, body.len() as u8];
    message.extend(body);
    message
        .chunks(fragments)
        .flat_map(|chunk| {
            [
                vec![22, 3, 1],
                (chunk.len() as u16).to_be_bytes().to_vec(),
                chunk.to_vec(),
            ]
            .concat()
        })
        .collect()
}

#[test]
fn connect_requires_exact_authority_and_private_credential_at_every_fragment() {
    let credential = ProxyCredential::fresh();
    let bytes = request(&credential);
    for end in 0..bytes.len() {
        assert_eq!(connect(&bytes[..end], &credential), Ok(false));
    }
    assert_eq!(connect(&bytes, &credential), Ok(true));
    assert_eq!(
        connect(&bytes, &ProxyCredential::fresh()),
        Err(Refusal::Authentication)
    );
    for authority in [
        "chatgpt.com:444",
        "api.openai.com:443",
        "chatgpt.com.:443",
        "CHATGPT.com:443",
        "127.0.0.1:443",
        "evil.chatgpt.com:443",
        "chatgpt.com:443@evil",
    ] {
        let changed =
            String::from_utf8(bytes.clone())
                .unwrap()
                .replacen("chatgpt.com:443", authority, 1);
        assert_eq!(
            connect(changed.as_bytes(), &credential),
            Err(Refusal::Connect)
        );
    }
}

#[test]
fn connect_rejects_smuggling_duplicates_controls_and_pipelining() {
    let credential = ProxyCredential::fresh();
    let bytes = String::from_utf8(request(&credential)).unwrap();
    for added in [
        "Content-Length: 0",
        "Transfer-Encoding: chunked",
        "hOsT: chatgpt.com:443",
        " Host: chatgpt.com:443",
        "X-Unknown: value",
        "User-Agent: a\nb",
        "User-Agent: a\tb",
    ] {
        let changed = bytes.replace("\r\n\r\n", &format!("\r\n{added}\r\n\r\n"));
        assert!(connect(changed.as_bytes(), &credential).is_err(), "{added}");
    }
    assert!(connect(format!("{bytes}extra").as_bytes(), &credential).is_err());
    assert_eq!(
        connect(&vec![b'A'; HEADER_LIMIT + 1], &credential),
        Err(Refusal::Limit)
    );
}

#[test]
fn client_hello_handles_bytewise_and_handshake_record_fragmentation_without_rewriting() {
    for split in [1, 2, 3, 4, 19, 16 * 1024] {
        let bytes = hello(&sni(HOST.as_bytes()), split);
        let mut parser = ClientHello::default();
        for (index, byte) in bytes.iter().enumerate() {
            assert_eq!(parser.push(&[*byte]), Ok(index + 1 == bytes.len()));
        }
        assert_eq!(parser.take_wire(), Ok(bytes));
    }
}

#[test]
fn client_hello_refuses_absent_wrong_duplicate_and_encrypted_names() {
    let name = sni(HOST.as_bytes());
    for extensions in [
        vec![],
        sni(b"evil.chatgpt.com"),
        sni(b"CHATGPT.com"),
        sni(b"chatgpt.com."),
        [name.clone(), name.clone()].concat(),
        [name.clone(), extension(0xfe0d, &[0])].concat(),
        [name.clone(), extension(0xffce, &[])].concat(),
        [name, extension(42, &[])].concat(),
    ] {
        let mut parser = ClientHello::default();
        assert!(parser.push(&hello(&extensions, 16 * 1024)).is_err());
        assert!(parser
            .push(&hello(&sni(HOST.as_bytes()), 16 * 1024))
            .is_err());
    }
    let mut ambiguous = sni(HOST.as_bytes());
    ambiguous.push(0);
    assert!(ClientHello::default()
        .push(&hello(&ambiguous, 16 * 1024))
        .is_err());
}

#[test]
fn client_hello_refuses_early_data_record_and_lost_or_overlong_prefix() {
    let bytes = hello(&sni(HOST.as_bytes()), 16 * 1024);
    for end in 0..bytes.len() {
        let mut parser = ClientHello::default();
        assert_eq!(parser.push(&bytes[..end]), Ok(false));
        assert!(parser.take_wire().is_err());
    }
    let mut extra = bytes.clone();
    extra.extend([23, 3, 3, 0, 1, 0]);
    assert!(ClientHello::default().push(&extra).is_err());
    for header in [[23, 3, 3, 0, 1], [22, 2, 3, 0, 1], [22, 3, 3, 0xff, 0xff]] {
        assert!(ClientHello::default().push(&header).is_err());
    }
    assert_eq!(
        ClientHello::default().push(&vec![0; WIRE_LIMIT + 1]),
        Err(Refusal::Limit)
    );
    let mut parser = ClientHello::default();
    assert_eq!(parser.push(&bytes), Ok(true));
    assert!(parser.push(&[]).is_err());
    assert!(parser.take_wire().is_err());
}

#[test]
fn address_filter_refuses_local_special_transition_and_documentation_routes() {
    for ip in [
        "0.1.1.1",
        "10.0.0.1",
        "100.64.0.1",
        "127.0.0.1",
        "169.254.1.1",
        "172.16.0.1",
        "192.168.1.1",
        "192.0.2.1",
        "192.88.99.1",
        "198.18.0.1",
        "198.51.100.1",
        "203.0.113.1",
        "224.1.1.1",
        "255.255.255.255",
        "::",
        "::1",
        "::ffff:127.0.0.1",
        "64:ff9b::7f00:1",
        "fc00::1",
        "fe80::1",
        "ff02::1",
        "2001:db8::1",
        "2001::1",
        "2002:7f00:1::1",
        "3fff::1",
    ] {
        assert!(!public_address(ip.parse().unwrap()), "{ip}");
    }
    for ip in ["1.1.1.1", "8.8.8.8", "104.18.0.1", "2606:4700::1"] {
        assert!(public_address(ip.parse().unwrap()), "{ip}");
    }
}
