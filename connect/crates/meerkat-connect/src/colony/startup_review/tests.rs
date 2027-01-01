use super::*;
mod slack;

const TEAM: &[u8] = include_bytes!("../../../tests/fixtures/portable/team.json");
const PROJECT: &str = "launch-brief";
#[cfg(unix)]
const REPORT_PATH: &str = "/private/never-read.json";
#[cfg(windows)]
const REPORT_PATH: &str = r"C:\private\never-read.json";

#[test]
fn desktop_node_selection_survives_a_different_path_without_silent_substitution() {
    let root = tempfile::tempdir().unwrap();
    let suffix = std::env::consts::EXE_SUFFIX;
    let selected = root.path().join(format!("node-from-installer{suffix}"));
    let other = root.path().join(format!("node{suffix}"));
    fs::write(&selected, b"installer").unwrap();
    fs::write(&other, b"desktop").unwrap();
    let selected = selected.canonicalize().unwrap();
    let search = Some(root.path().as_os_str());
    assert_eq!(
        select_node(None, search),
        Some(other.canonicalize().unwrap())
    );
    assert_eq!(
        select_node(Some(selected.as_os_str()), None).as_ref(),
        Some(&selected)
    );
    assert_eq!(
        select_node(Some(selected.as_os_str()), search).as_ref(),
        Some(&selected)
    );
    #[cfg(windows)]
    {
        let drive = selected.to_str().unwrap().strip_prefix(r"\\?\").unwrap();
        assert_eq!(
            select_node(Some(drive.as_ref()), search).as_ref(),
            Some(&selected)
        );
        let wrapper = root.path().join("node.cmd");
        fs::write(&wrapper, b"wrapper").unwrap();
        assert!(select_node(Some(wrapper.as_os_str()), search).is_none());
    }
    fs::remove_file(&selected).unwrap();
    assert_eq!(select_node(Some(selected.as_os_str()), search), None);
    assert_eq!(select_node(Some("node".as_ref()), search), None);
    assert_eq!(select_node(Some(root.path().as_os_str()), search), None);
}

fn prepare() -> Action {
    Action::Prepare {
        bindings: vec![
            Binding::Text {
                text: "private excerpt".into(),
            },
            Binding::Skip {},
        ],
    }
}

fn authorize(preview: &Value) -> Action {
    serde_json::from_value(json!({
        "action":"authorize", "review_id":preview["review_id"],
        "destination_sha256":preview["destination_sha256"], "confirm":preview["review"]["project"]
    }))
    .unwrap()
}

#[tokio::test]
async fn pasted_rows_and_columns_are_part_of_the_approved_excerpt() -> Result<()> {
    let dir = crate::installed::private_tempdir(None)?;
    let root = dir.path().join("state");
    let team = PortableTeam::parse(PROJECT, TEAM)?;
    let config = Config::default();
    let mut review = Review::open(&team, TEAM, &config, &root).await?;
    let rows = "  Region\tUnits\n001\t12\n\n029\t18\n";
    let source = |text: &str| Action::Prepare {
        bindings: vec![Binding::Text { text: text.into() }, Binding::Skip {}],
    };
    let flat = review
        .act(&team, TEAM, &config, &root, source(&rows.replace('\n', "")))
        .await?;
    let preview = review
        .act(&team, TEAM, &config, &root, source(rows))
        .await?;
    assert_ne!(flat["destination_sha256"], preview["destination_sha256"]);
    assert_eq!(preview["review"]["snapshots"][0]["data"]["text"], rows);
    review
        .act(&team, TEAM, &config, &root, authorize(&preview))
        .await?;
    let saved: Value = serde_json::from_slice(&fs::read(root.join("startup.json"))?)?;
    assert_eq!(saved["snapshots"][0]["data"]["text"], rows);
    let restored = Review::open(&team, TEAM, &config, &root).await?;
    assert!(restored.ready());
    assert_eq!(restored.destination_sha256(), review.destination_sha256());
    assert!(
        !restored
            .view(&team, &config)?
            .to_string()
            .contains("Region")
    );
    Ok(())
}

#[tokio::test]
async fn authorization_is_single_use_and_only_exact_bytes_recover() -> Result<()> {
    let dir = crate::installed::private_tempdir(None)?;
    let root = dir.path().join("state");
    let team = PortableTeam::parse(PROJECT, TEAM)?;
    let config = Config::default();
    let mut review = Review::open(&team, TEAM, &config, &root).await?;
    assert!(!review.ready());
    let old = review.act(&team, TEAM, &config, &root, prepare()).await?;
    let latest = review.act(&team, TEAM, &config, &root, prepare()).await?;
    assert_eq!(old["destination_sha256"], latest["destination_sha256"]);
    assert_ne!(old["review_id"], latest["review_id"]);
    assert!(
        review
            .act(&team, TEAM, &config, &root, authorize(&old))
            .await
            .is_err()
    );
    assert!(
        review
            .act(&team, TEAM, &config, &root, authorize(&latest))
            .await
            .is_err()
    );
    for (field, wrong) in [
        (
            "destination_sha256",
            json!(ContentDigest::of_bytes(b"changed")),
        ),
        ("review", json!({"project":"other"})),
    ] {
        let mut preview = review.act(&team, TEAM, &config, &root, prepare()).await?;
        preview[field] = wrong;
        assert!(
            review
                .act(&team, TEAM, &config, &root, authorize(&preview))
                .await
                .is_err()
        );
    }
    let preview = review.act(&team, TEAM, &config, &root, prepare()).await?;
    assert!(!root.exists());
    let row = &preview["review"]["snapshots"][0];
    assert_eq!(row["tool"], "launch_channel");
    assert_eq!(row["member"], "researcher:main");
    assert_eq!(row["operator_reviewed"], false);
    assert_eq!(row["data"]["text"], "private excerpt");
    assert!(
        !review
            .view(&team, &config)?
            .to_string()
            .contains("private excerpt")
    );
    review
        .act(&team, TEAM, &config, &root, authorize(&preview))
        .await?;
    assert!(review.ready());
    assert!(
        review
            .act(&team, TEAM, &config, &root, authorize(&preview))
            .await
            .is_err()
    );
    let file = root.join("startup.json");
    assert_eq!(fs::read(&file)?, draft::document_bytes(&preview["review"])?);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(file.metadata()?.permissions().mode() & 0o077, 0);
    }
    let restored = Review::open(&team, TEAM, &config, &root).await?;
    assert!(restored.ready());
    assert_eq!(restored.destination_sha256(), review.destination_sha256());
    let expected = json!([{"kind":"excerpt", "member":"researcher:main",
        "operation":"messages.history", "resource":"launch-channel", "purpose":"weekly-summary",
        "tool":"launch_channel", "operator_reviewed":false}]);
    for saved in [&review, &restored] {
        let view = saved.view(&team, &config)?;
        assert_eq!(view["saved_sources"], expected);
        assert!(!view.to_string().contains("private excerpt"));
    }
    let prior = &review.observed.as_ref().unwrap().0;
    restored.verify_selection(Some(prior), &[])?;
    assert!(restored.verify_selection(None, &[]).is_err());
    let mut changed = prior.clone();
    changed.generation = Uuid::new_v4();
    assert!(restored.verify_selection(Some(&changed), &[]).is_err());
    assert!(
        restored
            .verify_selection(
                Some(prior),
                &[ContentDigest::of_bytes(b"other").to_string()]
            )
            .is_err()
    );
    fs::write(&file, b"changed")?;
    assert!(Review::open(&team, TEAM, &config, &root).await.is_err());
    Ok(())
}

#[tokio::test]
async fn stale_files_and_uninspected_or_unconfirmed_inputs_never_start_setup() -> Result<()> {
    let dir = crate::installed::private_tempdir(None)?;
    let root = dir.path();
    let team = PortableTeam::parse(PROJECT, TEAM)?;
    let config = Config::default();
    let mut review = Review::open(&team, TEAM, &config, root).await?;
    for request in [
        json!({"action":"discover","url":"https://example.org/mcp","confirm":"inspect example.net"}),
        json!({"action":"discover","url":"https://example.org/mcp?q=demo","confirm":"inspect example.org"}),
        json!({"action":"registry","keyword":"example","confirm":"no"}),
        json!({"action":"inspect","url":"https://example.org/mcp","operation":"read"}),
        json!({"action":"skip"}),
        json!({"action":"prepare","bindings":[]}),
        json!({"action":"prepare","bindings":[{"kind":"skip"},{"kind":"text","text":"not required"}]}),
        json!({"action":"prepare","bindings":[{"kind":"text","text":" \n\t "},{"kind":"skip"}]}),
        json!({"action":"prepare","bindings":[{"kind":"text","text":"first\rsecond"},{"kind":"skip"}]}),
        json!({"action":"prepare","bindings":[{"kind":"text","text":"first\u{0}second"},{"kind":"skip"}]}),
        json!({"action":"prepare","bindings":[{"kind":"report","path":"/private\nfile","max_age_seconds":60},{"kind":"skip"}]}),
        json!({"action":"prepare","bindings":[{"kind":"public","url":"https://example.org/mcp",
            "operation":"read","definition_sha256":ContentDigest::of_bytes(b"unchecked"),
            "public_arguments":{}, "confirm":"read"},{"kind":"skip"}]}),
        json!({"action":"prepare","bindings":[{"kind":"text","text":"evidence"},{"kind":"public",
            "url":"https://example.org/mcp","operation":"search","public_search":search(),
            "definition_sha256":ContentDigest::of_bytes(b"unchecked"),"public_arguments":{},"confirm":"read"}]}),
        json!({"action":"prepare","bindings":[{"kind":"oauth","url":"https://example.org/mcp",
            "operation":"read","account":"subject","public_arguments":{}, "confirm":"no"},{"kind":"skip"}]}),
        json!({"action":"account","server":"connect-1","command":"login","confirm":"connect-1"}),
    ] {
        assert!(
            review
                .act(&team, TEAM, &config, root, serde_json::from_value(request)?)
                .await
                .is_err()
        );
    }
    let proposal = review.act(&team, TEAM, &config, root, prepare()).await?;
    let path = root.join("startup.json");
    fs::write(&path, b"unreviewed")?;
    fs::write(root.join("existing"), b"other state")?;
    assert!(
        review
            .act(&team, TEAM, &config, root, authorize(&proposal))
            .await
            .is_err()
    );
    assert!(Review::open(&team, TEAM, &config, root).await.is_err());
    assert!(!review.ready());
    Ok(())
}

#[test]
fn public_binding_limits_are_host_choices() {
    let mut public = json!({"kind":"public","url":"https://example.org/mcp",
        "operation":"search","public_arguments":{},"definition_sha256":ContentDigest::of_bytes(b"test"),
        "confirm":"read"});
    let parse = |value: &Value| serde_json::from_value::<Binding>(value.clone());
    assert!(matches!(
        parse(&public),
        Ok(Binding::Public {
            public_result_kib: PublicResultLimit::Standard,
            public_search: None,
            ..
        })
    ));
    public["public_result_kib"] = json!(64);
    assert!(matches!(
        parse(&public),
        Ok(Binding::Public {
            public_result_kib: PublicResultLimit::Expanded,
            ..
        })
    ));
    for invalid in [Value::Null, json!(0), json!(128), json!("64"), json!(64.5)] {
        public["public_result_kib"] = invalid;
        assert!(parse(&public).is_err());
    }
    assert!(
        parse(
            &json!({"kind":"oauth","url":"https://example.org/mcp","account":"person",
        "operation":"search","public_arguments":{},"confirm":"read","public_result_kib":64})
        )
        .is_err()
    );
}

fn search() -> Value {
    json!({"parameter":"query","phrases":["Azure Functions hosting","Azure Functions containers"]})
}

#[test]
fn search_is_an_explicit_public_binding_only() -> Result<()> {
    let mut public = json!({"kind":"public","url":"https://example.org/mcp",
        "operation":"search","definition_sha256":ContentDigest::of_bytes(b"test"),
        "public_arguments":{"locale":"en"},"public_search":search(),"confirm":"read"});
    let Binding::Public {
        public_search,
        public_arguments,
        ..
    } = serde_json::from_value(public.clone())?
    else {
        panic!("expected a public read")
    };
    assert_eq!(json!(public_search), search());
    assert_eq!(json!(public_arguments), json!({"locale":"en"}));
    for invalid in [
        Value::Null,
        json!("query"),
        json!({"parameter":"query","phrases":[]}),
    ] {
        public["public_search"] = invalid;
        assert!(serde_json::from_value::<Binding>(public.clone()).is_err());
    }
    for binding in [
        json!({"kind":"oauth","url":"https://example.org/mcp","account":"subject",
            "operation":"search","public_arguments":{},"confirm":"read"}),
        json!({"kind":"hosted","hosted":meerkat_connect::hosted_read::candidates()?[0],
            "account":"subject","operation":"search","public_arguments":{},"confirm":"read"}),
    ] {
        serde_json::from_value::<Binding>(binding.clone())?;
        let mut invalid = binding;
        invalid["public_search"] = search();
        assert!(serde_json::from_value::<Binding>(invalid).is_err());
    }
    Ok(())
}

#[test]
fn reject_browser_scope_substitution_and_unknown_secret_fields() {
    for binding in [
        json!({"kind":"text","text":"one","member":"other"}),
        json!({"kind":"text","text":"one","operator_reviewed":true}),
        json!({"kind":"oauth","url":"https://example.org/mcp","operation":"read",
            "account":"subject","public_arguments":{}, "confirm":"read","password":"forbidden"}),
        json!({"kind":"oauth","url":"https://example.org/mcp","operation":"read",
            "account":"subject","public_arguments":{"id":9007199254740992_u64}, "confirm":"read"}),
    ] {
        assert!(
            serde_json::from_value::<Action>(
                json!({"action":"prepare","bindings":[binding,{"kind":"skip"}]})
            )
            .is_err()
        );
    }
}

#[tokio::test]
async fn account_access_is_bound_to_the_exact_authorized_startup_server() -> Result<()> {
    let bytes = include_bytes!("../../../tests/fixtures/portable/paired.json");
    let team = PortableTeam::parse("launch-desk", bytes)?;
    let config = Config::default();
    let dir = crate::installed::private_tempdir(None)?;
    let root = dir.path();
    let mut review = Review::open(&team, bytes, &config, root).await?;
    let action = serde_json::from_value(json!({"action":"prepare","bindings":[
        {"kind":"oauth","url":"https://calendar.example.invalid/mcp","operation":"get_date",
         "account":"verified-subject","public_arguments":{"event":42},"confirm":"read"},
        {"kind":"text","text":"Thursday"}
    ]}))?;
    let preview = review.act(&team, bytes, &config, root, action).await?;
    let route = &preview["review"]["startup_http_reads"][0];
    assert_eq!(route["member"], "editor:main");
    assert_eq!(route["public_arguments"], json!({"event":42}));
    assert_eq!(preview["review"]["snapshots"][0]["member"], "research:main");
    review
        .act(&team, bytes, &config, root, authorize(&preview))
        .await?;
    let view = review.view(&team, &config)?;
    assert!(view["authorized"] == true && !review.ready());
    assert_eq!(view["servers"], json!(["connect-1"]));
    assert_eq!(
        view["account_targets"]["connect-1"]["origin"],
        "https://calendar.example.invalid"
    );
    assert_eq!(view["accounts"]["connect-1"], "authorization_required");
    assert!(!view.to_string().contains("verified-subject"));
    let saved = view["saved_sources"].as_array().unwrap();
    assert_eq!(saved.len(), 2);
    let source = saved.iter().find(|row| row["kind"] == "account").unwrap();
    assert_eq!(source["member"], "editor:main");
    assert_eq!(source["origin"], "https://calendar.example.invalid");
    assert_eq!(source["operator_reviewed"], false);
    for private in ["/mcp", "get_date", "Thursday", "public_arguments"] {
        assert!(!view["saved_sources"].to_string().contains(private));
    }
    for (server, confirm) in [("connect-2", "connect-2"), ("connect-1", "connect-2")] {
        let action = Action::Account {
            server: Id::new(server)?,
            command: Command::Login,
            confirm: confirm.into(),
        };
        assert!(
            review
                .act(&team, bytes, &config, root, action)
                .await
                .is_err()
        );
    }
    let command: Action = serde_json::from_value(json!({
        "action":"account","server":"connect-1","command":"verify_inputs","confirm":"check connect-1"
    }))?;
    assert!(
        review
            .act(&team, bytes, &config, root, command)
            .await
            .is_err()
    );
    let State::Authorized { accounts, .. } = &mut review.state else {
        panic!("expected saved account")
    };
    let server = Id::new("connect-1")?;
    let account = accounts.get_mut(&server).unwrap();
    let phase = account.phase.replace(HostMcpAuthPhase::Authorized);
    assert!(account.confirms(&server, &Command::VerifyInputs, "check connect-1"));
    for wrong in ["connect-1", "check connect-2", "check connect-1 "] {
        assert!(!account.confirms(&server, &Command::VerifyInputs, wrong));
    }
    account.phase = phase;
    let status = Action::Account {
        server: Id::new("connect-1")?,
        command: Command::Status,
        confirm: "connect-1".into(),
    };
    let result = review.act(&team, bytes, &config, root, status).await?;
    assert_eq!(result["message"], "Account sign-in required.");
    assert!(!review.ready());
    Ok(())
}

#[tokio::test]
async fn optional_only_team_can_skip_or_configure_without_granting() -> Result<()> {
    let mut source: Value = serde_json::from_slice(TEAM)?;
    source["requirements"]["needs"] = json!([]);
    let bytes = serde_json::to_vec(&source)?;
    let team = PortableTeam::parse(PROJECT, &bytes)?;
    let config = Config::default();
    let dir = crate::installed::private_tempdir(None)?;
    let root = dir.path().join("private");
    let mut review = Review::open(&team, &bytes, &config, &root).await?;
    assert!(!review.ready());
    assert!(review.destination_sha256().is_none());
    let view = review.view(&team, &config)?;
    assert_eq!(view["required"], json!([]));
    assert_eq!(view["optional"][0]["resource"], "project-documents");
    let skip = serde_json::from_value(json!({"action":"skip"}))?;
    review.act(&team, &bytes, &config, &root, skip).await?;
    assert!(review.ready());
    assert!(!root.exists());

    let mut review = Review::open(&team, &bytes, &config, &root).await?;
    let optional = |binding| Action::Prepare {
        bindings: vec![binding],
    };
    let report = Binding::Report {
        path: "/private/report".into(),
        max_age_seconds: 30,
    };
    assert!(
        review
            .act(&team, &bytes, &config, &root, optional(report))
            .await
            .is_err()
    );
    let text = Binding::Text {
        text: "optional evidence".into(),
    };
    let preview = review
        .act(&team, &bytes, &config, &root, optional(text))
        .await?;
    assert_eq!(preview["review"]["snapshots"][0]["operator_reviewed"], true);
    let route = serde_json::from_value(
        json!({"kind":"oauth","url":"https://docs.example.invalid/mcp",
        "operation":"read","account":"subject","public_arguments":{}, "confirm":"read"}),
    )?;
    let preview = review
        .act(&team, &bytes, &config, &root, optional(route))
        .await?;
    assert!(preview["review"].get("startup_http_reads").is_none());
    assert_eq!(
        preview["review"]["http_reads"][0]["resource"],
        "project-documents"
    );
    review
        .act(&team, &bytes, &config, &root, authorize(&preview))
        .await?;
    let restored = Review::open(&team, &bytes, &config, &root).await?;
    assert_eq!(restored.view(&team, &config)?["servers"], json!([]));
    let view = restored.view(&team, &config)?;
    let saved = &view["saved_sources"][0];
    assert_eq!(saved["kind"], "account");
    assert_eq!(saved["origin"], "https://docs.example.invalid");
    assert_eq!(saved["operator_reviewed"], true);
    assert!(!saved.to_string().contains("subject"));
    assert!(restored.ready() && restored.destination_sha256().is_some());
    Ok(())
}

#[tokio::test]
async fn hosted_pins_and_report_paths_are_validated_offline() -> Result<()> {
    let team = PortableTeam::parse(PROJECT, TEAM)?;
    let config = Config::default();
    let dir = crate::installed::private_tempdir(None)?;
    let root = dir.path();
    let mut review = Review::open(&team, TEAM, &config, root).await?;
    let view = review.view(&team, &config)?;
    let mut binding = json!({
        "kind":"hosted", "hosted":view["hosted"][0]["hosted"],
        "operation":"get_history", "public_arguments":{}, "account":"subject", "confirm":"read"
    });
    let prepare_binding = |binding: &Value| {
        serde_json::from_value::<Action>(
            json!({"action":"prepare","bindings":[binding,{"kind":"skip"}]}),
        )
    };
    let preview = review
        .act(&team, TEAM, &config, root, prepare_binding(&binding)?)
        .await?;
    assert_eq!(
        preview["review"]["startup_http_reads"][0]["hosted"],
        binding["hosted"]
    );
    binding["hosted"]["library_digest"] = json!(ContentDigest::of_bytes(b"changed"));
    assert!(
        review
            .act(&team, TEAM, &config, root, prepare_binding(&binding)?)
            .await
            .is_err()
    );
    let mut report = json!({"kind":"report","path":REPORT_PATH,"max_age_seconds":120});
    let preview = review
        .act(&team, TEAM, &config, root, prepare_binding(&report)?)
        .await?;
    assert_eq!(
        preview["review"]["startup_reports"][0]["path"],
        report["path"]
    );
    report["path"] = json!(Path::new(REPORT_PATH).with_file_name("..").join("other"));
    assert!(
        review
            .act(&team, TEAM, &config, root, prepare_binding(&report)?)
            .await
            .is_err()
    );
    assert!(root.read_dir()?.next().is_none());
    Ok(())
}

#[tokio::test]
async fn interrupted_setup_requires_exact_fresh_review_without_disclosing_the_orphan() -> Result<()>
{
    let dir = crate::installed::private_tempdir(None)?;
    let root = dir.path();
    let team = PortableTeam::parse(PROJECT, TEAM)?;
    let config = Config::default();
    let mut review = Review::open(&team, TEAM, &config, root).await?;
    let preview = review.act(&team, TEAM, &config, root, prepare()).await?;
    let file = root.join("startup.json");
    let bytes = draft::document_bytes(&preview["review"])?;
    draft::save_private(&file, &bytes)?;
    let mut restored = Review::open(&team, TEAM, &config, root).await?;
    let view = restored.view(&team, &config)?;
    assert_eq!(view["interrupted"], true);
    assert_eq!(view["saved_sources"], json!([]));
    assert!(!view.to_string().contains("private excerpt"));
    assert!(!restored.ready());
    assert!(
        restored
            .act(&team, TEAM, &config, root, authorize(&preview))
            .await
            .is_err()
    );
    let wrong = Action::Prepare {
        bindings: vec![
            Binding::Text {
                text: "different".into(),
            },
            Binding::Skip {},
        ],
    };
    let revised = restored.act(&team, TEAM, &config, root, wrong).await?;
    assert!(
        restored
            .act(&team, TEAM, &config, root, authorize(&revised))
            .await
            .is_err()
    );
    assert_eq!(fs::read(&file)?, bytes);
    let new = restored.act(&team, TEAM, &config, root, prepare()).await?;
    restored
        .act(&team, TEAM, &config, root, authorize(&new))
        .await?;
    assert!(restored.ready());
    Ok(())
}

#[test]
fn registry_accepts_only_an_omitted_or_exact_page_digest() {
    let mut request = json!({"action":"registry","keyword":"example","confirm":"search"});
    assert!(matches!(
        serde_json::from_value::<Action>(request.clone()),
        Ok(Action::Registry(Search { after: None, .. }))
    ));
    let digest = ContentDigest::of_bytes(b"page");
    request["after"] = json!(digest);
    assert!(matches!(
        serde_json::from_value::<Action>(request.clone()),
        Ok(Action::Registry(Search { after: Some(after), .. })) if after == digest
    ));
    let mut extra = request.clone();
    extra["cursor"] = json!("untrusted");
    assert!(serde_json::from_value::<Action>(extra).is_err());
    for invalid in [
        Value::Null,
        json!(0),
        json!(""),
        json!("opaque"),
        json!("a".repeat(63)),
        json!("A".repeat(64)),
        json!({"digest":digest}),
    ] {
        request["after"] = invalid;
        assert!(serde_json::from_value::<Action>(request.clone()).is_err());
    }
}

#[tokio::test]
async fn registry_page_requires_new_confirmation_and_a_known_host_selection() -> Result<()> {
    let dir = crate::installed::private_tempdir(None)?;
    let root = dir.path();
    let team = PortableTeam::parse(PROJECT, TEAM)?;
    let config = Config::default();
    let mut review = Review::open(&team, TEAM, &config, root).await?;
    review.registry = Registry::with_receipt(|| panic!("unexpected registry request"));
    let page = |confirm: &str| {
        Action::Registry(Search {
            keyword: "example".into(),
            confirm: confirm.into(),
            after: Some(ContentDigest::of_bytes(b"unknown")),
        })
    };
    let preview = review.act(&team, TEAM, &config, root, prepare()).await?;
    for (confirm, expected) in [
        ("Search", "Confirm the public keyword before searching."),
        (
            "search",
            "Unknown registry page for this keyword. Start a new search.",
        ),
    ] {
        let error = review
            .act(&team, TEAM, &config, root, page(confirm))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), expected);
    }
    assert!(review.registry.listings()?.is_empty());
    assert!(
        review
            .act(&team, TEAM, &config, root, authorize(&preview))
            .await
            .is_err()
    );
    assert!(!review.ready());
    assert!(root.read_dir()?.next().is_none());

    let preview = review.act(&team, TEAM, &config, root, prepare()).await?;
    review
        .act(&team, TEAM, &config, root, authorize(&preview))
        .await?;
    assert!(review.ready());
    let error = review
        .act(&team, TEAM, &config, root, page("search"))
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "This selection has no missing reads.");
    Ok(())
}

#[tokio::test]
async fn public_discovery_obeys_the_destination_host_before_touching_any_service() -> Result<()> {
    let dir = crate::installed::private_tempdir(None)?;
    let team = PortableTeam::parse(PROJECT, TEAM)?;
    let mut config = Config::default();
    config.confinement.all = Some(meerkat_core::LaunchConfinement::TrustedHost);
    let mut review = Review::open(&team, TEAM, &config, dir.path()).await?;
    let view = review.view(&team, &config)?;
    assert_eq!(view["allow_public"], false);
    assert_eq!(view["profiles"], json!([]));
    for action in [
        Action::Registry(Search {
            keyword: "invalid keyword".into(),
            confirm: "search".into(),
            after: Some(ContentDigest::of_bytes(b"disabled")),
        }),
        Action::LookupAccount {
            url: "https://example.invalid/mcp".into(),
            confirm: "sign in example.invalid".into(),
        },
        Action::Discover {
            url: "https://example.invalid/mcp".into(),
            confirm: "cancel".into(),
        },
        Action::Inspect {
            url: "https://example.invalid/mcp".into(),
            operation: Id::new("get")?,
        },
    ] {
        let error = review
            .act(&team, TEAM, &config, dir.path(), action)
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("disabled by the destination host")
        );
    }
    assert!(dir.path().read_dir()?.next().is_none());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopped_review_replays_live_sources_and_can_fill_the_remaining_read() -> Result<()> {
    let dir = crate::installed::private_tempdir(None)?;
    let root = dir.path();
    let project = "stopped-live-reads";
    let mut source: Value =
        serde_json::from_str(&std::str::from_utf8(TEAM)?.replace(PROJECT, project))?;
    source["requirements"]["needs"] = json!([]);
    let optional = source["requirements"]["may_request"]
        .as_array_mut()
        .unwrap();
    let mut second = optional[0].clone();
    second["resource"] = json!("meeting-notes");
    optional.push(second);
    let bytes = serde_json::to_vec(&source)?;
    let team = PortableTeam::parse(project, &bytes)?;
    let config = Config::default();
    let mut initial = Box::pin(Review::open(&team, &bytes, &config, root)).await?;
    Box::pin(initial.act(&team, &bytes, &config, root, Action::Skip {})).await?;
    let files = initial.files(root)?;
    let host = initial
        .deployment(project, &bytes, &config, &files, None)?
        .with_live_reads();
    let local = Box::pin(host.open_reviewed(root, None, |_| panic!("unexpected account"))).await?;
    let runtime = Box::pin(local.prepared.builder.build()).await?;
    drop(local.live_reads);
    assert!(Box::pin(runtime.shutdown()).await.cleanup_completed());
    drop(runtime);

    let mut stale = Box::pin(Review::open(&team, &bytes, &config, root)).await?;
    let original = stale.view(&team, &config)?;
    assert!(original.get("live_reads").is_none());
    let prior = Box::pin(stale.checked_live_revision(project, &bytes, &config, root)).await?;
    assert_eq!(prior, 0);
    let mut stale_file = Box::pin(Review::open(&team, &bytes, &config, root)).await?;
    let bindings = stale_file.view(&team, &config)?["addition"]["missing"]
        .as_array()
        .unwrap()
        .iter()
        .map(|read| {
            if read["resource"] == "meeting-notes" {
                Binding::Text {
                    text: "unrelated file".into(),
                }
            } else {
                Binding::Skip {}
            }
        })
        .collect();
    let pending =
        Box::pin(stale_file.act(&team, &bytes, &config, root, Action::Prepare { bindings }))
            .await?;
    let host = stale.deployment(project, &bytes, &config, &files, None)?;
    let resumed =
        Box::pin(host.resume_selected(root, &local.selection, |_| panic!("unexpected account")))
            .await?;
    let runtime = Box::pin(resumed.prepared.builder.build()).await?;
    let live = resumed.live_reads.unwrap();
    for resource in ["project-documents", "new-live-scope"] {
        let binding = live.preview(
            "researcher:main",
            "documents.read",
            resource,
            "decision-context",
            json!({
                "url":"https://docs.example.org/private-path", "raw_operation":"search_docs",
                "public_arguments":{"query":"private-query"}, "public_result_kib":16,
                "public_definition_sha256":ContentDigest::of_bytes(b"reviewed"),
            }),
        )?;
        live.commit(binding).await?;
    }
    let new_read = live.rows()[1].clone();
    drop(live);
    assert!(Box::pin(runtime.shutdown()).await.cleanup_completed());
    drop(runtime);

    let stopped = Box::pin(Review::open(&team, &bytes, &config, root)).await?;
    let view = stopped.view(&team, &config)?;
    assert_eq!(view["addition"]["epoch"], original["addition"]["epoch"]);
    for field in ["required", "optional", "local_reads"] {
        assert_eq!(view[field], original[field]);
    }
    // The project-documents binding fills a declared scope. Only the new
    // scope needs a declaration, with the exact tool assigned by the host.
    let extra = json!([{
        "member":"researcher:main", "operation":"documents.read",
        "resource":"new-live-scope", "purpose":"decision-context", "tool":new_read["tool"]
    }]);
    assert_eq!(view["live_reads"], extra);
    // The live inventory changed without altering the generation, epoch
    // or pinned files. Reject a stale planner and an already issued receipt.
    stale.verify_selection(Some(&local.selection), &[])?;
    assert!(
        Box::pin(stale.checked_live_revision(project, &bytes, &config, root))
            .await
            .is_err()
    );
    assert_eq!(
        Box::pin(stopped.checked_live_revision(project, &bytes, &config, root)).await?,
        2
    );
    let launch = stale
        .deployment(project, &bytes, &config, &files, None)?
        .expect_live_revision(prior);
    let result = Box::pin(launch.open_reviewed(root, Some(&local.selection), |_| {
        panic!("unexpected account")
    }))
    .await;
    assert!(matches!(
        result
            .err()
            .unwrap()
            .downcast_ref::<meerkat_connect::portable::selection::SelectionError>(),
        Some(meerkat_connect::portable::selection::SelectionError::Conflict)
    ));
    // Even an unrelated stopped-file approval must be based on the
    // inventory shown to its operator. No new file or pin is saved.
    let authorize_file = Action::Authorize {
        review_id: serde_json::from_value(pending["review_id"].clone())?,
        destination_sha256: serde_json::from_value(pending["destination_sha256"].clone())?,
        confirm: format!("apply {}", pending["epoch"].as_str().unwrap()),
    };
    let error = Box::pin(stale_file.act(&team, &bytes, &config, root, authorize_file))
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "The live reads changed. Review the deployment again."
    );
    assert!(!root.join("reads").exists());
    assert_eq!(view["addition"]["missing"].as_array().unwrap().len(), 1);
    assert_eq!(view["addition"]["missing"][0]["resource"], "meeting-notes");
    let saved = view["saved_sources"].as_array().unwrap();
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0]["resource"], "project-documents");
    assert_eq!(saved[1]["resource"], "new-live-scope");
    assert_eq!(saved[1]["tool"], new_read["tool"]);
    assert_eq!(saved[0]["origin"], "https://docs.example.org");
    for private in ["private-path", "private-query", "public_arguments"] {
        assert!(!view["saved_sources"].to_string().contains(private));
    }

    // A prior package review must expire even though no file or epoch changed.
    let install = Action::InstallPackage {
        review_id: Uuid::new_v4(),
        review_sha256: ContentDigest::of_bytes(b"old review"),
        confirm: String::new(),
    };
    let error = Box::pin(stale.act(&team, &bytes, &config, root, install))
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "Review the current stopped team again.");
    // Retirement and re-approval can restore the exact same active scopes
    // without restoring the previously reviewed tool or event revision.
    {
        let host = stopped.deployment(project, &bytes, &config, &files, None)?;
        let resumed = Box::pin(
            host.resume_selected(root, &local.selection, |_| panic!("unexpected account")),
        )
        .await?;
        let live = resumed.live_reads.unwrap();
        let old = live.rows()[0].clone();
        live.retire(old.clone()).await?;
        let replacement = live.preview(
            "researcher:main",
            "documents.read",
            "project-documents",
            "decision-context",
            old["source"].clone(),
        )?;
        assert_ne!(old["tool"], replacement["tool"]);
        live.commit(replacement).await?;
        assert_eq!(live.rows().len(), 2);
    }
    assert!(
        Box::pin(stopped.checked_live_revision(project, &bytes, &config, root))
            .await
            .is_err()
    );
    let mut stopped = Box::pin(Review::open(&team, &bytes, &config, root)).await?;
    assert_eq!(stopped.live_revision(), 4);
    let duplicate = Action::ExtendRead {
        member: Id::new("researcher:main")?,
        operation: Id::new("documents.read")?,
        resource: Id::new("new-live-scope")?,
        purpose: Id::new("different-purpose")?,
    };
    assert!(
        Box::pin(stopped.act(&team, &bytes, &config, root, duplicate))
            .await
            .is_err()
    );
    let choice = Action::Prepare {
        bindings: vec![Binding::Text {
            text: "local evidence".into(),
        }],
    };
    let preview = Box::pin(stopped.act(&team, &bytes, &config, root, choice)).await?;
    assert_eq!(
        preview["review"]["snapshots"][0]["resource"],
        "meeting-notes"
    );
    let confirm = Action::Authorize {
        review_id: serde_json::from_value(preview["review_id"].clone())?,
        destination_sha256: serde_json::from_value(preview["destination_sha256"].clone())?,
        confirm: format!("apply {}", preview["epoch"].as_str().unwrap()),
    };
    Box::pin(stopped.act(&team, &bytes, &config, root, confirm)).await?;
    let reopened = Box::pin(Review::open(&team, &bytes, &config, root)).await?;
    let view = reopened.view(&team, &config)?;
    assert!(view["addition"].is_null());
    assert_eq!(view["saved_sources"].as_array().unwrap().len(), 3);
    assert_eq!(view["live_reads"], extra);
    assert_eq!(view["optional"], original["optional"]);

    // Retiring the extra scope leaves the declared live binding active.
    // Neither it nor the pinned file should require a live declaration.
    {
        let files = reopened.files(root)?;
        let host = reopened.deployment(project, &bytes, &config, &files, None)?;
        let resumed = Box::pin(
            host.resume_selected(root, &local.selection, |_| panic!("unexpected account")),
        )
        .await?;
        resumed.live_reads.unwrap().retire(new_read).await?;
    }
    let retired = Box::pin(Review::open(&team, &bytes, &config, root)).await?;
    let view = retired.view(&team, &config)?;
    assert!(view.get("live_reads").is_none());
    let saved = view["saved_sources"].as_array().unwrap();
    assert_eq!(saved.len(), 2);
    assert!(
        saved
            .iter()
            .any(|row| row["resource"] == "project-documents")
    );
    assert!(saved.iter().all(|row| row["resource"] != "new-live-scope"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopped_deployment_adds_only_missing_reads_at_the_reviewed_epoch() -> Result<()> {
    let dir = crate::installed::private_tempdir(None)?;
    let root = dir.path();
    let project = "browser-stopped-update";
    let mut source: Value =
        serde_json::from_str(&std::str::from_utf8(TEAM)?.replace(PROJECT, project))?;
    source["requirements"]["needs"] = json!([]);
    let bytes = serde_json::to_vec(&source)?;
    let team = PortableTeam::parse(project, &bytes)?;
    let config = Config::default();
    let mut initial = Review::open(&team, &bytes, &config, root).await?;
    initial
        .act(&team, &bytes, &config, root, Action::Skip {})
        .await?;
    let files = initial.files(root)?;
    let host = initial.deployment(project, &bytes, &config, &files, None)?;
    let local = Box::pin(host.open_reviewed(root, None, |_| panic!("unexpected account"))).await?;
    let runtime = Box::pin(local.prepared.builder.build()).await?;
    assert!(Review::open(&team, &bytes, &config, root).await.is_err());
    assert!(Box::pin(runtime.shutdown()).await.cleanup_completed());
    drop(runtime);

    let mut stopped = Review::open(&team, &bytes, &config, root).await?;
    let mut stale = Review::open(&team, &bytes, &config, root).await?;
    let view = stopped.view(&team, &config)?;
    let addition = &view["addition"];
    assert_eq!(addition["missing"].as_array().unwrap().len(), 1);
    assert_eq!(addition["missing"][0]["resource"], "project-documents");
    assert!(addition["retry_sha256"].is_null());
    let choose = || Action::Prepare {
        bindings: vec![Binding::Text {
            text: "optional evidence".into(),
        }],
    };
    let confirm = |preview: &Value| Action::Authorize {
        review_id: serde_json::from_value(preview["review_id"].clone()).unwrap(),
        destination_sha256: serde_json::from_value(preview["destination_sha256"].clone()).unwrap(),
        confirm: format!("apply {}", preview["epoch"].as_str().unwrap()),
    };
    let preview = stopped.act(&team, &bytes, &config, root, choose()).await?;
    assert_eq!(preview["epoch"], addition["epoch"]);
    assert_eq!(preview["review"]["snapshots"][0]["operator_reviewed"], true);
    assert!(!stopped.ready());
    assert!(
        stopped
            .act(&team, &bytes, &config, root, authorize(&preview))
            .await
            .is_err()
    );
    assert!(
        stopped
            .act(&team, &bytes, &config, root, confirm(&preview))
            .await
            .is_err()
    );
    assert!(!root.join("reads").exists());
    stopped.act(&team, &bytes, &config, root, choose()).await?;
    stopped
        .act(&team, &bytes, &config, root, Action::Skip {})
        .await?;
    assert!(stopped.ready());

    let preview = stopped.act(&team, &bytes, &config, root, choose()).await?;
    let old = stale.act(&team, &bytes, &config, root, choose()).await?;
    stopped
        .act(&team, &bytes, &config, root, confirm(&preview))
        .await?;
    assert!(
        stale
            .act(&team, &bytes, &config, root, confirm(&old))
            .await
            .is_err()
    );
    assert!(!stale.ready());
    let current = stopped.view(&team, &config)?;
    assert_eq!(
        current["additions_sha256"],
        json!([preview["destination_sha256"]])
    );
    assert!(current["addition"].is_null());
    assert_eq!(
        current["saved_sources"],
        json!([{"kind":"excerpt", "member":"researcher:main",
        "operation":"documents.read", "resource":"project-documents", "purpose":"decision-context",
        "tool":preview["review"]["snapshots"][0]["tool"], "operator_reviewed":true}])
    );
    assert!(!current.to_string().contains("optional evidence"));
    assert!(
        stopped
            .act(&team, &bytes, &config, root, choose())
            .await
            .is_err()
    );
    assert!(!root.join("startup.json").exists());
    let files = stopped.files(root)?;
    let deployment = stopped.deployment(project, &bytes, &config, &files, None)?;
    let next = Box::pin(deployment.open_reviewed(root, Some(&local.selection), |_| {
        panic!("unexpected account")
    }))
    .await?;
    assert_eq!(next.prepared.optional_reads.len(), 1);
    assert!(next.prepared.unconfigured_reads.is_empty());
    assert!(next.update.is_none());
    Ok(())
}

#[test]
fn saved_report_and_public_service_inventory_omits_private_details() -> Result<()> {
    let team = PortableTeam::parse(PROJECT, TEAM)?;
    let destination = serde_json::to_vec(&json!({
        "project": PROJECT,
        "startup_reports": [{
            "member": "researcher:main", "operation": "messages.history",
            "purpose": "weekly-summary", "resource": "launch-channel",
            "path": REPORT_PATH, "max_age_seconds": 120, "tool": "report_source"
        }],
        "http_reads": [{
            "member": "researcher:main", "operation": "documents.read",
            "purpose": "decision-context", "resource": "project-documents",
            "server": "connect-2", "tool": "actual_installed_tool",
            "url": "https://learn.microsoft.com/private/path", "raw_operation": "fetch",
            "public_definition_sha256": ContentDigest::of_bytes(b"test"),
            "public_result_kib": 64,
            "public_arguments": {"query": "launch-notes"}
        }]
    }))?;
    let records = crate::catalog(&team, Some(&destination))?;
    let rows = serde_json::to_value(sources::inventory(&team, &records)?)?;
    let saved = rows.as_array().unwrap();
    assert_eq!(saved.len(), 2);
    let report = saved.iter().find(|row| row["kind"] == "report").unwrap();
    assert_eq!(report["max_age_seconds"], 120);
    assert_eq!(report["operator_reviewed"], false);
    let public = saved.iter().find(|row| row["kind"] == "public").unwrap();
    assert_eq!(public["origin"], "https://learn.microsoft.com");
    assert_eq!(public["tool"], "actual_installed_tool");
    assert_eq!(public["public_result_kib"], 64);
    assert!(public.get("public_search_count").is_none());
    assert_eq!(public["operator_reviewed"], true);
    for private in [
        "/private",
        "never-read.json",
        "public_arguments",
        "query",
        "fetch",
        "connect-2",
    ] {
        assert!(!rows.to_string().contains(private));
    }

    let mut document: Value = serde_json::from_slice(&destination)?;
    let read = &mut document["http_reads"][0];
    read["raw_operation"] = json!("search");
    read["public_arguments"] = json!({"locale":"en"});
    read["public_search"] = search();
    let records = crate::catalog(&team, Some(&serde_json::to_vec(&document)?))?;
    let mut expected = rows;
    let saved = expected
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|row| row["kind"] == "public")
        .unwrap();
    saved["public_search_count"] = json!(2);
    assert_eq!(
        serde_json::to_value(sources::inventory(&team, &records)?)?,
        expected
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopped_team_with_no_services_can_review_a_new_local_read() -> Result<()> {
    let dir = crate::installed::private_tempdir(None)?;
    let root = dir.path();
    let project = "browser-new-read";
    let mut source: Value =
        serde_json::from_str(&std::str::from_utf8(TEAM)?.replace(PROJECT, project))?;
    source["requirements"]["needs"] = json!([]);
    source["requirements"]["may_request"] = json!([]);
    let bytes = serde_json::to_vec(&source)?;
    let team = PortableTeam::parse(project, &bytes)?;
    let config = Config::default();
    let mut review = Review::open(&team, &bytes, &config, root).await?;
    let request = json!({"action":"extend_read","member":"researcher:main",
        "operation":"documents.read","resource":"tool-catalog-search","purpose":"fact-check"});
    let extend = || serde_json::from_value::<Action>(request.clone()).unwrap();
    let mut invalid = request.clone();
    invalid["effect"] = json!("write");
    assert!(serde_json::from_value::<Action>(invalid).is_err());
    assert!(
        review
            .act(&team, &bytes, &config, root, extend())
            .await
            .is_err()
    );
    let files = review.files(root)?;
    let local = review.deployment(project, &bytes, &config, &files, None)?;
    let prepared =
        Box::pin(local.open_reviewed(root, None, |_| panic!("unexpected account"))).await?;
    let runtime = Box::pin(prepared.prepared.builder.build()).await?;
    assert!(Box::pin(runtime.shutdown()).await.cleanup_completed());
    drop(runtime);
    let mut stopped = Review::open(&team, &bytes, &config, root).await?;
    let empty = stopped.view(&team, &config)?;
    assert!(empty["addition"].is_null());
    assert!(empty["extend_epoch"].is_string());
    let mut unknown = request.clone();
    unknown["member"] = json!("outsider:main");
    assert!(
        stopped
            .act(
                &team,
                &bytes,
                &config,
                root,
                serde_json::from_value(unknown)?
            )
            .await
            .is_err()
    );
    assert!(stopped.ready());
    stopped.act(&team, &bytes, &config, root, extend()).await?;
    assert!(!stopped.ready());
    let status = stopped.view(&team, &config)?;
    assert_eq!(status["optional"], json!([]));
    assert_eq!(status["addition"]["missing"], json!([]));
    assert_eq!(status["addition"]["epoch"], empty["extend_epoch"]);
    assert!(status.get("extend_epoch").is_none());
    assert_eq!(
        status["addition"]["extension"]["resource"],
        "tool-catalog-search"
    );
    assert!(
        stopped
            .act(
                &team,
                &bytes,
                &config,
                root,
                Action::Prepare {
                    bindings: vec![Binding::Skip {}]
                }
            )
            .await
            .is_err()
    );
    let choice = || Action::Prepare {
        bindings: vec![Binding::Text {
            text: "private local evidence".into(),
        }],
    };
    let preview = stopped.act(&team, &bytes, &config, root, choice()).await?;
    let mut scope = request.clone();
    scope.as_object_mut().unwrap().remove("action");
    assert_eq!(preview["review"]["local_read_v1"], scope);
    let excerpt = &preview["review"]["source"]["snapshots"][0];
    assert_eq!(excerpt["operator_reviewed"], true);
    assert_eq!(excerpt["tool"], "tool_catalog_search_2");
    assert_eq!(excerpt["tool"], status["addition"]["extension"]["tool"]);
    let confirm = |p: &Value| Action::Authorize {
        review_id: serde_json::from_value(p["review_id"].clone()).unwrap(),
        destination_sha256: serde_json::from_value(p["destination_sha256"].clone()).unwrap(),
        confirm: format!("apply {}", p["epoch"].as_str().unwrap()),
    };
    stopped
        .act(&team, &bytes, &config, root, Action::Skip {})
        .await?;
    assert!(stopped.ready());
    assert!(
        stopped
            .act(&team, &bytes, &config, root, confirm(&preview))
            .await
            .is_err()
    );
    assert!(!root.join("reads").exists());
    stopped.act(&team, &bytes, &config, root, extend()).await?;
    let next = stopped.act(&team, &bytes, &config, root, choice()).await?;
    assert_eq!(next["destination_sha256"], preview["destination_sha256"]);
    stopped
        .act(&team, &bytes, &config, root, confirm(&next))
        .await?;
    assert!(stopped.ready());
    assert!(
        stopped
            .act(&team, &bytes, &config, root, extend())
            .await
            .is_err()
    );
    let saved = Review::open(&team, &bytes, &config, root).await?;
    assert_eq!(saved.observed.as_ref().unwrap().0, prepared.selection);
    assert!(saved.destination_sha256().is_none());
    scope["sha256"] = next["destination_sha256"].clone();
    let status = saved.view(&team, &config)?;
    assert_eq!(status["local_reads"], json!([scope]));
    assert!(status.get("live_reads").is_none());
    assert_eq!(status["optional"].as_array().unwrap().len(), 1);
    assert!(status["optional"][0].get("tool").is_none());
    assert!(status["addition"].is_null());
    assert_eq!(status["saved_sources"][0]["tool"], excerpt["tool"]);
    assert!(!status.to_string().contains("private local evidence"));
    assert!(team.plan.requirements()?.next().is_none());
    Ok(())
}

#[tokio::test]
async fn lookup_requires_its_own_domain_confirmation_and_never_accepts_slack_or_private_inputs()
-> Result<()> {
    let dir = crate::installed::private_tempdir(None)?;
    let team = PortableTeam::parse(PROJECT, TEAM)?;
    let config = Config::default();
    let mut review = Review::open(&team, TEAM, &config, dir.path()).await?;
    let preview = review
        .act(&team, TEAM, &config, dir.path(), prepare())
        .await?;
    for (url, domain) in [
        ("https://mcp.slack.com/mcp", "mcp.slack.com"),
        ("https://mcp.slack.com/other", "mcp.slack.com"),
        ("https://mcp.slack.com./mcp", "mcp.slack.com."),
    ] {
        let action = Action::Discover {
            url: url.into(),
            confirm: format!("inspect {domain}"),
        };
        let error = review
            .act(&team, TEAM, &config, dir.path(), action)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("registered Slack"), "{error}");
        assert!(review.inventory.is_none());
    }
    for (url, confirm, reason) in [
        (
            "https://example.invalid",
            "sign in example.invalid",
            "trailing slash",
        ),
        (
            "https://example.invalid/mcp",
            "inspect example.invalid",
            "Confirm the exact domain",
        ),
        (
            "https://example.invalid/mcp",
            "sign in other.invalid",
            "Confirm the exact domain",
        ),
        (
            "https://mcp.slack.com/mcp",
            "sign in mcp.slack.com",
            "registered Slack",
        ),
        (
            "https://mcp.slack.com./mcp",
            "sign in mcp.slack.com.",
            "registered Slack",
        ),
        (
            "https://example.invalid/mcp?a=b",
            "sign in example.invalid",
            "HTTPS service",
        ),
        (
            "https://127.0.0.1/mcp",
            "sign in 127.0.0.1",
            "public domain",
        ),
    ] {
        let action = Action::LookupAccount {
            url: url.into(),
            confirm: confirm.into(),
        };
        let error = review
            .act(&team, TEAM, &config, dir.path(), action)
            .await
            .unwrap_err();
        assert!(error.to_string().contains(reason), "{error}");
    }
    assert!(
        review
            .act(&team, TEAM, &config, dir.path(), authorize(&preview))
            .await
            .is_err()
    );
    assert!(dir.path().read_dir()?.next().is_none());
    let request = json!({"action":"lookup_account", "url":"https://example.invalid/mcp", "confirm":"sign in example.invalid"});
    assert!(serde_json::from_value::<Action>(request.clone()).is_ok());
    for field in ["account", "callback", "token", "operation", "server"] {
        let mut extra = request.clone();
        extra[field] = json!("unexpected");
        assert!(serde_json::from_value::<Action>(extra).is_err());
    }
    Ok(())
}
