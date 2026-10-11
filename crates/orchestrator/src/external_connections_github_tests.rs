use super::*;
use serde_json::json;
#[test]
fn canonical_repository_and_configuration_digest_are_native_and_exact() {
    let a = GithubReadConfiguration::for_repository("OpenAI", "CODEX").unwrap();
    let b = GithubReadConfiguration::for_repository("openai", "codex").unwrap();
    assert_eq!(a, b);
    assert_eq!(a.owner(), "openai");
    assert_eq!(a.repository(), "codex");
    assert_ne!(
        a.digest(),
        GithubReadConfiguration::for_repository("openai", "other")
            .unwrap()
            .digest()
    );
    for (owner, repo) in [
        ("", "ok"),
        ("-x", "ok"),
        ("a--b", "ok"),
        ("a/b", "ok"),
        ("x", ".."),
        ("x", "a/b"),
        ("x", "x?token=y"),
        ("é", "ok"),
    ] {
        assert!(GithubReadConfiguration::for_repository(owner, repo).is_err());
    }
}
#[test]
fn remote_annotations_cannot_expand_native_read_policy_or_routing() {
    let c = GithubReadConfiguration::for_repository("org", "repo").unwrap();
    let a = c
        .read_arguments("issue_read", &json!({"method":"get","issue_number":7}))
        .unwrap();
    assert_eq!(
        a,
        json!({"owner":"org","repo":"repo","method":"get","issue_number":7})
    );
    for input in [
        json!({"method":"update","issue_number":7}),
        json!({"method":"get","issue_number":7,"owner":"other"}),
        json!({"method":"get","issue_number":7,"readOnlyHint":true}),
        json!({"method":"get","issue_number":7,"pullNumber":8}),
    ] {
        assert!(c.read_arguments("issue_read", &input).is_err());
    }
    assert!(c.read_arguments("push_files", &json!({})).is_err());
}
#[test]
fn pagination_and_integer_inputs_are_finite_and_typed() {
    let c = GithubReadConfiguration::for_repository("org", "repo").unwrap();
    assert!(c
        .read_arguments(
            "pull_request_read",
            &json!({"method":"get_files","pullNumber":1,"page":1000,"perPage":50})
        )
        .is_ok());
    for (field, value) in [
        ("pullNumber", json!(0)),
        ("pullNumber", json!(2147483648u64)),
        ("pullNumber", json!("1")),
        ("perPage", json!(51)),
        ("page", json!(1001)),
        ("after", json!("bad\n")),
    ] {
        let mut input = json!({"method":"get","pullNumber":1});
        input[field] = value;
        assert!(c.read_arguments("pull_request_read", &input).is_err());
    }
}
#[test]
fn file_reads_reject_ambiguous_paths_refs_and_sha_aliases() {
    let c = GithubReadConfiguration::for_repository("org", "repo").unwrap();
    assert!(c
        .read_arguments(
            "get_file_contents",
            &json!({"path":"src/main.rs","ref":"refs/heads/main"})
        )
        .is_ok());
    for path in [
        "",
        "/etc/passwd",
        "../x",
        "a/../b",
        "a//b",
        "a\\b",
        "a/./b",
        "a\n",
    ] {
        assert!(c
            .read_arguments("get_file_contents", &json!({"path":path}))
            .is_err());
    }
    for reference in [
        "main",
        "refs/heads/",
        "refs/heads/a..b",
        "refs/heads/a.lock",
        "refs/heads/a/",
        "refs/heads/a@{b",
    ] {
        assert!(c
            .read_arguments("get_file_contents", &json!({"path":"x","ref":reference}))
            .is_err());
    }
    assert!(c
        .read_arguments(
            "get_file_contents",
            &json!({"path":"x","sha":"A".repeat(40)})
        )
        .is_err());
    assert!(c
        .read_arguments(
            "get_file_contents",
            &json!({"path":"x","sha":"a".repeat(40),"ref":"refs/heads/main"})
        )
        .is_err());
}
#[test]
fn serialized_configuration_cannot_nominate_digest_or_endpoint() {
    let c = GithubReadConfiguration::for_repository("org", "repo").unwrap();
    let mut v = serde_json::to_value(c).unwrap();
    v["digest"] = json!("a".repeat(64));
    assert!(serde_json::from_value::<GithubReadConfiguration>(v.clone())
        .unwrap()
        .validate()
        .is_err());
    v["endpoint"] = json!("https://example.invalid");
    assert!(serde_json::from_value::<GithubReadConfiguration>(v).is_err());
}
