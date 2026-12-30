use super::*;
use meerkat::test_fixtures::mcp_oauth::{
    AccountEvidence, McpOAuthFixture, SUBJECT, follow_authorize_url,
};
use meerkat_core::ToolAudience;

fn browser() -> impl FnOnce(String) -> std::io::Result<()> {
    let handle = tokio::runtime::Handle::current();
    move |url| handle.block_on(follow_authorize_url(&url))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verified_account_and_no_hints_for_empty_schema_and_no_reuse() {
    let peer = McpOAuthFixture::spawn().await.unwrap();
    let url = peer.mcp_url();
    for count in 1..=2 {
        let response = lookup_with("launch-brief", &Config::default(), &url, |_| browser()).await;
        assert_eq!(
            response,
            json!({"url":url, "account":SUBJECT, "operations":["echo"]})
        );
        // The same project and URL still need a fresh registration and sign-in.
        let paths = peer.request_paths();
        for path in ["/register", "/authorize", "/token", "/userinfo"] {
            assert_eq!(paths.iter().filter(|p| p.as_str() == path).count(), count);
        }
        assert!(paths.iter().any(|p| p == "/mcp"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_userinfo_refuses_before_registration_browser_or_listing() {
    let peer = McpOAuthFixture::spawn_with(AccountEvidence::NoUserInfo)
        .await
        .unwrap();
    let url = peer.mcp_url();
    let response = lookup_with("launch-brief", &Config::default(), &url, |_| browser()).await;
    assert_eq!(response, json!({"url":url, "lookup_failed":"verification"}));
    let paths = peer.request_paths();
    assert!(
        paths
            .iter()
            .any(|p| p == "/.well-known/openid-configuration")
    );
    assert!(!paths.iter().any(|p| matches!(
        p.as_str(),
        "/register" | "/authorize" | "/token" | "/userinfo" | "/mcp"
    )));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsuccessful_login_does_not_list_or_return_provider_details() {
    let peer = McpOAuthFixture::spawn().await.unwrap();
    let url = peer.mcp_url();
    let config = Config::default();
    let failed = lookup_with("launch-brief", &config, &url, |_| {
        |s: String| Err(std::io::Error::other(s))
    })
    .await;
    assert_eq!(failed, json!({"url":url, "lookup_failed":"sign_in"}));
    peer.fail_token_exchange(true);
    let refused = lookup_with("launch-brief", &config, &url, |_| browser()).await;
    assert_eq!(refused, failed);
    assert!(peer.request_paths().iter().any(|p| p == "/token"));
    assert!(!peer.request_paths().iter().any(|p| p == "/mcp"));
}

#[test]
fn only_a_bounded_printable_subject_is_offered() {
    assert!(valid_subject("User!#-_/=?"));
    assert!(valid_subject(&"a".repeat(255)));
    for account in ["", "x y", "x\n", "é", "x\u{7f}", &"a".repeat(256)] {
        assert!(!valid_subject(account));
    }
}

fn tool(name: &str) -> Arc<ToolDef> {
    Arc::new(ToolDef::new(name, "private definition", json!({})))
}

#[test]
fn listing_is_bounded_and_unambiguous_and_excludes_non_model_tools() {
    let hidden = Arc::new(ToolDef::new("hidden", "", json!({})).with_audience(ToolAudience::App));
    let visible = [tool("_example-1.v2"), hidden.clone(), tool("0")];
    assert_eq!(
        listing("url", "account", &visible).unwrap()["operations"],
        json!(["_example-1.v2", "0"])
    );
    assert!(listing("url", "account", &[hidden, tool("hidden")]).is_err());
    assert!(listing("url", "account", &[]).is_err());
    for invalid in ["", "-one", ".one", "one/two", "x y", "é", &"a".repeat(65)] {
        assert!(listing("url", "account", &[tool("ok"), tool(invalid)]).is_err());
    }
    let mut many = (0..128)
        .map(|i| tool(&format!("{i:064}")))
        .collect::<Vec<_>>();
    assert_eq!(
        listing("url", "account", &many).unwrap()["operations"]
            .as_array()
            .unwrap()
            .len(),
        128
    );
    many.push(tool("extra"));
    assert!(listing("url", "account", &many).is_err());
}

#[test]
fn only_structural_hints_for_model_visible_operations_survive() {
    let schema = json!({
        "type":"object", "additionalProperties":false, "title":"private name",
        "description":"private detail", "required":["count", "item_id"],
        "properties":{
            "count":{"type":"integer", "minimum":1, "default":42},
            "include-archived":{"type":"boolean", "examples":[true]},
            "item_id":{"type":"string", "description":"private documentation",
                "enum":["private value"], "default":"private value"}
        }
    });
    let read = |name: &str, audience| {
        Arc::new(ToolDef::new(name, "private definition", schema.clone()).with_audience(audience))
    };
    let result = listing(
        "url",
        "account",
        &[
            read("app", ToolAudience::App),
            tool("no_hints"),
            read("read", ToolAudience::ModelAndApp),
            read("hidden", ToolAudience::Hidden),
        ],
    )
    .unwrap();
    assert_eq!(
        result,
        json!({
            "url":"url", "account":"account", "operations":["no_hints","read"],
            "inputs":[{"operation":"read", "fields":[
                {"name":"count","type":"integer","required":true},
                {"name":"include-archived","type":"boolean","required":false},
                {"name":"item_id","type":"string","required":true}
            ]}]
        })
    );
}

#[test]
fn unsupported_or_sensitive_input_omits_the_entire_hint_but_not_the_operation() {
    let plain = json!({"type":"object", "properties":{"item":{"type":"string"}}});
    let check = |schema| {
        let read = Arc::new(ToolDef::new("read", "private", schema));
        assert_eq!(
            listing("url", "account", &[read]).unwrap(),
            json!({"url":"url", "account":"account", "operations":["read"]})
        );
    };
    for (key, value) in [
        ("type", json!("array")),
        ("required", json!(["missing"])),
        ("required", json!(["item", "item"])),
        ("required", json!([1])),
        ("required", json!("item")),
        ("additionalProperties", json!({"type":"string"})),
        ("patternProperties", json!({})),
        ("dependentRequired", json!({"item":["another"]})),
        ("minProperties", json!(1)),
        ("if", json!({})),
        ("allOf", json!([])),
        ("$ref", json!("#")),
    ] {
        let mut schema = plain.clone();
        schema[key] = value;
        check(schema);
    }
    for property in [
        json!(true),
        json!({}),
        json!({"type":"object"}),
        json!({"type":"number"}),
        json!({"type":["string","null"]}),
        json!({"type":"array"}),
        json!({"type":"string","$ref":"#"}),
        json!({"type":"integer","oneOf":[]}),
        json!({"type":"string","writeOnly":true}),
        json!({"type":"string","format":"password"}),
        json!({"type":"string","x-sensitive":true}),
    ] {
        let mut schema = plain.clone();
        schema["properties"]["extra"] = property;
        check(schema);
    }
    for name in [
        "",
        "_id",
        "1id",
        "one.two",
        "x y",
        "é",
        &"a".repeat(65),
        "API_Key",
        "client-secret",
        "Password",
        "accessToken",
        "user_credential",
        "authorization",
        "privateKey",
        "SessionCookie",
    ] {
        let mut schema = plain.clone();
        schema["properties"][name] = json!({"type":"string"});
        check(schema);
    }
}

#[test]
fn budget_skips_whole_tools_and_still_allows_later_smaller_hints() {
    let read = |name: &str, size: usize| {
        let mut schema = json!({"type":"object", "properties":{}});
        for i in 0..size {
            schema["properties"][format!("f{i:063}")] = json!({"type":"boolean"});
        }
        Arc::new(ToolDef::new(name, "", schema))
    };
    let mut tools = (0..7)
        .map(|i| read(&format!("read{i}"), 16))
        .collect::<Vec<_>>();
    tools.extend([
        read("oversize", 17),
        read("before", 15),
        read("skip", 2),
        read("last", 1),
        read("after", 1),
    ]);
    let result = listing("url", "account", &tools).unwrap();
    assert_eq!(result["operations"].as_array().unwrap().len(), tools.len());
    let hints = result["inputs"].as_array().unwrap();
    assert_eq!(hints.len(), 9);
    assert_eq!(hints[7]["operation"], "before");
    assert_eq!(hints[8]["operation"], "last");
    assert_eq!(
        hints
            .iter()
            .map(|hint| hint["fields"].as_array().unwrap().len())
            .sum::<usize>(),
        128
    );
}
