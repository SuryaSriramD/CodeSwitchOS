use super::*;
#[test]
fn capability_choices_only_expose_advertised_efforts() {
    let codex = choices(ChatProvider::Codex, &json!([{"model":"test","displayName":"Test","supportedReasoningEfforts":[{"reasoningEffort":"low"},{"reasoningEffort":"high"},{"reasoningEffort":"unqualified"}],"defaultReasoningEffort":"high","isDefault":true}])).unwrap();
    assert_eq!(codex[0].efforts, ["low", "high"]);
    assert_eq!(codex[0].default_effort.as_deref(), Some("high"));
    let claude = choices(ChatProvider::Claude, &json!([{"value":"sonnet","displayName":"Sonnet"},{"value":"opus","supportedEffortLevels":["low","high","max"]}])).unwrap();
    assert!(claude[0].efforts.is_empty());
    assert_eq!(claude[1].efforts, ["low", "high", "max"]);
    let catalogue = Models {
        provider: ChatProvider::Claude,
        runtime_version: None,
        models: claude,
        unavailable_reason: None,
    };
    assert!(catalogue
        .validate(&ModelSettings {
            model: Some("opus".into()),
            effort: Some("max".into())
        })
        .is_ok());
    assert!(catalogue
        .validate(&ModelSettings {
            model: Some("sonnet".into()),
            effort: Some("high".into())
        })
        .is_err());
    assert!(catalogue
        .validate(&ModelSettings {
            model: None,
            effort: Some("high".into())
        })
        .is_err());
    assert!(catalogue.validate(&ModelSettings::default()).is_ok());
}
#[test]
fn rejects_invalid_or_duplicate_models() {
    assert!(choices(ChatProvider::Codex, &json!([{"model":"bad\nidentity"}])).is_err());
    assert!(choices(
        ChatProvider::Codex,
        &json!([{"model":"same"},{"model":"same"}])
    )
    .is_err());
}
#[test]
fn catalogue_pages_are_scoped_and_stale_cursors_do_not_skip_results() {
    let project = Uuid::new_v4().to_string();
    let make = |title: &str, at| Conversation {
        id: Uuid::new_v4().to_string(),
        project_id: project.clone(),
        title: title.into(),
        updated_at: at,
        turns: vec![],
        provider: ChatProvider::Codex,
        native_session: None,
        working_copy: None,
        working_copy_root: None,
        checkpoint: None,
        legacy_history: None,
        settings: ModelSettings::default(),
    };
    let mut journal = Journal {
        conversations: vec![make("Build a", 1), make("Build b", 2), make("Read c", 3)],
        ..Journal::default()
    };
    let projects = BTreeSet::from([project]);
    let first = catalogue_page(&journal, &projects, "build", None, None, 1).unwrap();
    assert_eq!(first.conversations[0].title, "Build b");
    let next = first.next_cursor.as_deref();
    let second = catalogue_page(&journal, &projects, "build", None, next, 1).unwrap();
    assert_eq!(second.conversations[0].title, "Build a");
    assert!(second.next_cursor.is_none());
    assert!(catalogue_page(&journal, &projects, "read", None, next, 1).is_err());
    journal.conversations[0].updated_at = 4;
    assert!(catalogue_page(&journal, &projects, "build", None, next, 1).is_err());
    assert!(
        catalogue_page(&journal, &BTreeSet::new(), "", None, None, 1)
            .unwrap()
            .conversations
            .is_empty()
    );
}

#[test]
#[ignore = "read-only official runtime metadata qualification; no coding turn is submitted"]
fn installed_model_discovery_uses_official_metadata_without_turns() {
    assert_eq!(
        std::env::var("CODESWITCH_VERIFY_MODEL_CATALOGUE").as_deref(),
        Ok("1")
    );
    let tools = Tools::discover();
    for p in [ChatProvider::Codex, ChatProvider::Claude] {
        if p == ChatProvider::Claude {
            let Some(program) = p.program(&tools) else {
                println!("Claude runtime unavailable");
                continue;
            };
            if let Err(reason) = provider::claude_account(&tools, &program) {
                println!("Claude not qualified: {reason}");
                continue;
            }
        }
        let (_, models) = discover(&tools, p).unwrap();
        assert!(!models.is_empty(), "{} advertised no choices", p.label());
        for model in models {
            println!(
                "{} model={} default={} efforts={:?} defaultEffort={:?}",
                p.label(),
                model.id,
                model.is_default,
                model.efforts,
                model.default_effort
            );
        }
    }
}
