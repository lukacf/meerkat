//! Structural mutation gates for the declared-versus-resolved capability
//! invariant's first-party composition coverage.
//!
//! Behavioral fresh/resume and category-mutation tests live beside the
//! private wrapper implementation. These assertions make the production
//! gateway roots fail if either persistent or ephemeral composition bypasses
//! `MobBootstrapSpec::new` (a root calls it, or `MobBootstrapSpec::declared`,
//! which calls it), or if the wrapper stops evaluating after the inner
//! service has materialized the live catalog.
//!
//! A launch over a declared store hands its wrapped service to the launch's
//! composition, and the mob set builds the launch mob through that
//! composition: both lines of that hand-over are pinned here. Not read by
//! this guard: what the mob set's own build of a mob does with the builder
//! the composition returns. Not seen by it either: a root that builds the
//! spec by a struct literal, and a root built in another file than the two
//! gateways' sources.
//!
//! The rows on wrappers that must forward a provided trait method stand
//! here too: the session service wrappers' forwards, the list of every
//! `BinaryBlobStore` implementor in this package with what it does about
//! `stored_size`, which reads the package's source tree when it runs, and
//! the schedule mob hosts of this package, each of which says what it does
//! about every method of its trait; that row reads the package's source
//! tree, and the trait's methods from the facade file that declares the
//! trait, when it runs. So does the row on the implementors that write
//! `#[async_trait]`'s expansion out by hand: each such method hands on to
//! its own helper, for every trait of the row's table.

#![allow(clippy::expect_used, clippy::panic)]

const RUNTIME_SOURCE: &str = include_str!("../src/mob_handle_runtime.rs");
const BUILDER_SOURCE: &str = include_str!("../src/unified_runtime/builder.rs");
const META_GATEWAY_SOURCE: &str = include_str!("../src/bin/meta_gateway.rs");
/// The stdin-RPC gateway lives in the library; its binary only delegates.
const RPC_GATEWAY_SOURCE: &str = include_str!("../src/rpc_gateway.rs");
const SCHEDULE_WIRING_SOURCE: &str = include_str!("../src/schedule_wiring.rs");

fn occurrences(haystack: &str, needle: &str) -> usize {
    haystack.match_indices(needle).count()
}

/// Every call of a `MobBootstrapSpec` constructor in `source`, by the
/// constructor's name: each `MobBootstrapSpec::<name>(`. A mention without
/// the opening parenthesis (a comment that names a constructor) is no call.
fn spec_constructor_calls(source: &str) -> std::collections::BTreeMap<&str, usize> {
    const PREFIX: &str = "MobBootstrapSpec::";
    let mut calls = std::collections::BTreeMap::new();
    for (at, _) in source.match_indices(PREFIX) {
        let rest = &source[at + PREFIX.len()..];
        let name_len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        if name_len > 0 && rest[name_len..].starts_with('(') {
            *calls.entry(&rest[..name_len]).or_insert(0) += 1;
        }
    }
    calls
}

/// `source` without its test modules, so a count sees production composition
/// roots only, not test fixtures that compose a spec the same way. A test
/// module is a `#[cfg(test)]` line, any further one-line attributes, and
/// `mod <name> {`, all at column 0 and whatever the name. A rustfmt-formatted
/// module indents its whole body, so its closing brace is the first later
/// line that is exactly `}`. Taking the FIRST such line can only end a cut
/// early (a column-0 `}` inside a raw string), which leaves test code in and
/// fails an exact count loudly; it can never swallow production code. An
/// out-of-line `mod name;`, or an attribute this does not recognise, keeps
/// the text, which can only over-count.
fn production_source(source: &str) -> String {
    const CFG_TEST: &str = "#[cfg(test)]\n";
    let mut production = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(start) = rest.find(CFG_TEST) {
        let at_line_start = start == 0 || rest[..start].ends_with('\n');
        let mut item = &rest[start + CFG_TEST.len()..];
        while item.starts_with("#[") {
            match item.find('\n') {
                Some(end) if item[..end].ends_with(']') => item = &item[end + 1..],
                _ => break,
            }
        }
        let name_len = item.strip_prefix("mod ").map_or(0, |name| {
            name.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(name.len())
        });
        let header_len = "mod ".len() + name_len + " {".len();
        if !at_line_start || name_len == 0 || !item["mod ".len() + name_len..].starts_with(" {\n") {
            // Not an inline test module: keep it and look further.
            let kept = start + CFG_TEST.len();
            production.push_str(&rest[..kept]);
            rest = &rest[kept..];
            continue;
        }
        production.push_str(&rest[..start]);
        // From the newline that opens the body, so an empty body closes too.
        let body = &item[header_len..];
        let end = body.find("\n}\n").expect("test module closes") + "\n}\n".len();
        rest = &body[end..];
    }
    production.push_str(rest);
    production
}

#[test]
fn bootstrap_constructor_installs_the_post_materialization_wrapper() {
    let constructor = RUNTIME_SOURCE
        .split("impl MobBootstrapSpec {")
        .nth(1)
        .expect("MobBootstrapSpec impl")
        .split("pub fn dispatch_taint_slot")
        .next()
        .expect("constructor section");
    assert!(constructor.contains("PreBuildMobSessionService"));
    assert!(constructor.contains("inner: session_service"));

    let delegated_create = RUNTIME_SOURCE
        .split("macro_rules! delegate_mob_session_service")
        .nth(1)
        .expect("delegation macro")
        .split("async fn start_turn")
        .next()
        .expect("create_session implementation");
    let prepare = delegated_create
        .find("prepare_create_request")
        .expect("capture resolved declaration before materialization");
    let materialize = delegated_create
        .find("self.inner.create_session")
        .expect("inner materialization");
    let evaluate = delegated_create
        .find("complete_create")
        .expect("post-materialization evaluation");
    assert!(prepare < materialize && materialize < evaluate);
}

/// Both gateways build their persistent and their ephemeral root through
/// the constructor that installs the wrapper: `MobBootstrapSpec::new`, or
/// `MobBootstrapSpec::declared`, which is `new` over a store that is
/// declared and not opened. The counts are exact and name every constructor
/// the production text calls, so a root built by another constructor, and a
/// root added or removed, fails here.
#[test]
fn both_gateways_funnel_persistent_and_ephemeral_roots_through_the_choke() {
    let declared = RUNTIME_SOURCE
        .split("pub fn declared(")
        .nth(1)
        .expect("the declared constructor")
        .split("\n    }\n")
        .next()
        .expect("the declared constructor's body");
    assert!(
        declared.contains("Self::new("),
        "the declared constructor must build its spec through the common wrapper: {declared}"
    );
    assert!(
        !declared.contains("session_service =") && !declared.contains("with_session_service"),
        "the declared constructor must keep the session service the common wrapper built: \
         {declared}"
    );

    let meta_gateway = production_source(META_GATEWAY_SOURCE);
    assert_eq!(
        spec_constructor_calls(&meta_gateway),
        std::collections::BTreeMap::from([("declared", 2)]),
        "meta_gateway persistent and ephemeral roots must both use the common wrapper: each \
         declares its mob's store"
    );
    assert_eq!(
        occurrences(&meta_gateway, "MobBootstrapSpec::"),
        3,
        "meta_gateway names the spec's paths three times: its two roots, and one comment \
         that says what `MobBootstrapSpec::ephemeral` does not accept; any other path is a \
         root or a hand-over this guard has not judged"
    );
    let rpc_gateway = production_source(RPC_GATEWAY_SOURCE);
    assert_eq!(
        spec_constructor_calls(&rpc_gateway),
        std::collections::BTreeMap::from([("declared", 2), ("new", 1)]),
        "rpc_gateway persistent and ephemeral roots must both use the common wrapper: the \
         persistent root declares its mob's store or opens it itself, the ephemeral root \
         declares a store in memory"
    );
    assert_eq!(
        occurrences(&rpc_gateway, "MobBootstrapSpec::"),
        3,
        "rpc_gateway names the spec's paths three times, each a root's call; any other path \
         is a root or a hand-over this guard has not judged"
    );
}

/// A launch hands the service the common wrapper built to its composition,
/// and the composition gives it to every mob the launch's mob set builds:
/// the launch mob of a declared store and each mob beside it.
#[test]
fn the_launchs_composition_takes_and_hands_on_the_wrapped_service() {
    let made = RUNTIME_SOURCE
        .split("fn launch_mob_composition(&self) -> LaunchMobComposition {")
        .nth(1)
        .expect("the launch's composition is made from the spec")
        .split("\n    }\n")
        .next()
        .expect("the function's body");
    assert!(
        made.contains("session_service: self.session_service.clone(),"),
        "the composition must take the spec's own session service: {made}"
    );
    let configure = RUNTIME_SOURCE
        .split("impl LaunchMobComposition {")
        .nth(1)
        .expect("the composition's own functions")
        .split("\n    fn configure(")
        .nth(1)
        .expect("the composition configures a mob's builder")
        .split("\n    }\n")
        .next()
        .expect("the function's body");
    assert!(
        configure.contains(".with_session_service(self.session_service.clone())"),
        "every mob the composition builds must take the composition's session service"
    );
}

/// The count of constructor calls is by name and skips a mention that is no
/// call.
#[test]
fn spec_constructor_calls_are_counted_by_name() {
    let source = "MobBootstrapSpec::declared(a); MobBootstrapSpec::new(b);\n// \
                  MobBootstrapSpec::ephemeral is not called\nMobBootstrapSpec::declared(c)";
    assert_eq!(
        spec_constructor_calls(source),
        std::collections::BTreeMap::from([("declared", 2), ("new", 1)])
    );
}

/// The production view strips exactly the test module: every production
/// root survives, and a fixture inside `mod tests` is not counted.
#[test]
fn production_source_strips_only_the_test_module() {
    let source = "fn root() { MobBootstrapSpec::new(a) }\n#[cfg(test)]\nmod tests {\n    fn fixture() {\n        MobBootstrapSpec::new(b);\n    }\n}\nfn later_root() { MobBootstrapSpec::new(c) }\n";
    let production = production_source(source);
    assert_eq!(occurrences(&production, "MobBootstrapSpec::new("), 2);
    assert!(production.contains("new(a)") && production.contains("new(c)"));
    assert!(!production.contains("fixture"));
}

/// Every test module is stripped whatever its name, also behind further
/// attributes, while the production roots before, between and after them
/// survive. An out-of-line `mod name;` has no body and strips nothing.
#[test]
fn production_source_strips_every_test_module() {
    let source = concat!(
        "fn root() { MobBootstrapSpec::new(a) }\n",
        "#[cfg(test)]\nmod tests {\n    fn fixture() {\n        MobBootstrapSpec::new(b);\n    }\n}\n",
        "fn middle_root() { MobBootstrapSpec::new(c) }\n",
        "#[cfg(test)]\nmod callback_tests {\n    fn other_fixture() {\n        MobBootstrapSpec::new(d);\n    }\n}\n",
        "#[cfg(test)]\n#[allow(clippy::expect_used)]\nmod allowed_tests {\n    fn allowed_fixture() {\n        MobBootstrapSpec::new(e);\n    }\n}\n",
        "#[cfg(test)]\nmod declared_elsewhere;\n",
        "fn later_root() { MobBootstrapSpec::new(f) }\n",
    );
    let production = production_source(source);
    assert_eq!(occurrences(&production, "MobBootstrapSpec::new("), 3);
    for root in ["new(a)", "new(c)", "new(f)"] {
        assert!(production.contains(root), "production root {root} survives");
    }
    assert!(!production.contains("fixture"));
    assert!(production.contains("mod declared_elsewhere;"));
}

#[test]
fn unified_builder_roots_funnel_through_wrapped_stock_constructors() {
    assert!(
        BUILDER_SOURCE.contains("MobBootstrapSpec::persistent_inner_with_provider_stores("),
        "builder root must retain the persistent stock constructor"
    );
    // Both ephemeral roots (definition-based and scratch) use the provider-
    // store constructor, which threads the host's native grant configuration.
    assert_eq!(
        occurrences(
            BUILDER_SOURCE,
            "MobBootstrapSpec::ephemeral_runtime_backed_with_provider_stores("
        ),
        2,
        "builder roots must retain both ephemeral stock constructors"
    );
    // The persistent root chains its mob storage provenance onto the
    // wrapped spec, so the call is matched without its statement end.
    assert_eq!(
        occurrences(
            RUNTIME_SOURCE,
            "Self::with_base_layer(definition, storage, session_service, no_op_pre_build_hook())"
        ),
        3,
        "every stock constructor used by the builder must install the common wrapper"
    );
    // Each wraps the concrete service first, with its own hook followed by
    // the refusal of an unresolved document MCP marker.
    assert_eq!(
        occurrences(
            RUNTIME_SOURCE,
            "let hook = refusing_unresolved_document_markers(hook);"
        ),
        3,
        "every stock constructor must refuse an unresolved marker after its hook"
    );
}

#[test]
fn wrapper_does_not_skip_resume_materializations() {
    let delegation = RUNTIME_SOURCE
        .split("macro_rules! delegate_mob_session_service")
        .nth(1)
        .expect("delegation macro")
        .split("delegate_mob_session_service!(PreBuildMobSessionService)")
        .next()
        .expect("delegation implementation");
    assert!(
        !delegation.contains("resume_session.is_some"),
        "capability evaluation must not be gated out for either fresh or resumed requests"
    );
    assert_eq!(
        occurrences(delegation, "prepare_create_request(req).await?"),
        6,
        "ordinary, runtime-boundary, exact-witness, and archived-resume creation paths must all capture declared intent"
    );
    assert_eq!(
        occurrences(
            delegation,
            "complete_create(result, context, capability_context)"
        ),
        6,
        "every creation path must compare after successful materialization"
    );
}

/// Both production `MobSessionService` wrappers forward the cold-predecessor
/// settlement to the service they wrap. Its trait default refuses typed and
/// touches nothing, so a wrapper without the forward compiles and silently
/// refuses every settlement. The behavioral row is
/// `mob_session_wrappers_forward_the_cold_predecessor_settlement`.
#[test]
fn both_wrappers_forward_the_cold_predecessor_settlement() {
    const FORWARD: &str = ".settle_cold_predecessor_with_mob_lifecycle_authority_before(";
    let production = production_source(RUNTIME_SOURCE);
    let delegation = production
        .split("macro_rules! delegate_mob_session_service")
        .nth(1)
        .expect("delegation macro")
        .split("delegate_mob_session_service!(PreBuildMobSessionService)")
        .next()
        .expect("delegation implementation");
    assert_eq!(
        occurrences(delegation, FORWARD),
        1,
        "the delegation macro forwards the settlement to its inner service"
    );
    let after_create = production
        .split("impl MobSessionService for AfterCreateMobSessionService {")
        .nth(1)
        .expect("after-create wrapper")
        .split("\n}\n")
        .next()
        .expect("after-create implementation");
    assert_eq!(
        occurrences(after_create, FORWARD),
        1,
        "the after-create wrapper forwards the settlement to its inner service"
    );
}

/// Both production `MobSessionService` wrappers forward a mob member's
/// operator-instruction delivery, its release, its read and a dormant resume
/// seat's member binding to the service they wrap. Their trait defaults
/// refuse typed (`durability_unavailable`, `Unsupported`), so a wrapper
/// without a forward compiles and blocks every member's operator
/// instructions behind it, or refuses its dormant resume seats over a host's
/// session.
#[test]
fn both_wrappers_forward_the_member_instruction_methods() {
    const FORWARDS: [&str; 4] = [
        ".record_member_instruction_target(",
        ".release_member_instruction_target(",
        ".read_member_instructions(",
        ".bind_seated_member_session(",
    ];
    let production = production_source(RUNTIME_SOURCE);
    let delegation = production
        .split("macro_rules! delegate_mob_session_service")
        .nth(1)
        .expect("delegation macro")
        .split("delegate_mob_session_service!(PreBuildMobSessionService)")
        .next()
        .expect("delegation implementation");
    let after_create = production
        .split("impl MobSessionService for AfterCreateMobSessionService {")
        .nth(1)
        .expect("after-create wrapper")
        .split("\n}\n")
        .next()
        .expect("after-create implementation");
    for forward in FORWARDS {
        assert_eq!(
            occurrences(delegation, forward),
            1,
            "the delegation macro forwards {forward} to its inner service"
        );
        assert_eq!(
            occurrences(after_create, forward),
            1,
            "the after-create wrapper forwards {forward} to its inner service"
        );
    }
}

/// Both production `MobSessionService` wrappers forward the cold settle of a
/// member session's owed compaction projections, and the stdin-RPC gateway's
/// agent builder forwards the builder seam that settle finalizes through.
/// The trait defaults refuse both typed for a service that keeps durable
/// sessions, so a wrapper without the forward compiles and leaves the
/// compaction a dormant member owes unsettled when its session ends.
#[test]
fn every_wrapper_forwards_the_owed_compaction_settle() {
    const SETTLE: &str = ".settle_owed_compaction_projections(";
    const FINALIZE: &str = ".finalize_absent_session_compaction_stages(";
    let production = production_source(RUNTIME_SOURCE);
    let delegation = production
        .split("macro_rules! delegate_mob_session_service")
        .nth(1)
        .expect("delegation macro")
        .split("delegate_mob_session_service!(PreBuildMobSessionService)")
        .next()
        .expect("delegation implementation");
    let after_create = production
        .split("impl MobSessionService for AfterCreateMobSessionService {")
        .nth(1)
        .expect("after-create wrapper")
        .split("\n}\n")
        .next()
        .expect("after-create implementation");
    assert_eq!(
        occurrences(delegation, SETTLE),
        1,
        "the delegation macro forwards the owed compaction settle to its inner service"
    );
    assert_eq!(
        occurrences(after_create, SETTLE),
        1,
        "the after-create wrapper forwards the owed compaction settle to its inner service"
    );
    assert_eq!(
        occurrences(&production_source(RPC_GATEWAY_SOURCE), FINALIZE),
        1,
        "the stdin-RPC gateway's agent builder forwards the compaction stage finalization"
    );
}

/// Every `.rs` file below `dir`, with its text.
fn rust_sources(dir: &std::path::Path, into: &mut Vec<(std::path::PathBuf, String)>) {
    for entry in std::fs::read_dir(dir).expect("a source directory") {
        let path = entry.expect("a directory entry").path();
        if path.is_dir() {
            rust_sources(&path, into);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let text = std::fs::read_to_string(&path).expect("a source file");
            into.push((path, text));
        }
    }
}

/// The start of the `impl` header that holds the text at `at`: the nearest
/// line at or before it that begins, after its indentation, with `impl`,
/// with no brace and no semicolon between that line's start and `at`. A
/// comment line is no header.
fn impl_header_start(text: &str, at: usize) -> Option<usize> {
    let mut line_start = text[..at].rfind('\n').map_or(0, |newline| newline + 1);
    if text[line_start..at].trim_start().starts_with("//") {
        return None;
    }
    loop {
        let span = &text[line_start..at];
        if span.contains(['{', '}', ';']) {
            return None;
        }
        if span.trim_start().starts_with("impl") {
            return Some(line_start);
        }
        if line_start == 0 {
            return None;
        }
        line_start = text[..line_start - 1]
            .rfind('\n')
            .map_or(0, |newline| newline + 1);
    }
}

/// Every `<trait_name> for <Name>` in `text`, a comment's included: where
/// the trait's name starts and where the name after `for` starts. The
/// trait's name stands as a whole word, and any whitespace, a line break
/// included, may stand between it and `for`: rustfmt breaks a long header
/// there.
fn trait_for_mentions(text: &str, trait_name: &str) -> Vec<(usize, usize)> {
    let mut mentions = Vec::new();
    for (at, _) in text.match_indices(trait_name) {
        let whole_word = !text[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let after = &text[at + trait_name.len()..];
        let Some(after_for) = after.trim_start().strip_prefix("for") else {
            continue;
        };
        let spaced =
            after.starts_with(char::is_whitespace) && after_for.starts_with(char::is_whitespace);
        if whole_word && spaced {
            mentions.push((at, text.len() - after_for.trim_start().len()));
        }
    }
    mentions
}

/// The `impl ... <trait_name> for <Name>` headers this reading sees in
/// `text`: where each one's `impl` line starts and where the implementor's
/// name starts ([`trait_for_mentions`], those that stand in an `impl`
/// header). The `impl` line may stand above the trait's name, where rustfmt
/// broke a long parameter list over lines. Not seen: a header whose text
/// before the trait's name holds a brace or a semicolon (an array type with
/// its length in the parameters, for one).
fn trait_impl_headers(text: &str, trait_name: &str) -> Vec<(usize, usize)> {
    trait_for_mentions(text, trait_name)
        .into_iter()
        .filter_map(|(at, name)| Some((impl_header_start(text, at)?, name)))
        .collect()
}

/// The `impl ... BinaryBlobStore for <Name>` headers this reading sees in
/// `text` ([`trait_impl_headers`]).
fn binary_blob_store_headers(text: &str) -> Vec<(usize, usize)> {
    trait_impl_headers(text, "BinaryBlobStore")
}

/// The implementors of `BinaryBlobStore` in the production text of
/// `source`, each with whether its impl block defines `stored_size`. An
/// implementor is an `impl` header that names `BinaryBlobStore for <Name>`
/// ([`binary_blob_store_headers`]); its block ends at the first later line
/// that is a closing brace at the `impl` line's own indentation, as rustfmt
/// writes it. A mention in a comment is no implementor. Test modules are
/// cut by [`production_source`]; a test double in an out-of-line test
/// module's own file is not cut and is found.
fn binary_blob_store_impls(source: &str) -> Vec<(String, bool)> {
    if binary_blob_store_headers(source).is_empty() {
        return Vec::new();
    }
    let production = production_source(source);
    let mut found = Vec::new();
    for (impl_line, name) in binary_blob_store_headers(&production) {
        let header = &production[impl_line..];
        let indentation = &header[..header.len() - header.trim_start().len()];
        let rest = &production[name..];
        let name_len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let block_end = format!("\n{indentation}}}\n");
        let block = rest.split(block_end.as_str()).next().unwrap_or(rest);
        found.push((
            rest[..name_len].to_string(),
            block.contains("fn stored_size("),
        ));
    }
    found
}

/// Every implementor of `BinaryBlobStore` that this row's reading finds
/// below this package's `src` is named here with what it does about
/// `stored_size`. The method's provided body states no size, which is right
/// for a store that cannot know one without reading and wrong for a store
/// that wraps another `BinaryBlobStore`: such a wrapper compiles without
/// the method and then hides the size its inner store states, so every
/// bounded read through the base64 face reads the blob. An implementor the
/// reading finds fails this row until it is named here with its decision; a
/// wrapper of another `BinaryBlobStore` is named with `true` and forwards.
///
/// Not seen: an implementor in another package, or in this package's
/// `tests` or `examples`; an implementor of the trait imported under
/// another name (`use ... BinaryBlobStore as Store`); an impl written by a
/// macro call; a header whose text before the trait's name holds a brace or
/// a semicolon; and whether a body that defines the method forwards rightly
/// (the behavioural rows are in `blob_store::tests`).
#[test]
fn every_binary_blob_store_says_what_it_does_about_the_stored_size() {
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR").map_or_else(
        || env!("CARGO_MANIFEST_DIR").into(),
        std::path::PathBuf::from,
    );
    let mut sources = Vec::new();
    rust_sources(&manifest_dir.join("src"), &mut sources);
    assert!(
        sources.len() > 50,
        "the package's sources are read: {} files below {}",
        sources.len(),
        manifest_dir.display()
    );
    let mut found = std::collections::BTreeMap::new();
    for (path, text) in &sources {
        for (name, defines_stored_size) in binary_blob_store_impls(text) {
            let file = path
                .strip_prefix(&manifest_dir)
                .unwrap_or(path)
                .display()
                .to_string();
            assert!(
                found
                    .insert(name.clone(), (file.clone(), defines_stored_size))
                    .is_none(),
                "{name} implements BinaryBlobStore twice ({file})"
            );
        }
    }
    let expected = std::collections::BTreeMap::from([
        // Knows a blob's size without its bytes, and states it.
        (
            "ObjectStoreBlobStore".to_string(),
            ("src/blob_store.rs".to_string(), true),
        ),
        // The binary face over a meerkat `BlobStore`. It wraps no
        // `BinaryBlobStore`, and the store it wraps has no size question to
        // forward to: it cannot know a size without reading.
        (
            "BinaryBlobStoreAdapter".to_string(),
            ("src/blob_store.rs".to_string(), false),
        ),
        // The store of one mob a host created, over a directory of its
        // own: it wraps an `ObjectStoreBlobStore` it opens at the mob's
        // first write and forwards the question to it; a mob that wrote
        // nothing holds no blob and has no size to state.
        (
            "HostedMobBlobStore".to_string(),
            ("src/host_blob_stores.rs".to_string(), true),
        ),
        // The raw-bytes store of one mob a host created, which reads
        // through to the launch's store for a blob the mob's own does not
        // hold: it asks the mob's own store, and where that states no size
        // or holds no such blob, the launch's.
        (
            "ReadsThroughToTheLaunch".to_string(),
            ("src/host_blob_stores.rs".to_string(), true),
        ),
    ]);
    assert_eq!(
        found, expected,
        "an implementor of BinaryBlobStore is not named here, or changed what it does about \
         stored_size (name, file, whether it defines the method). A store that wraps another \
         BinaryBlobStore must forward stored_size to it; name every implementor here with its \
         decision"
    );
}

/// The implementors are found by their headers, with their decision: a
/// header on one line, a header rustfmt broke before `for`, a header whose
/// parameter list is broken over lines so that its `impl` line stands above
/// the trait's name, a header with a where clause that names the trait
/// again, and a header inside a module. No implementors: a mention in a
/// comment, a bound, a trait whose longer name ends in this trait's name, a
/// mention on a line below a closed item (the reading stops at the brace
/// and does not take an `impl` line further up), and a test module's
/// double.
#[test]
fn binary_blob_store_impls_are_found_with_their_decision() {
    let source = concat!(
        "/// A wrapper: `impl BinaryBlobStore for Mentioned` is only named here.\n",
        "#[async_trait]\nimpl BinaryBlobStore for Knows {\n    async fn get_bytes(&self) {}\n",
        "    async fn stored_size(&self, blob_id: &BlobId) -> Size {\n        self.size()\n    }\n}\n",
        "impl BinaryBlobStore for Keeps {\n    async fn get_bytes(&self) {}\n}\n",
        "impl<S: BinaryBlobStore + Send + Sync + 'static> BinaryBlobStore\n",
        "    for Broken<S>\n{\n    async fn get_bytes(&self) {}\n}\n",
        "impl<\n    S: BinaryBlobStore + Send + Sync + 'static,\n    T: Clone,\n",
        "> BinaryBlobStore for Wide<S, T>\n{\n    async fn get_bytes(&self) {}\n}\n",
        "impl<S> BinaryBlobStore for Bounded<S>\nwhere\n    S: BinaryBlobStore,\n{\n",
        "    async fn stored_size(&self, blob_id: &BlobId) -> Size {\n        self.inner.size()\n    }\n}\n",
        "impl OtherBinaryBlobStore for NotThisTrait {}\n",
        "impl Unrelated for Thing {\n}\ntype Alias = dyn BinaryBlobStore for BelowAClosedItem;\n",
        "mod inner {\n    impl<S: Store> crate::BinaryBlobStore for Wraps<S> {\n",
        "        async fn get_bytes(&self) {}\n    }\n",
        "    fn stored_size(later: Item) {}\n}\n",
        "#[cfg(test)]\nmod tests {\n    impl BinaryBlobStore for Double {\n",
        "        async fn get_bytes(&self) {}\n    }\n}\n",
    );
    assert_eq!(
        binary_blob_store_impls(source),
        vec![
            ("Knows".to_string(), true),
            ("Keeps".to_string(), false),
            ("Broken".to_string(), false),
            ("Wide".to_string(), false),
            ("Bounded".to_string(), true),
            ("Wraps".to_string(), false),
        ]
    );
}

/// The trait a schedule mob host implements.
const SCHEDULE_MOB_HOST_TRAIT: &str = "SurfaceScheduleMobHost";

/// The file of Core's facade that declares it, from this package's
/// directory.
const SCHEDULE_MOB_HOST_TRAIT_FILE: &str = "../../../crates/meerkat/src/surface/schedule_host.rs";

/// The two lanes among the schedule mob hosts of the wiring: the launch
/// mob's and the one of the host's other mobs.
const LANE_WRAPPERS: [&str; 2] = [
    "InternalDeliveryScheduleMobHost",
    "HostMobsInternalDelivery",
];

/// How a comment line in an implementor's block begins when it states that
/// the implementor keeps a method's trait default. The method's name
/// follows, then a backtick, a colon and the reason.
const KEEPS_DEFAULT: &str = "// Keeps the trait's default for `";

/// What follows a method's name in the name of the helper that holds its
/// body, where an implementor writes `#[async_trait]`'s expansion out by
/// hand: the method in the trait's block is then
/// `fn <method><'life0, .., 'async_trait>(..)` and its one line hands on to
/// `self.<method>_boxed(..)`, a method of an inherent block of the
/// implementor that boxes the body. (Boxed where no lifetime bound of the
/// trait's method is in scope, a body's `Send` proof is made once for the
/// crate and not once for each method.)
const BOXED_HELPER_SUFFIX: &str = "_boxed";

/// One implementor of a trait in a text: its name as the header spells it
/// (a path's segments included, `super::Name`), the indentation of its
/// `impl` line, and where its block stands in the text, from the
/// implementor's name to the end of the line before the closing brace at
/// the `impl` line's own indentation, as rustfmt writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TraitImpl<'a> {
    name: &'a str,
    indentation: &'a str,
    block: std::ops::Range<usize>,
}

/// The implementors of `trait_name` in `text`, by their headers
/// ([`trait_impl_headers`]), in the text's order.
fn trait_impls<'a>(text: &'a str, trait_name: &str) -> Vec<TraitImpl<'a>> {
    trait_impl_headers(text, trait_name)
        .into_iter()
        .map(|(impl_line, name)| {
            let header = &text[impl_line..];
            let indentation = &header[..header.len() - header.trim_start().len()];
            let rest = &text[name..];
            let name_len = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == ':'))
                .unwrap_or(rest.len());
            let block_end = format!("\n{indentation}}}\n");
            let block_len = rest.find(block_end.as_str()).unwrap_or(rest.len());
            TraitImpl {
                name: &rest[..name_len],
                indentation,
                block: name..name + block_len,
            }
        })
        .collect()
}

/// The methods a block declares or defines at `indentation`, by name, in
/// the block's order: each line that begins, after exactly that
/// indentation, with `fn <name>` or `async fn <name>`. A function nested in
/// a method's body stands further in and is no method of the block.
fn methods_at<'a>(block: &'a str, indentation: &str) -> Vec<&'a str> {
    block
        .lines()
        .filter_map(|line| {
            let line = line.strip_prefix(indentation)?;
            let rest = line
                .strip_prefix("async ")
                .unwrap_or(line)
                .strip_prefix("fn ")?;
            let name_len = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            (name_len > 0).then(|| &rest[..name_len])
        })
        .collect()
}

/// The block in which `source` declares `trait_name`: from the column-0
/// line `trait <trait_name>`, with or without a visibility before it (`pub`,
/// `pub(crate)`, `pub(super)`), up to the first later line that is exactly
/// `}`. `None` when the text declares no such trait.
fn trait_declaration<'a>(source: &'a str, trait_name: &str) -> Option<&'a str> {
    let header = format!("trait {trait_name}");
    source
        .match_indices(header.as_str())
        .find(|(at, _)| {
            let line_start = source[..*at].rfind('\n').map_or(0, |newline| newline + 1);
            let visibility = &source[line_start..*at];
            let whole_word = !source[at + header.len()..]
                .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
            ["", "pub ", "pub(crate) ", "pub(super) "].contains(&visibility) && whole_word
        })
        .map(|(at, _)| {
            let declaration = &source[at..];
            declaration.split("\n}\n").next().unwrap_or(declaration)
        })
}

/// The methods `trait_name` declares in `source`, required and provided, in
/// the trait's order: the method lines one level in ([`methods_at`]) of the
/// trait's block ([`trait_declaration`]). Empty when the text declares no
/// such trait.
fn declared_trait_methods<'a>(source: &'a str, trait_name: &str) -> Vec<&'a str> {
    trait_declaration(source, trait_name).map_or_else(Vec::new, |block| methods_at(block, "    "))
}

/// The methods `trait_name` declares as `async` in `source`, in the trait's
/// order: of the method lines one level in of the trait's block
/// ([`trait_declaration`]), those that begin `async fn`.
fn declared_async_trait_methods<'a>(source: &'a str, trait_name: &str) -> Vec<&'a str> {
    trait_declaration(source, trait_name).map_or_else(Vec::new, |block| {
        block
            .lines()
            .filter_map(|line| {
                let rest = line.strip_prefix("    async fn ")?;
                let name_len = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(rest.len());
                (name_len > 0).then(|| &rest[..name_len])
            })
            .collect()
    })
}

/// The trait defaults a block states it keeps: for each comment line that
/// begins with [`KEEPS_DEFAULT`], the method named up to the closing
/// backtick and the reason written after the colon that follows it (empty
/// when that line writes none).
fn stated_defaults(block: &str) -> Vec<(&str, &str)> {
    block
        .lines()
        .filter_map(|line| {
            let rest = line.trim_start().strip_prefix(KEEPS_DEFAULT)?;
            let (method, after) = rest.split_once('`')?;
            Some((method, after.strip_prefix(':').map_or("", str::trim)))
        })
        .collect()
}

/// What is wrong with what an implementor says about one method.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum MethodFault {
    /// The trait declares it; the implementor neither defines it nor states
    /// that it keeps the default.
    Undecided(String),
    /// The implementor states that it keeps the default and writes no
    /// reason beside it.
    KeptWithoutReason(String),
    /// The implementor defines it and also states that it keeps the default.
    DefinedAndKept(String),
    /// The implementor states that it keeps the default of a method the
    /// trait does not declare.
    KeptButNotDeclared(String),
    /// The implementor writes the method out by hand
    /// ([`BOXED_HELPER_SUFFIX`]) and does not hand it on as it must: to its
    /// own helper, with its own parameters in their order, under the names
    /// the helper takes them by ([`hand_on_faults`]).
    WrongHandOn(String),
}

/// What an implementor's block leaves wrong about the `declared` methods of
/// its trait: each declared method is defined one level in from the `impl`
/// line's `indentation`, or is stated as kept with a reason
/// ([`stated_defaults`]), and no statement names another method.
fn method_faults(block: &str, indentation: &str, declared: &[&str]) -> Vec<MethodFault> {
    let defined = methods_at(block, &format!("{indentation}    "));
    let kept = stated_defaults(block);
    let mut faults = Vec::new();
    for method in declared {
        let statement = kept.iter().find(|(name, _)| name == method);
        match (defined.contains(method), statement) {
            (true, None) => {}
            (false, Some((_, reason))) if !reason.is_empty() => {}
            (true, Some(_)) => faults.push(MethodFault::DefinedAndKept((*method).to_string())),
            (false, Some(_)) => faults.push(MethodFault::KeptWithoutReason((*method).to_string())),
            (false, None) => faults.push(MethodFault::Undecided((*method).to_string())),
        }
    }
    for (method, _) in &kept {
        if !declared.contains(method) {
            faults.push(MethodFault::KeptButNotDeclared((*method).to_string()));
        }
    }
    faults
}

/// Every implementor of the schedule mob host trait in `production`, by
/// name, with what it leaves wrong about the `declared` methods: what its
/// block says about each ([`method_faults`]), then how it hands on the ones
/// it writes out by hand ([`hand_on_faults`]).
fn schedule_mob_host_faults(
    production: &str,
    declared: &[&str],
) -> Vec<(String, Vec<MethodFault>)> {
    trait_impls(production, SCHEDULE_MOB_HOST_TRAIT)
        .into_iter()
        .map(|implementor| {
            let mut faults = method_faults(
                &production[implementor.block.clone()],
                implementor.indentation,
                declared,
            );
            faults.extend(hand_on_faults(production, &implementor, declared));
            (implementor.name.to_string(), faults)
        })
        .collect()
}

/// The definition of `method` in this implementation, from the method line
/// through its closing brace one level in, as rustfmt writes it. After the
/// name stand the parameters, or the generics of a method written out by
/// hand ([`BOXED_HELPER_SUFFIX`]).
fn method_range(
    production: &str,
    found: &TraitImpl<'_>,
    method: &str,
) -> Option<std::ops::Range<usize>> {
    let indentation = found.indentation;
    let block = &production[found.block.clone()];
    let start = found.block.start
        + [
            format!("\n{indentation}    async fn {method}("),
            format!("\n{indentation}    fn {method}("),
            format!("\n{indentation}    fn {method}<"),
        ]
        .iter()
        .find_map(|line| block.find(line.as_str()))?
        + 1;
    let close = format!("\n{indentation}    }}\n");
    let end = start + production[start..].find(close.as_str())? + close.len();
    (end <= found.block.end + 1).then_some(start..end)
}

/// Where the body of `method` stands for this implementation: in the
/// method's own definition ([`method_range`]), or, when that definition
/// hands on to the implementor's `<method>_boxed` helper
/// ([`BOXED_HELPER_SUFFIX`]), in the helper's definition, read like a
/// method's from an inherent block of the implementor (`impl <name> {` at
/// the implementation's indentation). After the helper's name stands its
/// one lifetime, or its parameters where the receiver's lifetime is its
/// only one and is left elided. `None` when the method is not defined, or
/// hands on to a helper that no such block defines.
fn method_body_range(
    production: &str,
    found: &TraitImpl<'_>,
    method: &str,
) -> Option<std::ops::Range<usize>> {
    let own = method_range(production, found, method)?;
    let helper = format!("{method}{BOXED_HELPER_SUFFIX}");
    if !production[own.clone()].contains(format!("self.{helper}(").as_str()) {
        return Some(own);
    }
    let indentation = found.indentation;
    let header = format!("\n{indentation}impl {} {{\n", found.name);
    let block_close = format!("\n{indentation}}}\n");
    let lines = [
        format!("\n{indentation}    fn {helper}<"),
        format!("\n{indentation}    fn {helper}("),
    ];
    let close = format!("\n{indentation}    }}\n");
    production
        .match_indices(header.as_str())
        .find_map(|(at, _)| {
            let block_end = at + production[at..].find(block_close.as_str())?;
            let block = &production[at..block_end];
            let start = at + lines.iter().find_map(|line| block.find(line.as_str()))? + 1;
            let end = start + production[start..].find(close.as_str())? + close.len();
            (end <= block_end + 1).then_some(start..end)
        })
}

/// The names of the parameters after the receiver in a method's definition,
/// in their order: what stands before the colon in each part of the
/// definition's first parenthesised list, the parts divided at the commas
/// that stand in no bracket of their own, without a leading `mut`. What is
/// no plain name there (a pattern; the list of a method whose generics hold
/// a parenthesis) is given as it is written, and no argument equals it.
fn parameter_names(definition: &str) -> Vec<&str> {
    let list = definition
        .find('(')
        .map_or("", |open| &definition[open + 1..]);
    let mut depth = 0_usize;
    let mut parts = Vec::new();
    let mut part = 0;
    for (at, c) in list.char_indices() {
        match c {
            '(' | '[' | '<' => depth += 1,
            '>' if list[..at].ends_with('-') => {}
            ')' | ']' | '>' if depth > 0 => depth -= 1,
            ')' => {
                parts.push(&list[part..at]);
                break;
            }
            ',' if depth == 0 => {
                parts.push(&list[part..at]);
                part = at + 1;
            }
            _ => {}
        }
    }
    parts
        .into_iter()
        .map(|part| part.split(':').next().unwrap_or(part).trim())
        .filter(|name| {
            let receiver = *name == "self" || name.ends_with(" self") || name.ends_with("&self");
            !(name.is_empty() || receiver)
        })
        .map(|name| name.strip_prefix("mut ").unwrap_or(name))
        .collect()
}

/// What a method's definition does, as one line: the text between its first
/// brace and its last, without white space and without the comma rustfmt
/// writes before the closing parenthesis of a call it breaks over lines.
/// (The signature `#[async_trait]` expands a method to holds no brace.)
fn body_as_one_line(definition: &str) -> Option<String> {
    let body = definition.get(definition.find('{')? + 1..definition.rfind('}')?)?;
    Some(
        body.split_whitespace()
            .collect::<String>()
            .replace(",)", ")"),
    )
}

/// The `declared` methods this implementor writes out by hand
/// ([`BOXED_HELPER_SUFFIX`]) and does not hand on as it must. `declared`
/// holds methods the trait declares as `async` (every method of the
/// schedule host trait; of the session bridge trait, the `async` ones), so
/// a definition with generics after the method's name is one written out
/// by hand, and all it may do is hand on:
/// its body is `self.<method>_boxed(..)` with the names of its own
/// parameters after the receiver, in their order, and nothing else, not
/// even a comment; and its helper stands in an inherent block of the
/// implementor that this reading finds ([`method_body_range`]) and takes
/// them under the same names in the same order.
///
/// The compiler does not hold this where types agree: two methods of one
/// signature (`member_named` and `member_keyed`) compile handed on to each
/// other's helper, and two parameters of one type compile in the other
/// order, in the hand-on or in the helper's own list. Only under this rule
/// is a helper's body its method's.
///
/// A helper the reading does not find is a fault too. In a tree that
/// compiles the helper exists, so it stands in a block whose header the
/// reading does not take (`impl self::Name {`), and what the reading cannot
/// see it cannot hold.
fn hand_on_faults(production: &str, found: &TraitImpl<'_>, declared: &[&str]) -> Vec<MethodFault> {
    let mut faults = Vec::new();
    for method in declared {
        let Some(own) = method_range(production, found, method) else {
            continue;
        };
        let definition = &production[own];
        let written_out = format!("{}    fn {method}<", found.indentation);
        if !definition.starts_with(written_out.as_str()) {
            continue;
        }
        let names = parameter_names(definition);
        let hand_on = format!("self.{method}{BOXED_HELPER_SUFFIX}({})", names.join(","));
        let helper_agrees = method_body_range(production, found, method)
            .is_some_and(|helper| parameter_names(&production[helper]) == names);
        if body_as_one_line(definition) != Some(hand_on) || !helper_agrees {
            faults.push(MethodFault::WrongHandOn((*method).to_string()));
        }
    }
    faults
}

/// `production` without the definition of `method` in `implementor`'s block.
fn without_method(production: &str, implementor: &str, method: &str) -> Option<String> {
    let found = trait_impls(production, SCHEDULE_MOB_HOST_TRAIT)
        .into_iter()
        .find(|candidate| candidate.name == implementor)?;
    let span = method_range(production, &found, method)?;
    Some(format!(
        "{}{}",
        &production[..span.start],
        &production[span.end..]
    ))
}

/// This package's directory.
fn package_dir() -> std::path::PathBuf {
    std::env::var_os("CARGO_MANIFEST_DIR").map_or_else(
        || env!("CARGO_MANIFEST_DIR").into(),
        std::path::PathBuf::from,
    )
}

/// The text of the facade file that declares the schedule mob host trait,
/// read when the row runs from the checkout this package stands in.
fn schedule_mob_host_trait_source() -> String {
    let path = package_dir().join(SCHEDULE_MOB_HOST_TRAIT_FILE);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("the trait's file {}: {error}", path.display()))
}

/// The trait's methods, read from its file: the nine it declared when this
/// row was written are among them, so a reading that loses a method fails
/// here and not as a wrapper that seems whole.
fn assert_the_trait_was_read(declared: &[&str]) {
    for known in [
        "probe_mob_target",
        "deliver_mob_target",
        "probe_identity_target",
        "resolve_identity_target",
        "deliver_identity_target",
        "identity_holding",
        "deliver_owned_occurrence_with_wake",
        "deliver_existing_mob_target",
        "deliver_existing_identity_target",
    ] {
        assert!(
            declared.contains(&known),
            "{SCHEDULE_MOB_HOST_TRAIT}'s methods are read from {SCHEDULE_MOB_HOST_TRAIT_FILE}: \
             {known} is not among {declared:?}"
        );
    }
}

/// The `.rs` files of a source tree, each with its text.
type Sources = std::collections::BTreeMap<std::path::PathBuf, String>;

/// This package's `src` directory and every `.rs` file below it.
fn package_sources() -> (std::path::PathBuf, Sources) {
    let src = package_dir().join("src");
    let mut files = Vec::new();
    rust_sources(&src, &mut files);
    assert!(
        files.len() > 50,
        "the package's sources are read: {} files below {}",
        files.len(),
        src.display()
    );
    (src, files.into_iter().collect())
}

/// The out-of-line modules a text declares: each `mod <name>;` line, at any
/// depth, with the path its `#[path = "..."]` attribute names and whether an
/// attribute above it compiles it for tests only (`#[cfg(test)]`,
/// `#[cfg(all(test, ...))]`). One-line attributes and comment lines may
/// stand between the attributes and the declaration, and so may an
/// attribute written over several lines, which is passed over unread; any
/// other line ends them.
fn module_declarations(text: &str) -> Vec<(&str, Option<&str>, bool)> {
    let mut found = Vec::new();
    let mut attributes: Vec<&str> = Vec::new();
    let mut open = 0_usize;
    for line in text.lines().map(str::trim) {
        if open > 0 || line.starts_with("#[") {
            let begins = open == 0;
            open = (open + line.matches('[').count()).saturating_sub(line.matches(']').count());
            if begins && open == 0 {
                attributes.push(line);
            }
            continue;
        }
        if line.starts_with("//") {
            continue;
        }
        let item = ["pub(crate) ", "pub(super) ", "pub "]
            .iter()
            .find_map(|visibility| line.strip_prefix(*visibility))
            .unwrap_or(line);
        let name = item
            .strip_prefix("mod ")
            .and_then(|rest| rest.strip_suffix(';'))
            .filter(|name| {
                !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            });
        if let Some(name) = name {
            let path = attributes
                .iter()
                .find_map(|attribute| attribute.strip_prefix("#[path = \"")?.strip_suffix("\"]"));
            let test = attributes.iter().any(|attribute| {
                attribute.starts_with("#[cfg(test)") || attribute.starts_with("#[cfg(all(test,")
            });
            found.push((name, path, test));
        }
        attributes.clear();
    }
    found
}

/// The files of `sources` that the out-of-line module declarations of
/// `file` name, each with whether it owns its directory in turn and whether
/// the declaration compiles it for tests only. A file owns its directory
/// when it is a crate root, a `mod.rs` or a file a `#[path]` names: its
/// modules stand beside it. Any other file's modules stand in the directory
/// of its own name. A `#[path]` is taken from the declaring file's
/// directory. A declaration inside an inline module is resolved as if it
/// stood at the file's top, so its file may not be found.
fn declared_module_files(
    sources: &Sources,
    file: &std::path::Path,
    owns_its_directory: bool,
) -> Vec<(std::path::PathBuf, bool, bool)> {
    let (Some(text), Some(directory)) = (sources.get(file), file.parent()) else {
        return Vec::new();
    };
    let own = if owns_its_directory {
        directory.to_path_buf()
    } else {
        directory.join(file.file_stem().unwrap_or_default())
    };
    let mut files = Vec::new();
    for (name, path, test) in module_declarations(text) {
        let candidates = match path {
            Some(path) => vec![(directory.join(path), true)],
            None => vec![
                (own.join(format!("{name}.rs")), false),
                (own.join(name).join("mod.rs"), true),
            ],
        };
        for (candidate, owner) in candidates {
            if sources.contains_key(&candidate) {
                files.push((candidate, owner, test));
            }
        }
    }
    files
}

/// The out-of-line test modules among `sources`: every file a declaration
/// compiled for tests only names, and every file such a file declares in
/// turn, unless production declarations reach the file as well. The walk
/// starts at the crate roots below `src` (`lib.rs`, `main.rs`, each file in
/// `bin`). A file no declaration this reading resolves reaches is no test
/// module here, so what it holds is read as production text.
fn out_of_line_test_modules(
    sources: &Sources,
    src: &std::path::Path,
) -> std::collections::BTreeSet<std::path::PathBuf> {
    let bin = src.join("bin");
    let mut work: Vec<_> = sources
        .keys()
        .filter(|file| {
            file.parent() == Some(bin.as_path())
                || **file == src.join("lib.rs")
                || **file == src.join("main.rs")
        })
        .map(|file| (file.clone(), true))
        .collect();
    let mut production = std::collections::BTreeSet::new();
    let mut test_work = Vec::new();
    while let Some((file, owner)) = work.pop() {
        if !production.insert(file.clone()) {
            continue;
        }
        for (module, module_owner, test) in declared_module_files(sources, &file, owner) {
            if test {
                test_work.push((module, module_owner));
            } else {
                work.push((module, module_owner));
            }
        }
    }
    let mut tests = std::collections::BTreeSet::new();
    while let Some((file, owner)) = test_work.pop() {
        if production.contains(&file) || !tests.insert(file.clone()) {
            continue;
        }
        for (module, module_owner, _) in declared_module_files(sources, &file, owner) {
            test_work.push((module, module_owner));
        }
    }
    tests
}

/// The production text of every file of `sources` that spells `word`, by
/// the file's path from `src`: the files that are no out-of-line test module
/// ([`out_of_line_test_modules`]), each without its inline test modules
/// ([`production_source`]).
fn production_spelling(
    sources: &Sources,
    src: &std::path::Path,
    word: &str,
) -> Vec<(String, String)> {
    let tests = out_of_line_test_modules(sources, src);
    sources
        .iter()
        .filter(|(path, text)| !tests.contains(*path) && text.contains(word))
        .map(|(path, text)| {
            let file = path.strip_prefix(src).unwrap_or(path).display().to_string();
            (file, production_source(text))
        })
        .collect()
}

/// The production text of every file of `sources` that names the schedule
/// mob host trait, by the file's path from `src` ([`production_spelling`]).
fn schedule_mob_host_production(sources: &Sources, src: &std::path::Path) -> Vec<(String, String)> {
    production_spelling(sources, src, SCHEDULE_MOB_HOST_TRAIT)
}

/// What a package's production text holds of the schedule mob host trait.
#[derive(Debug, Default, PartialEq, Eq)]
struct MobHostCensus {
    /// Every implementor found: its file, its name and what it leaves wrong
    /// about the trait's methods.
    implementors: Vec<(String, String, Vec<MethodFault>)>,
    /// Every file whose production text spells `<trait> for` more often
    /// than the reading took headers there: the file, the mentions, the
    /// headers read.
    unread: Vec<(String, usize, usize)>,
}

/// The census of `sources` against the `declared` methods of the trait.
fn schedule_mob_host_census(
    sources: &Sources,
    src: &std::path::Path,
    declared: &[&str],
) -> MobHostCensus {
    let mut census = MobHostCensus::default();
    for (file, production) in schedule_mob_host_production(sources, src) {
        let found = schedule_mob_host_faults(&production, declared);
        let mentions = trait_for_mentions(&production, SCHEDULE_MOB_HOST_TRAIT).len();
        if mentions != found.len() {
            census.unread.push((file.clone(), mentions, found.len()));
        }
        census.implementors.extend(
            found
                .into_iter()
                .map(|(name, faults)| (file.clone(), name, faults)),
        );
    }
    census
}

/// Every production implementor of the schedule mob host trait in this
/// package says what it does about every method the trait declares: it
/// defines the method, or a comment line in its block states that it keeps
/// the trait's default and why
/// (``// Keeps the trait's default for `<method>`: <reason>``). The trait's
/// provided methods answer for one host alone (no session, no fact held, a
/// delivery without its wake, a late redelivery never admitted), which is
/// wrong for a host that wraps another: such a wrapper compiles without the
/// method and keeps the question from the host it wraps. A method the trait
/// gains later is provided, or every implementor would stop compiling, so
/// each wrapper takes its default in silence until this row asks for it.
///
/// A method an implementor writes out by hand ([`BOXED_HELPER_SUFFIX`]) does
/// one thing: it hands on to its own helper with its own parameters in
/// their order, and the helper, in a block of the implementor this reading
/// finds, takes them under the same names ([`hand_on_faults`]). Where two
/// methods or two parameters have the same types, every other hand-on
/// compiles as well.
///
/// The implementors are found by their headers in every file below the
/// package's `src`, not by a list of names or of files; inline test modules
/// and out-of-line test modules are left out. The trait's methods are read
/// from the facade file that declares the trait. Both are read when the row
/// runs. Every `<trait> for` the production text spells is a header the row
/// read, so a header the reading cannot take fails the row. The two lanes
/// are among the implementors of the schedule wiring.
///
/// Not seen: an implementor in another package, or in this package's
/// `tests` or `examples`; the trait imported under another name; an impl
/// written by a macro call; parameters an implementor names in another
/// order than the trait does, in either form of a method (the names are
/// the implementor's own); and whether the body of a method that is defined
/// hands its question on to the host it wraps rightly (the lanes' forwards
/// are the row below, the behavior is in the lane rows and the rows of each
/// wrapper). A test module's file that the reading of module declarations
/// does not reach is read as production text: its double then fails the row
/// until the reading reaches the file.
#[test]
fn every_schedule_mob_host_of_the_package_decides_every_method_the_trait_declares() {
    let trait_source = schedule_mob_host_trait_source();
    let declared = declared_trait_methods(&trait_source, SCHEDULE_MOB_HOST_TRAIT);
    assert_the_trait_was_read(&declared);
    let (src, sources) = package_sources();
    let census = schedule_mob_host_census(&sources, &src, &declared);
    assert!(
        census.unread.is_empty(),
        "every `{SCHEDULE_MOB_HOST_TRAIT} for` in the package's production text is the header \
         of an implementor this row reads; a comment that spells one, or a header the reading \
         does not take, is counted here and not read (file, mentions, headers read): {:?}",
        census.unread
    );
    for lane in LANE_WRAPPERS {
        assert!(
            census
                .implementors
                .iter()
                .any(|(file, name, _)| file == "schedule_wiring.rs" && name == lane),
            "{lane} is among the implementors found in the schedule wiring: {:?}",
            census.implementors
        );
    }
    let undecided: Vec<_> = census
        .implementors
        .iter()
        .filter(|(_, _, faults)| !faults.is_empty())
        .collect();
    assert!(
        undecided.is_empty(),
        "an implementor of {SCHEDULE_MOB_HOST_TRAIT} in this package does not say what it does \
         about a method the trait declares, or does more in a method it writes out by hand than \
         hand it on. Define the method (a host that wraps another hands the question on), or \
         state in the implementor's block, as a comment line, \
         \"{KEEPS_DEFAULT}<method>`: <reason>\". A method written out by hand is \
         `self.<method>{BOXED_HELPER_SUFFIX}(<its own parameters in their order>)` and nothing \
         else, and its helper stands in an `impl <implementor> {{` block of the same file and \
         names its parameters as the method does (file, implementor, faults): {undecided:#?}"
    );
}

/// The package's production text is refused when a wrapper is silent about
/// a method: a copy of each file without any one method of any one
/// implementor is refused for exactly that implementor and that method,
/// and with one more method among the trait's, which no implementor names,
/// every implementor is refused for it.
#[test]
fn the_package_without_any_one_method_of_any_one_schedule_mob_host_is_refused() {
    const GAINED: &str = "a_method_the_trait_gains_later";
    let trait_source = schedule_mob_host_trait_source();
    let declared = declared_trait_methods(&trait_source, SCHEDULE_MOB_HOST_TRAIT);
    assert_the_trait_was_read(&declared);
    let mut with_one_more = declared.clone();
    with_one_more.push(GAINED);
    let (src, sources) = package_sources();
    let mut implementors_read = 0;
    for (file, production) in schedule_mob_host_production(&sources, &src) {
        let whole = schedule_mob_host_faults(&production, &declared);
        for (index, implementor) in trait_impls(&production, SCHEDULE_MOB_HOST_TRAIT)
            .iter()
            .enumerate()
        {
            let defined = methods_at(
                &production[implementor.block.clone()],
                &format!("{}    ", implementor.indentation),
            );
            let mut copies = 0;
            for method in defined.iter().filter(|method| declared.contains(*method)) {
                let copy = without_method(&production, implementor.name, method)
                    .unwrap_or_else(|| panic!("{}'s definition of {method}", implementor.name));
                let mut expected = whole.clone();
                // A copy without a method is without that method's hand-on too.
                expected[index]
                    .1
                    .retain(|fault| *fault != MethodFault::WrongHandOn((*method).to_string()));
                expected[index]
                    .1
                    .push(MethodFault::Undecided((*method).to_string()));
                expected[index].1.sort();
                let mut read = schedule_mob_host_faults(&copy, &declared);
                read[index].1.sort();
                assert_eq!(
                    read, expected,
                    "{file} without {}'s {method} is refused for that method alone",
                    implementor.name
                );
                copies += 1;
            }
            // The trait's required methods are defined by every implementor.
            assert!(
                copies > 0,
                "a copy was read for every method {} defines",
                implementor.name
            );
            implementors_read += 1;
        }
        for (name, faults) in schedule_mob_host_faults(&production, &with_one_more) {
            assert!(
                faults.contains(&MethodFault::Undecided(GAINED.to_string())),
                "{file}: {name} is refused for a method the trait gains and it does not name: \
                 {faults:?}"
            );
        }
    }
    assert!(
        implementors_read >= LANE_WRAPPERS.len(),
        "the implementors are read: {implementors_read}"
    );
}

/// The census on a source tree of its own. Read: the implementors of the
/// library's modules and of a binary's, in a file beside its parent, in a
/// `mod.rs` and below one, and in a file no declaration reaches. Left out:
/// an inline test module's double; a file a test-only declaration names,
/// with a `#[path]` and further attributes or without, an attribute over
/// several lines among them; and the files such a
/// file declares in turn, by path or by name. A file both a test-only and a
/// production declaration name is read. A comment that spells a header is
/// counted and not read, which the census reports for its file.
#[test]
fn the_schedule_mob_hosts_of_a_source_tree_are_read_without_its_test_modules() {
    fn host(name: &str) -> String {
        format!(
            "#[async_trait]\nimpl SurfaceScheduleMobHost for {name} {{\n    \
             async fn probe(&self) -> Probe {{\n        Probe::Ready\n    }}\n}}\n"
        )
    }
    let src = std::path::Path::new("/package/src");
    let sources: Sources = [
        (
            "lib.rs",
            "mod wiring;\npub mod other;\n#[cfg(test)]\nmod lib_rows;\n\
             #[cfg(all(test, not(target_arch = \"wasm32\")))]\npub(crate) mod shared;\n\
             #[cfg(test)]\n#[allow(\n    dead_code,\n    reason = \"fixtures [shared]\"\n)]\n\
             mod fixture_rows;\n"
                .to_string(),
        ),
        (
            "wiring.rs",
            format!(
                "{}mod shared_too;\n\n#[cfg(test)]\n\
                 #[cfg(any(not(feature = \"unit-split\"), feature = \"unit-part-1\"))]\n\
                 // The rows of the wiring.\n#[path = \"wiring_rows.rs\"]\nmod rows;\n\n\
                 #[cfg(test)]\nmod tests {{\n    impl SurfaceScheduleMobHost for InlineDouble {{\n        \
                 async fn probe(&self) -> Probe {{\n            Probe::Ready\n        }}\n    }}\n}}\n",
                host("Lane")
            ),
        ),
        (
            "wiring_rows.rs",
            format!(
                "#[path = \"wiring_wake_rows.rs\"]\nmod wake_rows;\n{}",
                host("RowDouble")
            ),
        ),
        ("wiring_wake_rows.rs", host("WakeDouble")),
        ("wiring/shared_too.rs", host("SharedToo")),
        ("lib_rows.rs", format!("mod helpers;\n{}", host("LibDouble"))),
        ("lib_rows/helpers.rs", host("HelperDouble")),
        ("fixture_rows.rs", host("FixtureDouble")),
        (
            "shared.rs",
            format!(
                "#[path = \"wiring/shared_too.rs\"]\nmod shared_too;\n{}",
                host("SharedDouble")
            ),
        ),
        ("other/mod.rs", format!("mod inner;\n{}", host("Guard"))),
        (
            "other/inner.rs",
            format!(
                "// A guard: impl SurfaceScheduleMobHost for Mentioned\n{}",
                host("Inner")
            ),
        ),
        ("bin/gateway.rs", format!("mod helper;\n{}", host("BinHost"))),
        ("bin/helper.rs", host("BinHelper")),
        ("stray.rs", host("Stray")),
        ("unrelated.rs", "pub fn nothing() {}\n".to_string()),
    ]
    .into_iter()
    .map(|(file, text)| (src.join(file), text))
    .collect();

    assert_eq!(
        out_of_line_test_modules(&sources, src),
        [
            "fixture_rows.rs",
            "lib_rows.rs",
            "lib_rows/helpers.rs",
            "shared.rs",
            "wiring_rows.rs",
            "wiring_wake_rows.rs",
        ]
        .into_iter()
        .map(|file| src.join(file))
        .collect::<std::collections::BTreeSet<_>>()
    );

    let undecided = |file: &str, name: &str| {
        (
            file.to_string(),
            name.to_string(),
            vec![MethodFault::Undecided("holding".to_string())],
        )
    };
    assert_eq!(
        schedule_mob_host_census(&sources, src, &["probe", "holding"]),
        MobHostCensus {
            implementors: vec![
                undecided("bin/gateway.rs", "BinHost"),
                undecided("bin/helper.rs", "BinHelper"),
                undecided("other/inner.rs", "Inner"),
                undecided("other/mod.rs", "Guard"),
                undecided("stray.rs", "Stray"),
                undecided("wiring/shared_too.rs", "SharedToo"),
                undecided("wiring.rs", "Lane"),
            ],
            unread: vec![("other/inner.rs".to_string(), 2, 1)],
        }
    );
}

/// The reading on a text of its own: an implementor that defines every
/// method, one that leaves a provided method out (a function of that name
/// nested in another method's body is no definition), one that states each
/// default it keeps with its reason, one whose statements write no reason,
/// and one that states a default it also defines and the default of a
/// method the trait does not declare. A mention in a comment and a test
/// module's double are no implementors; a trait whose longer name begins
/// with this trait's name declares none of its methods.
#[test]
fn a_schedule_mob_host_is_read_with_what_it_leaves_undecided() {
    let trait_source = concat!(
        "pub trait SurfaceScheduleMobHostExtension {\n    fn other(&self);\n}\n",
        "#[async_trait]\npub trait SurfaceScheduleMobHost: Send + Sync {\n",
        "    async fn probe(\n        &self,\n        binding: &Binding,\n    ) -> Probe;\n\n",
        "    /// The default states no fact.\n",
        "    async fn holding(&self) -> Holding {\n        Holding::CannotSay\n    }\n\n",
        "    fn redeliver(&self) -> Answer {\n        fn nested() {}\n        Answer::Late\n    }\n",
        "}\n",
        "pub fn after_the_trait() {}\n",
    );
    let declared = declared_trait_methods(trait_source, SCHEDULE_MOB_HOST_TRAIT);
    assert_eq!(declared, vec!["probe", "holding", "redeliver"]);
    assert!(declared_trait_methods("pub trait Other {}\n", SCHEDULE_MOB_HOST_TRAIT).is_empty());

    let wiring = concat!(
        "/// A wrapper: `impl SurfaceScheduleMobHost for Mentioned` is only named here.\n",
        "#[async_trait]\nimpl SurfaceScheduleMobHost for Whole {\n",
        "    async fn probe(\n        &self,\n        binding: &Binding,\n    ) -> Probe {\n",
        "        self.inner.probe(binding).await\n    }\n",
        "    async fn holding(&self) -> Holding {\n        self.inner.holding().await\n    }\n",
        "    fn redeliver(&self) -> Answer {\n        self.inner.redeliver()\n    }\n}\n",
        "impl SurfaceScheduleMobHost for Forgets {\n",
        "    async fn probe(&self, binding: &Binding) -> Probe {\n",
        "        fn holding() {}\n        self.inner.probe(binding).await\n    }\n",
        "    fn redeliver(&self) -> Answer {\n        self.inner.redeliver()\n    }\n}\n",
        "impl SurfaceScheduleMobHost for Says {\n",
        "    async fn probe(&self, binding: &Binding) -> Probe {\n        Probe::Ready\n    }\n",
        "    // Keeps the trait's default for `holding`: this host holds no mob.\n",
        "    // Keeps the trait's default for `redeliver`: it admits no delivery.\n}\n",
        "impl SurfaceScheduleMobHost for SaysNoReason {\n",
        "    async fn probe(&self, binding: &Binding) -> Probe {\n        Probe::Ready\n    }\n",
        "    // Keeps the trait's default for `holding`:\n",
        "    // Keeps the trait's default for `redeliver`\n}\n",
        "mod inner {\n    impl crate::SurfaceScheduleMobHost for SaysTooMuch {\n",
        "        async fn probe(&self, binding: &Binding) -> Probe {\n            Probe::Ready\n        }\n",
        "        // Keeps the trait's default for `holding`: it is defined below all the same.\n",
        "        async fn holding(&self) -> Holding {\n            Holding::HeldHere\n        }\n",
        "        fn redeliver(&self) -> Answer {\n            Answer::Late\n        }\n",
        "        // Keeps the trait's default for `gone`: the trait no longer declares it.\n",
        "    }\n}\n",
        "#[cfg(test)]\nmod tests {\n    impl SurfaceScheduleMobHost for Double {\n",
        "        async fn probe(&self, binding: &Binding) -> Probe {\n            Probe::Ready\n        }\n",
        "    }\n}\n",
    );
    let production = production_source(wiring);
    assert_eq!(
        schedule_mob_host_faults(&production, &declared),
        vec![
            ("Whole".to_string(), vec![]),
            (
                "Forgets".to_string(),
                vec![MethodFault::Undecided("holding".to_string())]
            ),
            ("Says".to_string(), vec![]),
            (
                "SaysNoReason".to_string(),
                vec![
                    MethodFault::KeptWithoutReason("holding".to_string()),
                    MethodFault::KeptWithoutReason("redeliver".to_string()),
                ]
            ),
            (
                "SaysTooMuch".to_string(),
                vec![
                    MethodFault::DefinedAndKept("holding".to_string()),
                    MethodFault::KeptButNotDeclared("gone".to_string()),
                ]
            ),
        ]
    );
    assert_eq!(
        trait_for_mentions(&production, SCHEDULE_MOB_HOST_TRAIT).len(),
        6,
        "the comment's mention is counted beside the five headers"
    );

    let cut = without_method(&production, "Whole", "redeliver").expect("Whole's redeliver");
    assert_eq!(
        schedule_mob_host_faults(&cut, &declared)[0],
        (
            "Whole".to_string(),
            vec![MethodFault::Undecided("redeliver".to_string())]
        )
    );
    assert_eq!(without_method(&production, "Says", "holding"), None);
    assert_eq!(without_method(&production, "Absent", "probe"), None);
}

/// An implementor that writes `#[async_trait]`'s expansion out by hand is
/// read like any other: a method it defines with generics is a definition,
/// a copy without it is refused for that method, and a method's body is
/// read from the helper its one line hands on to. A method that hands on to
/// a helper no inherent block of the implementor defines has no body to
/// read and is refused for that ([`hand_on_faults`]); a method the
/// implementor does not define has no body to read either.
#[test]
fn a_schedule_mob_host_written_out_by_hand_is_read_through_to_its_helpers() {
    let declared = ["probe", "holding", "redeliver"];
    let wiring = concat!(
        "impl SurfaceScheduleMobHost for WrittenOut {\n",
        "    fn probe<'life0, 'life1, 'async_trait>(\n        &'life0 self,\n",
        "        binding: &'life1 Binding,\n    ) -> Boxed<'async_trait, Probe>\n    where\n",
        "        'life0: 'async_trait,\n        'life1: 'async_trait,\n",
        "        Self: 'async_trait,\n    {\n        self.probe_boxed(binding)\n    }\n\n",
        "    fn holding<'life0, 'async_trait>(&'life0 self) -> Boxed<'async_trait, Holding>\n",
        "    where\n        'life0: 'async_trait,\n        Self: 'async_trait,\n",
        "    {\n        self.holding_boxed()\n    }\n\n",
        "    fn redeliver(&self) -> Answer {\n        self.inner.redeliver()\n    }\n}\n\n",
        "impl WrittenOut {\n    fn new(inner: Inner) -> Self {\n        Self { inner }\n    }\n}\n\n",
        "impl WrittenOut {\n",
        "    fn probe_boxed<'a>(&'a self, binding: &'a Binding) -> Boxed<'a, Probe> {\n",
        "        Box::pin(async move { self.inner.probe(binding).await })\n    }\n\n",
        "    fn holding_boxed<'a>(&'a self) -> Boxed<'a, Holding> {\n",
        "        Box::pin(async move { self.inner.holding().await })\n    }\n}\n\n",
        "impl SurfaceScheduleMobHost for HandsOnToNothing {\n",
        "    fn probe<'life0, 'life1, 'async_trait>(\n        &'life0 self,\n",
        "        binding: &'life1 Binding,\n    ) -> Boxed<'async_trait, Probe>\n    where\n",
        "        'life0: 'async_trait,\n        'life1: 'async_trait,\n",
        "        Self: 'async_trait,\n    {\n        self.probe_boxed(binding)\n    }\n",
        "    // Keeps the trait's default for `holding`: this host holds no mob.\n",
        "    // Keeps the trait's default for `redeliver`: it admits no delivery.\n}\n",
    );
    let production = production_source(wiring);
    assert_eq!(
        schedule_mob_host_faults(&production, &declared),
        vec![
            ("WrittenOut".to_string(), vec![]),
            (
                "HandsOnToNothing".to_string(),
                vec![MethodFault::WrongHandOn("probe".to_string())]
            ),
        ]
    );
    let cut = without_method(&production, "WrittenOut", "probe").expect("WrittenOut's probe");
    assert_eq!(
        schedule_mob_host_faults(&cut, &declared)[0],
        (
            "WrittenOut".to_string(),
            vec![MethodFault::Undecided("probe".to_string())]
        )
    );
    assert!(
        cut.contains("fn probe_boxed<'a>("),
        "the copy is without the trait's method, not without the helper"
    );
    let implementors = trait_impls(&production, SCHEDULE_MOB_HOST_TRAIT);
    let body = |implementor: usize, method: &str| {
        method_body_range(&production, &implementors[implementor], method)
            .map(|span| &production[span])
    };
    assert_eq!(
        body(0, "probe"),
        Some(concat!(
            "    fn probe_boxed<'a>(&'a self, binding: &'a Binding) -> Boxed<'a, Probe> {\n",
            "        Box::pin(async move { self.inner.probe(binding).await })\n    }\n",
        ))
    );
    assert_eq!(
        body(0, "holding"),
        Some(concat!(
            "    fn holding_boxed<'a>(&'a self) -> Boxed<'a, Holding> {\n",
            "        Box::pin(async move { self.inner.holding().await })\n    }\n",
        ))
    );
    assert_eq!(
        body(0, "redeliver"),
        Some("    fn redeliver(&self) -> Answer {\n        self.inner.redeliver()\n    }\n")
    );
    assert_eq!(body(0, "absent"), None);
    assert_eq!(body(1, "probe"), None);
}

/// A method written out by hand is refused unless all it does is hand on to
/// its own helper with its own parameters in their order, and the helper
/// names them as the method does ([`hand_on_faults`]). The two methods here
/// have one signature, as `member_named` and `member_keyed` have, so the
/// compiler takes what is refused first: the hand-on to the other method's
/// helper, both methods handed on to each other's helper (no helper is then
/// left unused), the two arguments in the other order, and a helper that
/// names its two parameters in the other order. Refused as well: a method
/// that answers with no helper, one that does more than hand on, and both
/// methods of an implementor whose helpers stand in a block this reading
/// does not take (`impl self::Name {`), whatever those helpers do. A call
/// rustfmt breaks over lines is the same hand-on, and a helper that leaves
/// its receiver's lifetime elided is read like any other.
#[test]
fn a_method_written_out_by_hand_hands_on_to_its_own_helper_with_its_own_parameters() {
    const NAMED: &str = "self.member_named_boxed(mob_id, name)";
    const KEYED: &str = "self.member_keyed_boxed(mob_id, member_id)";
    const ELIDED: &str =
        "fn member_named_boxed(&self, mob_id: &str, name: &str) -> Boxed<'_, Member>";
    /// The trait's method as it is written out by hand, with what it does.
    fn method(method: &str, second: &str, does: &str) -> String {
        format!(
            "    fn {method}<'life0, 'life1, 'life2, 'async_trait>(\n        &'life0 self,\n        \
             mob_id: &'life1 str,\n        {second}: &'life2 str,\n    ) -> \
             Boxed<'async_trait, Member>\n    where\n        'life0: 'async_trait,\n        \
             'life1: 'async_trait,\n        'life2: 'async_trait,\n        Self: 'async_trait,\n    \
             {{\n        {does}\n    }}\n"
        )
    }
    /// The method's helper, with the two parameters it takes in the order
    /// it takes them, and the body the method had.
    fn helper(method: &str, takes: [&str; 2], second: &str) -> String {
        format!(
            "    fn {method}_boxed<'a>(&'a self, {}: &'a str, {}: &'a str) -> \
             Boxed<'a, Member> {{\n        Box::pin(async move {{ self.inner.{method}(mob_id, \
             {second}).await }})\n    }}\n",
            takes[0], takes[1]
        )
    }
    /// An implementor of the two methods by what each does; the first
    /// method's helper takes its two parameters in the order given.
    fn host(name: &str, named: &str, keyed: &str, named_takes: [&str; 2]) -> String {
        format!(
            "impl SurfaceScheduleMobHost for {name} {{\n{}\n{}}}\n\nimpl {name} {{\n{}\n{}}}\n\n",
            method("member_named", "name", named),
            method("member_keyed", "member_id", keyed),
            helper("member_named", named_takes, "name"),
            helper("member_keyed", ["mob_id", "member_id"], "member_id"),
        )
    }
    let declared = ["member_named", "member_keyed"];
    let in_order = ["mob_id", "name"];
    let wiring = [
        host("Right", NAMED, KEYED, in_order),
        host(
            "BrokenOverLines",
            "self.member_named_boxed(\n            mob_id,\n            name,\n        )",
            KEYED,
            in_order,
        ),
        host(
            "OtherHelper",
            "self.member_keyed_boxed(mob_id, name)",
            KEYED,
            in_order,
        ),
        host(
            "EachOthersHelper",
            "self.member_keyed_boxed(mob_id, name)",
            "self.member_named_boxed(mob_id, member_id)",
            in_order,
        ),
        host(
            "OtherOrder",
            "self.member_named_boxed(name, mob_id)",
            KEYED,
            in_order,
        ),
        host(
            "NoHelper",
            NAMED,
            "Box::pin(async move { self.inner.member_keyed(mob_id, member_id).await })",
            in_order,
        ),
        host(
            "DoesMore",
            NAMED,
            "let member_id = self.alias(member_id);\n        \
             self.member_keyed_boxed(mob_id, member_id)",
            in_order,
        ),
        host("HelperInOtherOrder", NAMED, KEYED, ["name", "mob_id"]),
        host("HelpersOutOfReach", NAMED, KEYED, in_order).replace(
            "\nimpl HelpersOutOfReach {\n",
            "\nimpl self::HelpersOutOfReach {\n",
        ),
        // An implementor named by a path is read with its helpers when
        // their block names it by the same path.
        host("super::ByPath", NAMED, KEYED, in_order),
        // A helper may leave its receiver's lifetime elided: no generics
        // stand after its name.
        host("ElidedHelper", NAMED, KEYED, in_order).replace(
            "fn member_named_boxed<'a>(&'a self, mob_id: &'a str, name: &'a str) -> Boxed<'a, Member>",
            ELIDED,
        ),
    ]
    .concat();
    let production = production_source(&wiring);
    let refused = |methods: &[&str]| -> Vec<MethodFault> {
        methods
            .iter()
            .map(|method| MethodFault::WrongHandOn((*method).to_string()))
            .collect()
    };
    assert_eq!(
        schedule_mob_host_faults(&production, &declared),
        vec![
            ("Right".to_string(), vec![]),
            ("BrokenOverLines".to_string(), vec![]),
            ("OtherHelper".to_string(), refused(&["member_named"])),
            (
                "EachOthersHelper".to_string(),
                refused(&["member_named", "member_keyed"])
            ),
            ("OtherOrder".to_string(), refused(&["member_named"])),
            ("NoHelper".to_string(), refused(&["member_keyed"])),
            ("DoesMore".to_string(), refused(&["member_keyed"])),
            ("HelperInOtherOrder".to_string(), refused(&["member_named"])),
            (
                "HelpersOutOfReach".to_string(),
                refused(&["member_named", "member_keyed"])
            ),
            ("super::ByPath".to_string(), vec![]),
            ("ElidedHelper".to_string(), vec![]),
        ]
    );
    assert!(
        wiring.contains(ELIDED),
        "the last implementor's first helper leaves its receiver's lifetime elided"
    );
    assert!(
        wiring.contains("\nimpl self::HelpersOutOfReach {\n    fn member_named_boxed<'a>("),
        "the last implementor's helpers stand under a header this reading does not take"
    );
    // The names are read past the brackets of a parameter's type, and an
    // arrow inside them closes none.
    assert_eq!(
        parameter_names(
            "fn m<'a>(&'a self, a: Map<K, (V, W)>, mut b: fn(u8, u8) -> u8, _c: [u8; 2]) -> R {"
        ),
        ["a", "b", "_c"]
    );
    assert_eq!(
        parameter_names("fn m(&self, a: Result<Box<dyn Fn(u8) -> u8>, E>, b: u8) {"),
        ["a", "b"]
    );
    assert_eq!(
        parameter_names("fn m(self: Arc<Self>, wake: Wake<'_>,\n) {"),
        ["wake"]
    );
}

/// The lifetime `#[async_trait]`'s expansion bounds a method's future by. A
/// method written out by hand ([`BOXED_HELPER_SUFFIX`]) names it in its
/// generics, its bounds and its return type, and nothing else in this
/// package's production text spells it.
const ASYNC_TRAIT_LIFETIME: &str = "'async_trait";

/// A trait whose implementors in this package may write `#[async_trait]`'s
/// expansion out by hand ([`BOXED_HELPER_SUFFIX`]), with what the row on
/// them reads it by.
struct HandWrittenTrait {
    /// The trait's name, as the path an `impl` header names it by ends.
    name: &'static str,
    /// The file that declares the trait, from this package's directory.
    declared_in: &'static str,
    /// Methods the trait declares as `async`: a reading of the declaration
    /// that loses one of them fails the row.
    known_async: &'static [&'static str],
    /// The implementors that take the form, each by its file from the
    /// package's `src` and its name as its `impl` header spells it. The row
    /// finds each of them and reads every definition it gives of the
    /// trait's `async` methods, so it cannot pass by reading nothing.
    implementors: &'static [(&'static str, &'static str)],
}

/// The traits whose implementors the row below holds. A further trait is a
/// further entry here.
const HAND_WRITTEN_TRAITS: [HandWrittenTrait; 14] = [
    HandWrittenTrait {
        name: "SessionBridge",
        declared_in: "src/identity_first/bridge.rs",
        known_async: &[
            "create_session",
            "resume_session",
            "deliver",
            "retire_member",
            "wire_peer",
            "unwire_peer",
        ],
        implementors: &[("identity_first/bridge.rs", "super::PublicSessionBridge")],
    },
    HandWrittenTrait {
        name: "WorkOrderHostFacts",
        declared_in: "../../../crates/meerkat-workgraph/src/order_service.rs",
        known_async: &[
            "member_seat",
            "offer_apply",
            "exchange_generation",
            "seat_end",
            "sending_half_carried",
        ],
        implementors: &[
            (
                "unified_runtime/work_order_exchange_host.rs",
                "MemberOrderFacts",
            ),
            (
                "unified_runtime/work_order_exchange_host.rs",
                "RuntimeOrderFacts",
            ),
        ],
    },
    HandWrittenTrait {
        name: "SeatLookup",
        declared_in: "src/work_order_exchange.rs",
        known_async: &["seat_now", "seats_of"],
        implementors: &[(
            "unified_runtime/work_order_exchange_host.rs",
            "RuntimeSeats",
        )],
    },
    HandWrittenTrait {
        name: "ConsoleScheduleDoor",
        declared_in: "src/console_schedules.rs",
        known_async: &["send"],
        implementors: &[("http_console/schedules.rs", "ConsoleSendDoor")],
    },
    HandWrittenTrait {
        name: "DeliveryReader",
        declared_in: "src/identity_first/runtime.rs",
        known_async: &["lets_through"],
        implementors: &[("schedule_wiring.rs", "InHandReader")],
    },
    HandWrittenTrait {
        name: "ScheduleRunnableHost",
        declared_in: "../../../crates/meerkat-schedule/src/runnable.rs",
        known_async: &["run_occurrence"],
        implementors: &[
            ("schedule_wiring.rs", "EndedHolderGuardedRunnables"),
            ("console_schedules.rs", "WithConsoleScheduleRunnable"),
        ],
    },
    HandWrittenTrait {
        name: "NativeDelivery",
        declared_in: "src/mob_announcements/native.rs",
        known_async: &[
            "route_for",
            "check_member",
            "prepare_member",
            "submit",
            "status",
            "input",
        ],
        implementors: &[
            ("mob_announcements/native.rs", "MobNativeDelivery"),
            ("mob_announcements/native.rs", "AnnouncementNativeDelivery"),
        ],
    },
    HandWrittenTrait {
        name: "AlertUserNotices",
        declared_in: "../../../crates/meerkat-runtime/src/alert_user.rs",
        known_async: &["deliver"],
        implementors: &[("ask_user/alerts.rs", "MemberKeyedNotices")],
    },
    HandWrittenTrait {
        name: "AskUserNotices",
        declared_in: "../../../crates/meerkat-runtime/src/ask_user.rs",
        known_async: &["deliver"],
        implementors: &[("ask_user.rs", "MemberKeyedNotices")],
    },
    HandWrittenTrait {
        name: "SessionAgentBuilder",
        declared_in: "../../../crates/meerkat-session/src/ephemeral.rs",
        known_async: &["build_agent", "build_agent_taking_tools"],
        implementors: &[("rpc_gateway.rs", "StdioCallbackAgentBuilder")],
    },
    HandWrittenTrait {
        name: "MemoryGatingBridge",
        declared_in: "src/memory/steward.rs",
        known_async: &["enqueue_promotion_gate"],
        implementors: &[("rpc_gateway.rs", "GatewayMemoryGatingBridge")],
    },
    HandWrittenTrait {
        name: "AgentToolDispatcher",
        declared_in: "../../../crates/meerkat-core/src/agent.rs",
        known_async: &[
            "dispatch",
            "dispatch_with_context",
            "dispatch_resolved_with_context",
        ],
        implementors: &[
            ("rpc_gateway.rs", "CallbackToolDispatcher"),
            ("schedule_wiring.rs", "MobIdentityScheduleToolDispatcher"),
        ],
    },
    HandWrittenTrait {
        name: "HeldChangeFamilies",
        declared_in: "src/identity_creation/decided.rs",
        known_async: &["of"],
        implementors: &[(
            "unified_runtime/mob_identity_plane.rs",
            "HostHeldChangeFamilies",
        )],
    },
    HandWrittenTrait {
        name: "GovernedInputBinder",
        declared_in: "src/identity_first/bridge.rs",
        known_async: &["try_bind", "submitting"],
        implementors: &[("http_console.rs", "SubmittingSendBinder")],
    },
];

/// What a package's production text holds of methods written out by hand.
#[derive(Debug, Default, PartialEq, Eq)]
struct HandWrittenCensus {
    /// Every implementor of a held trait that hands a method on wrongly:
    /// its file, its name and the faults ([`hand_on_faults`]).
    faults: Vec<(String, String, Vec<MethodFault>)>,
    /// Every file that names [`ASYNC_TRAIT_LIFETIME`] outside the blocks of
    /// the implementors of the held traits and of the schedule mob host
    /// trait: the file, the places that name the lifetime there, and the
    /// line of the first of them.
    outside: Vec<(String, usize, String)>,
}

/// The census of `sources` for the traits `held`, each given with the
/// methods it declares as `async`. The files read are those whose
/// production text names [`ASYNC_TRAIT_LIFETIME`] ([`production_spelling`]):
/// an implementor under the attribute has no method to hand on.
fn hand_written_census(
    sources: &Sources,
    src: &std::path::Path,
    held: &[(&str, Vec<&str>)],
) -> HandWrittenCensus {
    let mut census = HandWrittenCensus::default();
    for (file, production) in production_spelling(sources, src, ASYNC_TRAIT_LIFETIME) {
        let mut blocks: Vec<_> = trait_impls(&production, SCHEDULE_MOB_HOST_TRAIT)
            .into_iter()
            .map(|found| found.block)
            .collect();
        for (name, declared) in held {
            for found in trait_impls(&production, name) {
                let wrong = hand_on_faults(&production, &found, declared);
                if !wrong.is_empty() {
                    census
                        .faults
                        .push((file.clone(), found.name.to_string(), wrong));
                }
                blocks.push(found.block);
            }
        }
        let unheld: Vec<&str> = production
            .match_indices(ASYNC_TRAIT_LIFETIME)
            .filter(|(at, _)| !blocks.iter().any(|block| block.contains(at)))
            .map(|(at, _)| {
                let line_start = production[..at]
                    .rfind('\n')
                    .map_or(0, |newline| newline + 1);
                production[line_start..].lines().next().unwrap_or("").trim()
            })
            .collect();
        if let Some(first) = unheld.first() {
            census
                .outside
                .push((file, unheld.len(), (*first).to_string()));
        }
    }
    census
}

/// Every implementor in this package of a trait of [`HAND_WRITTEN_TRAITS`]
/// that writes `#[async_trait]`'s expansion out by hand, as the schedule
/// hosts do ([`BOXED_HELPER_SUFFIX`]), hands each such method on to its own
/// helper: the method is one line in the trait's block that calls
/// `self.<method>_boxed(..)` with its own parameters in their order, and the
/// helper, in an `impl <implementor> {` block of the same file, takes them
/// under the same names. Where two methods have one signature, or two
/// parameters one type, the compiler takes every other hand-on as well. The
/// rule is [`hand_on_faults`], applied to the methods each trait declares as
/// `async`, read when the row runs from the file that declares the trait; a
/// trait's plain methods keep their bodies in the trait's block.
///
/// The rule is held for every implementor of these traits in the package's
/// production text, found by its header in any file below `src` (inline and
/// out-of-line test modules left out), so the next implementor to take the
/// form is held from its first commit. The implementors the table names are
/// found, each in its file, and read whole: every `async` method of the
/// trait that the implementor's block defines has a definition this row
/// reads, written out or under the attribute, and there is at least one.
///
/// A trait the table does not hold cannot take the form unseen: every line
/// of the package's production text that names [`ASYNC_TRAIT_LIFETIME`]
/// stands in the block of an implementor of a trait of the table or of the
/// schedule mob host trait (whose row is
/// `every_schedule_mob_host_of_the_package_decides_every_method_the_trait_declares`).
///
/// Not seen: an implementor in another package, or in this package's
/// `tests`, `examples` or test modules; a trait imported under another
/// name; a method written out by hand that names its future's lifetime
/// otherwise; whether a helper's body does what the method's body did (for
/// the exported session bridge the library's row
/// `public_session_bridge_forwards_every_method` reads that every method is
/// defined, not what it does); and parameters an implementor names in
/// another order than the trait does, as for the schedule hosts.
#[test]
fn every_method_the_package_writes_out_by_hand_hands_on_to_its_own_helper() {
    let (src, sources) = package_sources();
    let declarations: Vec<String> = HAND_WRITTEN_TRAITS
        .iter()
        .map(|entry| {
            let path = package_dir().join(entry.declared_in);
            std::fs::read_to_string(&path).unwrap_or_else(|error| {
                panic!("the file of {}, {}: {error}", entry.name, path.display())
            })
        })
        .collect();
    let held: Vec<(&str, Vec<&str>)> = HAND_WRITTEN_TRAITS
        .iter()
        .zip(&declarations)
        .map(|(entry, declaration)| {
            (
                entry.name,
                declared_async_trait_methods(declaration, entry.name),
            )
        })
        .collect();
    for (entry, (_, declared)) in HAND_WRITTEN_TRAITS.iter().zip(&held) {
        for known in entry.known_async {
            assert!(
                declared.contains(known),
                "the `async` methods of {} are read from {}: {known} is not among {declared:?}",
                entry.name,
                entry.declared_in
            );
        }
    }

    let census = hand_written_census(&sources, &src, &held);
    assert!(
        census.outside.is_empty(),
        "a method is written out by hand for a trait that `HAND_WRITTEN_TRAITS` does not hold: \
         the package's production text names {ASYNC_TRAIT_LIFETIME} outside the block of every \
         implementor of its traits. Add the trait's entry to the table, with the implementor \
         (file, places that name the lifetime there, the first of them): {:#?}",
        census.outside
    );
    assert!(
        census.faults.is_empty(),
        "an implementor of a trait of `HAND_WRITTEN_TRAITS` does more in a method it writes out \
         by hand than hand it on. Such a method is \
         `self.<method>{BOXED_HELPER_SUFFIX}(<its own parameters in their order>)` and nothing \
         else, and its helper stands in an `impl <implementor> {{` block of the same file and \
         names its parameters as the method does (file, implementor, faults): {:#?}",
        census.faults
    );

    for (entry, (_, declared)) in HAND_WRITTEN_TRAITS.iter().zip(&held) {
        for (file, name) in entry.implementors {
            let text = sources
                .get(&src.join(file))
                .unwrap_or_else(|| panic!("{file} is a file below the package's `src`"));
            let production = production_source(text);
            let implementors = trait_impls(&production, entry.name);
            let found = implementors
                .iter()
                .find(|found| found.name == *name)
                .unwrap_or_else(|| {
                    panic!(
                        "{name} is among the implementors of {} read in {file}: {:?}",
                        entry.name,
                        implementors
                            .iter()
                            .map(|found| found.name)
                            .collect::<Vec<_>>()
                    )
                });
            let defined = methods_at(
                &production[found.block.clone()],
                &format!("{}    ", found.indentation),
            );
            let own: Vec<&str> = declared
                .iter()
                .copied()
                .filter(|method| defined.contains(method))
                .collect();
            let unread: Vec<&str> = own
                .iter()
                .copied()
                .filter(|method| method_range(&production, found, method).is_none())
                .collect();
            assert!(
                !own.is_empty() && unread.is_empty(),
                "{name} in {file} defines `async` methods of {}, and this row reads each \
                 definition, written out or under the attribute (defined: {own:?}; not read: \
                 {unread:?})",
                entry.name
            );
        }
    }
}

/// The census on a source tree of its own, for a trait `Held`. Read: an
/// implementor that hands its method on rightly, one that hands it on to
/// another helper, and one under the attribute, which has nothing to hand
/// on. An implementor of a trait the census was not given is reported for
/// its file, with the places that name the lifetime there. Not reported: a
/// schedule mob host written out by hand, whatever it hands on (its row is
/// the schedule hosts' own); an inline test module's double; and a test
/// module's file.
#[test]
fn the_methods_a_source_tree_writes_out_by_hand_are_read_without_its_test_modules() {
    fn written_out(trait_name: &str, name: &str, hands_on: &str) -> String {
        format!(
            "impl {trait_name} for {name} {{\n    \
             fn probe<'life0, 'async_trait>(&'life0 self) -> Boxed<'async_trait, u8>\n    \
             where\n        'life0: 'async_trait,\n        Self: 'async_trait,\n    {{\n        \
             {hands_on}\n    }}\n}}\n\nimpl {name} {{\n    \
             fn probe_boxed<'a>(&'a self) -> Boxed<'a, u8> {{\n        \
             Box::pin(async move {{ 1 }})\n    }}\n}}\n\n"
        )
    }
    const RIGHT: &str = "self.probe_boxed()";
    const WRONG: &str = "self.other_boxed()";
    let src = std::path::Path::new("/package/src");
    let sources: Sources = [
        (
            "lib.rs",
            "mod held;\nmod unlisted;\nmod hosts;\n#[cfg(test)]\nmod rows;\n".to_string(),
        ),
        (
            "held.rs",
            format!(
                "{}{}#[async_trait]\nimpl Held for UnderAttribute {{\n    \
                 async fn probe(&self) -> u8 {{\n        1\n    }}\n}}\n\n\
                 #[cfg(test)]\nmod tests {{\n    impl Unlisted for InlineDouble {{\n        \
                 fn probe<'life0, 'async_trait>(&'life0 self) -> Boxed<'async_trait, u8>\n        \
                 where\n            'life0: 'async_trait,\n            Self: 'async_trait,\n        \
                 {{\n            Box::pin(async {{ 1 }})\n        }}\n    }}\n}}\n",
                written_out("Held", "Right", RIGHT),
                written_out("Held", "Wrong", WRONG)
            ),
        ),
        ("unlisted.rs", written_out("Unlisted", "Stray", RIGHT)),
        (
            "hosts.rs",
            written_out(SCHEDULE_MOB_HOST_TRAIT, "Lane", WRONG),
        ),
        ("rows.rs", written_out("Unlisted", "RowDouble", WRONG)),
    ]
    .into_iter()
    .map(|(file, text)| (src.join(file), text))
    .collect();

    assert_eq!(
        hand_written_census(&sources, src, &[("Held", vec!["probe"])]),
        HandWrittenCensus {
            faults: vec![(
                "held.rs".to_string(),
                "Wrong".to_string(),
                vec![MethodFault::WrongHandOn("probe".to_string())],
            )],
            outside: vec![(
                "unlisted.rs".to_string(),
                4,
                "fn probe<'life0, 'async_trait>(&'life0 self) -> Boxed<'async_trait, u8>"
                    .to_string(),
            )],
        }
    );
    // With no trait given, every file that writes one out is reported, the
    // schedule hosts' excepted.
    assert_eq!(
        hand_written_census(&sources, src, &[])
            .outside
            .into_iter()
            .map(|(file, places, _)| (file, places))
            .collect::<Vec<_>>(),
        [("held.rs".to_string(), 8), ("unlisted.rs".to_string(), 4)]
    );
}

/// A trait's declaration is read whatever its visibility, by the trait's
/// whole name, and its `async` methods are told from its plain ones.
#[test]
fn a_traits_async_methods_are_read_from_its_declaration() {
    let source = [
        "pub(crate) trait Reader: Send + Sync {",
        "    /// Reads.",
        "    async fn read(&self) -> u8;",
        "",
        "    fn plain(&self) -> u8;",
        "}",
        "",
        "trait ReaderOfMore {",
        "    async fn more(",
        "        &self,",
        "        count: u8,",
        "    ) -> u8;",
        "}",
        "",
        "mod inner {",
        "    pub trait Nested {",
        "        async fn nested(&self);",
        "    }",
        "}",
        "",
        "pub(super) trait Kept {",
        "    async fn kept(&self) {}",
        "    async fn other(&self);",
        "}",
        "",
        "pub trait Exported {",
        "    fn only_plain(&self);",
        "}",
        "",
    ]
    .join("\n");
    let source = source.as_str();
    assert_eq!(declared_async_trait_methods(source, "Reader"), ["read"]);
    assert_eq!(declared_trait_methods(source, "Reader"), ["read", "plain"]);
    assert_eq!(
        declared_async_trait_methods(source, "ReaderOfMore"),
        ["more"]
    );
    assert_eq!(
        declared_async_trait_methods(source, "Kept"),
        ["kept", "other"]
    );
    assert!(declared_async_trait_methods(source, "Exported").is_empty());
    assert_eq!(declared_trait_methods(source, "Exported"), ["only_plain"]);
    // A trait declared further in than column 0 and a name the text does
    // not declare are not read.
    assert!(trait_declaration(source, "Nested").is_none());
    assert!(trait_declaration(source, "Read").is_none());
}

/// The two production lane wrappers of the schedule mob host (the launch
/// mob's lane and the lanes of the host's other mobs) hand on to the host
/// they wrap the three
/// questions a schedule host asks beside a delivery: which session an
/// identity is in, and the redelivery of a mob target and of an identity
/// target whose earlier attempt recorded its dispatch. Their trait defaults
/// answer for the wrapper alone (no session; a late redelivery nothing
/// proves is never admitted), so a wrapper without the forward compiles and
/// keeps the wrapped host's own record from every mob the wrapper does not
/// serve. Each wrapper keeps the default for what its lane itself delivers
/// to a mob of its own and hands on everything else, so each forward stands
/// exactly once in each wrapper.
///
/// What a lane itself delivers is said in one place, the two `lane_fire_of_`
/// functions. Each delivery and redelivery asks the selector for its target;
/// an expiry wake asks the identity selector without using an occurrence.
/// A fire that carries a wake uses `lane_fire_of_target`, which asks the
/// selectors for the occurrence's target. No wrapper spells a target's
/// action form itself, so a redelivery cannot keep a target its delivery
/// hands on, and no wrapper resolves a mob for a target of a form its lane
/// does not deliver (what the wrapped host loads for it is its own). The
/// behavioral rows are the lane rows beside the wait rows
/// (`the_launch_mobs_lane_...`, `a_served_mobs_lane_...`) and, for a fire
/// with its wake, `a_wake_of_a_form_no_lane_delivers_resolves_no_mob_of_the_host`.
///
/// A wrapper that writes `#[async_trait]`'s expansion out by hand keeps its
/// methods' bodies in `_boxed` helpers ([`BOXED_HELPER_SUFFIX`]). What is
/// counted in a wrapper is then the trait's block together with the helper
/// of each of its methods, and a method's selector is counted where the
/// method's body stands ([`method_body_range`]).
#[test]
fn both_schedule_mob_host_wrappers_forward_the_resolution_and_the_two_redeliveries() {
    const FORWARDS: [&str; 3] = [
        ".resolve_identity_target(",
        ".deliver_existing_mob_target(",
        ".deliver_existing_identity_target(",
    ];
    const ACTION_FORMS: [&str; 2] = ["ScheduledMobAction::", "ScheduledSessionAction::"];
    let production = production_source(SCHEDULE_WIRING_SOURCE);
    let implementors = trait_impls(&production, SCHEDULE_MOB_HOST_TRAIT);
    for wrapper in LANE_WRAPPERS {
        let implementor = implementors
            .iter()
            .find(|implementor| implementor.name == wrapper)
            .unwrap_or_else(|| panic!("the schedule mob host implementation of {wrapper}"));
        let block = &production[implementor.block.clone()];
        let mut implementation = block.to_string();
        for method in methods_at(block, &format!("{}    ", implementor.indentation)) {
            let body = method_body_range(&production, implementor, method)
                .unwrap_or_else(|| panic!("the body of {wrapper}::{method}"));
            if body.start >= implementor.block.end || body.end <= implementor.block.start {
                implementation.push_str(&production[body]);
            }
        }
        let implementation = implementation.as_str();
        for forward in FORWARDS {
            assert_eq!(
                occurrences(implementation, forward),
                1,
                "{wrapper} hands {forward} on to the host it wraps, once"
            );
        }
        for form in ACTION_FORMS {
            assert_eq!(
                occurrences(implementation, form),
                0,
                "{wrapper} spells a target's action form ({form}) itself: what a lane delivers \
                 is the `lane_fire_of_` functions' to say"
            );
        }
        let selectors: &[(&str, &[&str])] = &[
            (
                "lane_fire_of_mob_target(",
                &["deliver_mob_target", "deliver_existing_mob_target"],
            ),
            (
                "lane_fire_of_identity_target(",
                &[
                    "deliver_identity_target",
                    "deliver_existing_identity_target",
                    "deliver_identity_wake",
                ],
            ),
            (
                "lane_fire_of_target(",
                &["deliver_owned_occurrence_with_wake"],
            ),
        ];
        for &(selector, methods) in selectors {
            assert_eq!(
                occurrences(implementation, selector),
                methods.len(),
                "{wrapper} must use {selector} only in {methods:?}"
            );
            for method in methods {
                let span = method_body_range(&production, implementor, method)
                    .unwrap_or_else(|| panic!("{wrapper} must define {method}"));
                assert_eq!(
                    occurrences(&production[span], selector),
                    1,
                    "{wrapper}::{method} must ask {selector} exactly once"
                );
            }
        }
    }
}
