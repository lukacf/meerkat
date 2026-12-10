//! Rows for named secret slots: a session's declared slots reach its shell
//! commands from custody, by name, and nothing else of them is shown.
//!
//! Every value here is a synthetic canary.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use meerkat_core::auth::{
    ShellSecretSlotCustody, ShellSecretSlotName, ShellSecretSlotRefusal, ShellSecretSlotValues,
};
use meerkat_core::types::SecurityMode;
use serde_json::json;

use super::{ShellConfig, ShellSecretSlots, ShellTool};
use crate::builtin::{BuiltinTool, BuiltinToolError, ToolOutput};

/// The value custody holds for the row's slot.
const CANARY: &str = "shell-slot-canary-93be";

fn slot(name: &str) -> ShellSecretSlotName {
    ShellSecretSlotName::parse(name).unwrap()
}

/// A custody that holds the values it was given and counts its reads.
#[derive(Default)]
struct HeldValues {
    values: BTreeMap<ShellSecretSlotName, String>,
    reads: AtomicUsize,
}

impl HeldValues {
    fn holding(values: &[(&str, &str)]) -> Arc<Self> {
        Arc::new(Self {
            values: values
                .iter()
                .map(|(name, value)| (slot(name), (*value).to_owned()))
                .collect(),
            reads: AtomicUsize::new(0),
        })
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl ShellSecretSlotCustody for HeldValues {
    async fn resolve(
        &self,
        slots: &BTreeSet<ShellSecretSlotName>,
    ) -> Result<ShellSecretSlotValues, ShellSecretSlotRefusal> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let mut values = ShellSecretSlotValues::new();
        for slot in slots {
            match self.values.get(slot) {
                Some(value) => values.insert(slot, value.clone()),
                None => return Err(ShellSecretSlotRefusal::NotStored { slot: slot.clone() }),
            }
        }
        Ok(values)
    }
}

/// A trusted-host `sh` configuration for `project`.
fn sh_config(project: &Path) -> ShellConfig {
    ShellConfig {
        enabled: true,
        default_timeout_secs: 30,
        restrict_to_project: false,
        shell: "sh".to_string(),
        shell_path: Some(PathBuf::from("/bin/sh")),
        project_root: project.to_path_buf(),
        security_mode: SecurityMode::Unrestricted,
        ..Default::default()
    }
}

/// A shell configuration and the named secret slots of the session it is
/// for: what a host hands a job manager.
#[derive(Clone)]
struct Slotted {
    config: ShellConfig,
    slots: ShellSecretSlots,
}

impl Slotted {
    /// A job manager whose launches resolve the slots.
    fn manager(&self) -> super::JobManager {
        super::JobManager::new(self.config.clone()).with_secret_slots(self.slots.clone())
    }

    /// The foreground shell tool over that manager.
    fn tool(&self) -> ShellTool {
        ShellTool::with_job_manager(self.config.clone(), Arc::new(self.manager()))
    }
}

/// `config` for a session whose slots are `declared`, served by `custody`.
fn declaring(config: ShellConfig, declared: &[&str], custody: Option<Arc<HeldValues>>) -> Slotted {
    Slotted {
        config,
        slots: ShellSecretSlots {
            declared: declared.iter().map(|name| slot(name)).collect(),
            inherit: BTreeSet::new(),
            custody: custody.map(|custody| custody as Arc<dyn ShellSecretSlotCustody>),
        },
    }
}

/// The call's result as the agent's surface returns it: the typed value and
/// the text the model reads.
fn shown(output: ToolOutput) -> (serde_json::Value, String) {
    match output {
        ToolOutput::JsonRenderedAsText { value, text } => (value, text),
        other => {
            let value = other.into_json().expect("a shell result is JSON");
            let text = value.to_string();
            (value, text)
        }
    }
}

/// A declared slot's value comes from custody at the launch, reaches the
/// command under the slot's name, and is replaced in everything the call
/// returns.
#[cfg(unix)]
#[tokio::test]
async fn a_declared_slot_reaches_the_command_and_its_value_is_redacted_in_the_result() {
    let project = tempfile::tempdir().unwrap();
    let custody = HeldValues::holding(&[("ROW_SLOT", CANARY)]);
    let tool = declaring(
        sh_config(project.path()),
        &["ROW_SLOT"],
        Some(custody.clone()),
    )
    .tool();

    let output = tool
        .call(json!({
            "command": "printf 'len:%s out:%s:end\\n' \"${#ROW_SLOT}\" \"$ROW_SLOT\"; \
                        printf 'err:%s:end\\n' \"$ROW_SLOT\" >&2; exit 3",
        }))
        .await
        .expect("the call ran");
    let (value, text) = shown(output);

    assert_eq!(
        value["stdout"],
        json!(format!("len:{} out:[REDACTED]:end\n", CANARY.len())),
        "the command received the slot's value and the result does not show it"
    );
    assert_eq!(value["stderr"], json!("err:[REDACTED]:end\n"));
    assert_eq!(value["exit_code"], json!(3));
    assert!(
        !text.contains(CANARY) && !value.to_string().contains(CANARY),
        "the call's result holds the slot's value"
    );
    assert_eq!(custody.reads(), 1, "the launch read custody once");
    assert!(
        !format!("{tool:?}").contains(CANARY),
        "the tool's Debug text holds the slot's value"
    );

    // The value is read again at every launch.
    tool.call(json!({"command": "true"})).await.expect("ran");
    assert_eq!(custody.reads(), 2);
}

/// A session that declares slots launches from an empty environment plus the
/// host variables its host allows by name; a session that declares none
/// launches as before.
#[cfg(unix)]
#[tokio::test]
async fn a_session_that_declares_slots_launches_from_an_empty_environment() {
    const HOME_SEEN: &str = "printf 'home:%s\\n' \"${HOME+set}\"";
    let project = tempfile::tempdir().unwrap();
    let stdout_of = |output: ToolOutput| shown(output).0["stdout"].clone();

    // Control: nothing declared, the host's environment is inherited.
    let plain = ShellTool::new(sh_config(project.path()));
    assert_eq!(
        stdout_of(plain.call(json!({"command": HOME_SEEN})).await.unwrap()),
        json!("home:set\n"),
        "the test host sets HOME, and a session that declares no slot inherits it"
    );

    let custody = HeldValues::holding(&[("ROW_SLOT", CANARY)]);
    let cleared = declaring(
        sh_config(project.path()),
        &["ROW_SLOT"],
        Some(custody.clone()),
    )
    .tool();
    assert_eq!(
        stdout_of(cleared.call(json!({"command": HOME_SEEN})).await.unwrap()),
        json!("home:\n"),
        "a session that declares a slot does not inherit the host's environment"
    );

    let mut allowing = declaring(sh_config(project.path()), &["ROW_SLOT"], Some(custody));
    allowing.slots.inherit = BTreeSet::from(["HOME".to_owned()]);
    let allowed = allowing.tool();
    assert_eq!(
        stdout_of(allowed.call(json!({"command": HOME_SEEN})).await.unwrap()),
        json!("home:set\n"),
        "a host variable the host allows by name is inherited"
    );
}

/// A declared slot with no stored value, or with no custody to read it,
/// refuses the call typed and by name before anything runs.
#[cfg(unix)]
#[tokio::test]
async fn a_declared_slot_without_a_value_refuses_the_call_before_anything_runs() {
    let project = tempfile::tempdir().unwrap();
    let marker = project.path().join("ran");
    let command = json!({"command": "printf ran > ran"});
    let refusal_of = |error: BuiltinToolError| match error {
        BuiltinToolError::EntryRefused(refused) => match *refused {
            meerkat_core::ToolError::ExecutionFailedWithData { data, .. } => data,
            other => panic!("the refusal carries typed data, got {other:?}"),
        },
        other => panic!("the call is refused before its effect, got {other:?}"),
    };

    let empty = declaring(
        sh_config(project.path()),
        &["ROW_SLOT"],
        Some(HeldValues::holding(&[])),
    )
    .tool();
    let refused = empty
        .call(command.clone())
        .await
        .expect_err("no value is stored for the slot");
    assert_eq!(
        refusal_of(refused),
        json!({"kind": "shell_secret_slot_refused", "refusal": "not_stored", "slot": "ROW_SLOT"})
    );

    let unserved = declaring(sh_config(project.path()), &["ROW_SLOT"], None).tool();
    let refused = unserved
        .call(command)
        .await
        .expect_err("nothing serves the slot's custody");
    assert_eq!(
        refusal_of(refused),
        json!({"kind": "shell_secret_slot_refused", "refusal": "no_custody"})
    );

    assert!(!marker.exists(), "a refused call ran its command");
}

/// A custody that cannot answer.
struct Unanswering;

#[async_trait::async_trait]
impl ShellSecretSlotCustody for Unanswering {
    async fn resolve(
        &self,
        _slots: &BTreeSet<ShellSecretSlotName>,
    ) -> Result<ShellSecretSlotValues, ShellSecretSlotRefusal> {
        Err(ShellSecretSlotRefusal::Unavailable)
    }
}

/// A custody that answers "no value is stored" for a slot nobody asked it
/// for.
struct NamingAnotherSlot;

#[async_trait::async_trait]
impl ShellSecretSlotCustody for NamingAnotherSlot {
    async fn resolve(
        &self,
        _slots: &BTreeSet<ShellSecretSlotName>,
    ) -> Result<ShellSecretSlotValues, ShellSecretSlotRefusal> {
        Err(ShellSecretSlotRefusal::NotStored {
            slot: slot("UNASKED_CANARY_5D0C"),
        })
    }
}

/// A refusal names a slot only when the launch asked for that slot. A name
/// the custody chose itself is a text of the custody's: the call is refused
/// by kind alone and the result the agent reads does not hold it.
#[cfg(unix)]
#[tokio::test]
async fn a_custodys_refusal_names_only_a_slot_the_launch_asked_for() {
    let project = tempfile::tempdir().unwrap();
    let marker = project.path().join("ran");
    let tool = Slotted {
        config: sh_config(project.path()),
        slots: ShellSecretSlots {
            declared: BTreeSet::from([slot("ROW_SLOT")]),
            inherit: BTreeSet::new(),
            custody: Some(Arc::new(NamingAnotherSlot)),
        },
    }
    .tool();

    let refused = tool
        .call(json!({"command": "printf ran > ran"}))
        .await
        .expect_err("the custody refuses");
    let refused = match refused {
        BuiltinToolError::EntryRefused(refused) => *refused,
        other => panic!("the call is refused before its effect, got {other:?}"),
    };
    let shown = format!("{refused} {refused:?}");
    assert!(
        !shown.contains("UNASKED_CANARY_5D0C"),
        "the refusal shows a name the custody chose: {shown}"
    );
    match refused {
        meerkat_core::ToolError::ExecutionFailedWithData { message, data } => {
            assert_eq!(
                data,
                json!({"kind": "shell_secret_slot_refused", "refusal": "unavailable"})
            );
            assert_eq!(message, "the secret-slot custody is unavailable");
        }
        other => panic!("the refusal carries typed data, got {other:?}"),
    }
    assert!(!marker.exists(), "a refused call ran its command");
}

/// A custody that cannot answer refuses the call typed before anything runs,
/// and the result the agent reads is the refusal's kind and Meerkat's own
/// sentence: the custody has no way to put a text of its own into it.
#[cfg(unix)]
#[tokio::test]
async fn a_custody_that_cannot_answer_refuses_the_call_with_its_kind_and_no_text_of_its_own() {
    let project = tempfile::tempdir().unwrap();
    let marker = project.path().join("ran");
    let tool = Slotted {
        config: sh_config(project.path()),
        slots: ShellSecretSlots {
            declared: BTreeSet::from([slot("ROW_SLOT")]),
            inherit: BTreeSet::new(),
            custody: Some(Arc::new(Unanswering)),
        },
    }
    .tool();

    let refused = tool
        .call(json!({"command": "printf ran > ran"}))
        .await
        .expect_err("the custody does not answer");
    match refused {
        BuiltinToolError::EntryRefused(refused) => match *refused {
            meerkat_core::ToolError::ExecutionFailedWithData { message, data } => {
                assert_eq!(
                    data,
                    json!({"kind": "shell_secret_slot_refused", "refusal": "unavailable"})
                );
                assert_eq!(message, "the secret-slot custody is unavailable");
            }
            other => panic!("the refusal carries typed data, got {other:?}"),
        },
        other => panic!("the call is refused before its effect, got {other:?}"),
    }
    assert!(!marker.exists(), "a refused call ran its command");
}

/// A configured per-agent value under a declared slot's name never replaces
/// the value custody holds.
#[cfg(unix)]
#[tokio::test]
async fn a_configured_value_under_a_slots_name_does_not_replace_custodys() {
    let project = tempfile::tempdir().unwrap();
    let mut config = declaring(
        sh_config(project.path()),
        &["ROW_SLOT"],
        Some(HeldValues::holding(&[("ROW_SLOT", CANARY)])),
    );
    config
        .config
        .env_vars
        .insert("ROW_SLOT".to_owned(), "configured".to_owned());
    config
        .config
        .env_vars
        .insert("ROW_PLAIN".to_owned(), "plain".to_owned());
    let tool = config.tool();

    let output = tool
        .call(json!({"command": "printf '%s %s\\n' \"${#ROW_SLOT}\" \"${#ROW_PLAIN}\""}))
        .await
        .expect("the call ran");
    assert_eq!(
        shown(output).0["stdout"],
        json!(format!("{} 5\n", CANARY.len())),
        "the slot holds custody's value and other configured variables still arrive"
    );
}

/// A call with text on standard input still gets its pipe when the launch
/// starts from an empty environment.
#[cfg(unix)]
#[tokio::test]
async fn standard_input_text_reaches_a_command_launched_from_an_empty_environment() {
    let project = tempfile::tempdir().unwrap();
    let tool = declaring(
        sh_config(project.path()),
        &["ROW_SLOT"],
        Some(HeldValues::holding(&[("ROW_SLOT", CANARY)])),
    )
    .tool();

    let output = tool
        .call(json!({
            "command": "IFS= read -r line; \
                        printf 'in:%s slot:%s home:%s\\n' \"$line\" \"${#ROW_SLOT}\" \"${HOME+set}\"",
            "stdin": "fed text\n",
        }))
        .await
        .expect("the call ran");
    assert_eq!(
        shown(output).0["stdout"],
        json!(format!("in:fed text slot:{} home:\n", CANARY.len())),
        "the command read its standard input, holds its slot and inherits nothing"
    );
}

// ==================== Output longer than its cap ====================

/// The value custody holds for the rows whose output is cut: no three
/// characters of it occur in a pad, an identifier or the omission marker.
const CUT_CANARY: &str = "Qz7Jx4Vw9Kp2Mb6Td8Rg1Y";

/// The output cap of the rows whose output is cut: stdout shows twenty
/// characters from each end, stderr ten.
const CUT_CAP: usize = 40;

/// The first three characters in a row of `value` that `text` holds.
///
/// The names of temporary directories are taken out of `text` first
/// ([`without_temporary_directory_names`]). A result says where its command
/// ran, and the rows run in directories whose names end in six random
/// letters and digits. Six such characters spell three characters in a row
/// of a 22-character value about once in three thousand names: four places
/// in the name, twenty parts of the value, 62 letters and digits. Such a
/// name is chosen before the launch and holds nothing of a slot's value.
fn part_shown<'a>(value: &'a str, text: &str) -> Option<&'a str> {
    let text = without_temporary_directory_names(text);
    (0..=value.len().saturating_sub(3))
        .map(|start| &value[start..start + 3])
        .find(|part| text.contains(part))
}

/// `text` with a space in place of each name `tempfile` gives the rows'
/// directories: `.tmp` and six letters or digits. Everything else stays,
/// also what follows such a name, and the space keeps what stood on either
/// side of a name apart.
fn without_temporary_directory_names(text: &str) -> String {
    const PREFIX: &str = ".tmp";
    const RANDOM: usize = 6;

    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(PREFIX) {
        let after = &rest[at + PREFIX.len()..];
        let random = after
            .bytes()
            .take(RANDOM)
            .take_while(u8::is_ascii_alphanumeric)
            .count();
        kept.push_str(&rest[..at]);
        if random == RANDOM {
            kept.push(' ');
            rest = &after[RANDOM..];
        } else {
            kept.push_str(PREFIX);
            rest = after;
        }
    }
    kept.push_str(rest);
    kept
}

/// A temporary directory's name is no place where a slot's value can stand.
/// A result says where its command ran, and a name that happens to spell
/// three characters in a row of the value is not a part of the value shown.
/// The same characters anywhere else are, also right after such a name.
#[test]
fn a_temporary_directorys_name_is_not_taken_for_a_part_of_the_value() {
    let part = &CUT_CANARY[4..7];

    let in_the_name = format!(r#"{{"working_root":"/tmp/.tmp{part}abc/work"}}"#);
    assert_eq!(
        part_shown(CUT_CANARY, &in_the_name),
        None,
        "a temporary directory's name was searched: {in_the_name}"
    );

    let in_a_stream = format!(r#"{{"stdout":"{part}"}}"#);
    assert_eq!(part_shown(CUT_CANARY, &in_a_stream), Some(part));
    let after_the_name = format!("/tmp/.tmp{part}abc/{part}");
    assert_eq!(part_shown(CUT_CANARY, &after_the_name), Some(part));
    // `.tmp` with fewer than six letters and digits after it is not such a
    // name.
    let in_another_name = format!("/tmp/.tmp{part}/work");
    assert_eq!(part_shown(CUT_CANARY, &in_another_name), Some(part));
    // What stood on either side of a name is not read as one text.
    let around_the_name = format!("{}.tmpAbC123{}", &part[..1], &part[1..]);
    assert_eq!(part_shown(CUT_CANARY, &around_the_name), None);
}

/// `project`'s configuration with the short cap, declaring the row's slot
/// with the value the cut rows judge.
fn cut_config(project: &Path) -> Slotted {
    declaring(
        ShellConfig {
            max_output_chars: CUT_CAP,
            ..sh_config(project)
        },
        &["ROW_SLOT"],
        Some(HeldValues::holding(&[("ROW_SLOT", CUT_CANARY)])),
    )
}

/// One line on each stream, longer than the cap, with `variable`'s value
/// four characters from each end: the shown head would end inside the first
/// copy and the shown tail would start inside the second.
fn cut_command(variable: &str) -> String {
    let line = format!(
        "printf '%s%s%s%s%s' aaaa \"${variable}\" {} \"${variable}\" bbbb",
        "f".repeat(60)
    );
    format!("{line}; {line} >&2")
}

/// A value the output cap would cut is replaced before the cut: neither end
/// of a shortened stream shows a part of it.
#[cfg(unix)]
#[tokio::test]
async fn a_slot_value_at_the_edge_of_shortened_output_is_not_shown_in_part() {
    let project = tempfile::tempdir().unwrap();
    let tool = cut_config(project.path()).tool();

    let output = tool
        .call(json!({"command": cut_command("ROW_SLOT")}))
        .await
        .expect("the call ran");
    let (value, text) = shown(output);

    for stream in ["stdout", "stderr"] {
        let shown = value[stream].as_str().expect("a stream is text");
        assert!(
            shown.contains("omitted"),
            "the row's {stream} is longer than its cap: {shown}"
        );
        assert_eq!(
            part_shown(CUT_CANARY, shown),
            None,
            "the shortened {stream} shows a part of the slot's value: {shown}"
        );
    }
    let stdout = value["stdout"].as_str().expect("stdout is text");
    assert!(
        stdout.starts_with("aaaa[REDACTED]") && stdout.ends_with("[REDACTED]bbbb"),
        "each end of the shortened stdout shows the replacement: {stdout}"
    );
    assert_eq!(
        part_shown(CUT_CANARY, &format!("{value} {text}")),
        None,
        "the call's result shows a part of the slot's value"
    );
}

// ==================== An end the command did not make ====================

/// A call that runs into its timeout is ended there, and each of its streams
/// ends where the command stood. The first characters of a slot's value at
/// such an end are replaced, as at any cut.
#[cfg(unix)]
#[tokio::test]
async fn a_timed_out_calls_output_shows_no_first_part_of_a_slots_value_at_its_end() {
    let project = tempfile::tempdir().unwrap();
    let tool = declaring(
        sh_config(project.path()),
        &["ROW_SLOT"],
        Some(HeldValues::holding(&[("ROW_SLOT", CUT_CANARY)])),
    )
    .tool();

    // On each stream the value less its last eight characters, then a wait
    // that only the timeout ends.
    let output = tool
        .call(json!({
            "command": "printf 'out:%s' \"${ROW_SLOT%????????}\"; \
                        printf 'err:%s' \"${ROW_SLOT%????????}\" >&2; /bin/sleep 30",
            "timeout_secs": 1,
        }))
        .await
        .expect("the call ran into its timeout");
    let (value, text) = shown(output);

    assert_eq!(
        value["timed_out"],
        json!(true),
        "the row's call timed out: {value}"
    );
    assert_eq!(
        part_shown(CUT_CANARY, &format!("{value} {text}")),
        None,
        "the timed out call's result shows a part of the slot's value: {value}"
    );
    assert_eq!(value["stdout"], json!("out:[REDACTED]"));
    assert_eq!(value["stderr"], json!("err:[REDACTED]"));
}

/// A command that ends by itself made its own end: what it wrote last is
/// its output, and the same characters there are not a cut value.
#[cfg(unix)]
#[tokio::test]
async fn a_finished_calls_output_keeps_what_it_wrote_last() {
    let project = tempfile::tempdir().unwrap();
    let tool = declaring(
        sh_config(project.path()),
        &["ROW_SLOT"],
        Some(HeldValues::holding(&[("ROW_SLOT", CUT_CANARY)])),
    )
    .tool();

    let output = tool
        .call(json!({"command": "printf 'out:%s' \"${ROW_SLOT%????????}\""}))
        .await
        .expect("the call ran");
    let (value, _text) = shown(output);

    assert_eq!(value["timed_out"], json!(false));
    assert_eq!(
        value["stdout"],
        json!(format!("out:{}", &CUT_CANARY[..CUT_CANARY.len() - 8])),
        "a finished command's own last characters stay"
    );
}

/// What the rows of a process the launch ended run: the value less its last
/// eight characters on the error stream (and, with `on_stdout`, on standard
/// output), then a wait started in the background with `kept` as its
/// redirections, then the shell's own exit. The shell ended; the launch ends
/// the wait, and with it the streams the wait held.
#[cfg(unix)]
fn command_that_leaves_a_process(on_stdout: bool, kept: &str) -> String {
    let out = if on_stdout {
        "printf 'out:%s' \"${ROW_SLOT%????????}\"; "
    } else {
        ""
    };
    format!("{out}printf 'err:%s' \"${{ROW_SLOT%????????}}\" >&2; /bin/sleep 30 {kept} & exit 0")
}

/// A command's shell can end while a process it started still holds the
/// streams. The launch ends that process, so the streams end where the launch
/// ended them: the first characters of a slot's value there are replaced, as
/// at any cut.
#[cfg(unix)]
#[tokio::test]
async fn a_call_whose_started_process_the_launch_ended_shows_no_first_part_of_a_slots_value() {
    let project = tempfile::tempdir().unwrap();
    let tool = declaring(
        sh_config(project.path()),
        &["ROW_SLOT"],
        Some(HeldValues::holding(&[("ROW_SLOT", CUT_CANARY)])),
    )
    .tool();

    let output = tool
        .call(json!({"command": command_that_leaves_a_process(true, "")}))
        .await
        .expect("the call ran");
    let (value, text) = shown(output);

    assert_eq!(
        (&value["timed_out"], &value["exit_code"]),
        (&json!(false), &json!(0)),
        "the row's shell ended by itself: {value}"
    );
    assert_eq!(
        part_shown(CUT_CANARY, &format!("{value} {text}")),
        None,
        "the call's result shows a part of the slot's value: {value}"
    );
    assert_eq!(value["stdout"], json!("out:[REDACTED]"));
    assert_eq!(value["stderr"], json!("err:[REDACTED]"));
}

// ==================== A value that ends with a line end ====================

/// A value read from a file often ends with a line end, and a command that
/// takes it through a command substitution prints it without that end. The
/// value is replaced in both forms.
#[cfg(unix)]
#[tokio::test]
async fn a_slots_value_that_ends_with_a_line_end_is_replaced_without_it_too() {
    let project = tempfile::tempdir().unwrap();
    let with_line_end = format!("{CANARY}\n");
    let tool = declaring(
        sh_config(project.path()),
        &["ROW_SLOT"],
        Some(HeldValues::holding(&[("ROW_SLOT", &with_line_end)])),
    )
    .tool();

    let output = tool
        .call(json!({
            "command": "v=$(printf '%s' \"$ROW_SLOT\"); printf 'sub:%s:end\\n' \"$v\"; \
                        printf 'raw:%s:end\\n' \"$ROW_SLOT\"",
        }))
        .await
        .expect("the call ran");
    let (value, text) = shown(output);

    assert!(
        !format!("{value} {text}").contains(CANARY),
        "the call's result holds the slot's value: {value}"
    );
    assert_eq!(
        value["stdout"],
        json!("sub:[REDACTED]:end\nraw:[REDACTED]:end\n")
    );
}

// ==================== Detached jobs ====================

#[derive(Debug)]
struct NoDelivery;

#[async_trait::async_trait]
impl super::ShellJobDeliveryProjector for NoDelivery {
    async fn project_job(&self, _job_id: &str) -> Result<(), String> {
        Ok(())
    }
}

/// The realm the detached rows' job store files jobs under.
const JOBS_REALM: &str = "slot-rows";

/// A durable job runtime of its own for one session.
struct Jobs {
    _root: tempfile::TempDir,
    work: PathBuf,
    session: meerkat_core::SessionId,
    runtime: super::DurableShellJobRuntime,
    store: Arc<dyn meerkat_jobs::DetachedJobStore>,
}

impl Jobs {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let work = root.path().join("work");
        std::fs::create_dir(&work).unwrap();
        let work = work.canonicalize().unwrap();
        let session = meerkat_core::SessionId::new();
        let store: Arc<dyn meerkat_jobs::DetachedJobStore> = Arc::new(
            meerkat_jobs::SqliteDetachedJobStore::open(root.path().join("jobs.db")).unwrap(),
        );
        let blobs: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::FsBlobStore::new(root.path().join("blobs")));
        let runtime = super::DurableShellJobRuntime::new(
            JOBS_REALM,
            session.clone(),
            store.clone(),
            blobs,
            Arc::new(NoDelivery),
        )
        .unwrap();
        Self {
            _root: root,
            work,
            session,
            runtime,
            store,
        }
    }

    /// A job manager of the session over `slotted`.
    fn manager(&self, slotted: Slotted) -> Arc<super::JobManager> {
        Arc::new(
            slotted
                .manager()
                .bind_canonical_async_ops(
                    self.session.clone(),
                    Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new()),
                )
                .with_durable_job_runtime(self.runtime.clone()),
        )
    }

    /// The shell tool and the job status tool of one session over `config`.
    fn tools(&self, slotted: Slotted) -> (ShellTool, super::ShellJobStatusTool) {
        let manager = self.manager(slotted.clone());
        (
            ShellTool::with_job_manager(slotted.config, manager.clone()),
            super::ShellJobStatusTool::new(manager),
        )
    }

    /// Every stored artifact of the session's jobs, as text: what the blob
    /// store holds on disk, each artifact's data decoded.
    fn stored_results(&self) -> String {
        use base64::Engine;

        fn read_into(directory: &Path, text: &mut String) {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    read_into(&path, text);
                    continue;
                }
                let bytes = std::fs::read(&path).unwrap();
                let decoded = serde_json::from_slice::<serde_json::Value>(&bytes)
                    .ok()
                    .and_then(|artifact| {
                        base64::engine::general_purpose::STANDARD
                            .decode(artifact["data"].as_str()?)
                            .ok()
                    })
                    .unwrap_or(bytes);
                text.push_str(&String::from_utf8_lossy(&decoded));
                text.push('\n');
            }
        }
        let mut text = String::new();
        read_into(&self._root.path().join("blobs"), &mut text);
        text
    }

    /// How many jobs the store holds for the session.
    async fn stored_jobs(&self) -> usize {
        self.store
            .list_for_origin(JOBS_REALM, &self.session, 10)
            .await
            .unwrap()
            .len()
    }
}

/// A detached job of a session that declares a slot receives the slot's
/// value, and neither what its status returns nor what the job store holds
/// shows it.
#[cfg(unix)]
#[tokio::test]
async fn a_detached_jobs_output_and_records_never_show_a_slots_value() {
    let jobs = Jobs::new();
    let (shell, status) = jobs.tools(declaring(
        sh_config(&jobs.work),
        &["ROW_SLOT"],
        Some(HeldValues::holding(&[("ROW_SLOT", CANARY)])),
    ));

    let submitted = shell
        .call(json!({
            "command": "printf 'len:%s out:%s:end home:%s\\n' \
                        \"${#ROW_SLOT}\" \"$ROW_SLOT\" \"${HOME+set}\"; \
                        printf 'err:%s:end\\n' \"$ROW_SLOT\" >&2",
            "background": true,
        }))
        .await
        .expect("the job was submitted");
    let job_id = shown(submitted).0["job_id"].as_str().unwrap().to_owned();

    let finished = tokio::time::timeout(std::time::Duration::from_mins(1), async {
        loop {
            let read = shown(status.call(json!({"job_id": job_id})).await.unwrap());
            let state = read.0["status"]["status"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if state != "running" && state != "queued" {
                break read;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the job ends");
    let (value, text) = finished;
    let read = format!("{value} {text}");
    assert!(
        read.contains(&format!("len:{} out:[REDACTED]:end home:", CANARY.len())),
        "the job received the slot's value from an empty environment and its output hides it: \
         {read}"
    );
    assert!(read.contains("err:[REDACTED]:end"), "{read}");
    assert!(
        !read.contains(CANARY),
        "the job's status holds the slot's value"
    );

    let stored = jobs
        .store
        .list_for_origin(JOBS_REALM, &jobs.session, 10)
        .await
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert!(
        !format!("{stored:?}").contains(CANARY),
        "the job store holds the slot's value"
    );
}

/// Reads a job's status until the job has ended, and returns that read.
#[cfg(unix)]
async fn ended(status: &super::ShellJobStatusTool, job_id: &str) -> (serde_json::Value, String) {
    tokio::time::timeout(std::time::Duration::from_mins(1), async {
        loop {
            let read = shown(status.call(json!({"job_id": job_id})).await.unwrap());
            let state = read.0["status"]["status"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if state != "running" && state != "queued" {
                break read;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the job ends")
}

/// A detached job whose shell ended while a process it started still held
/// the streams: the job completed, the launch ended that process, and what
/// the job's status returns and its stored result hold shows no first
/// characters of a slot's value at the end of either stream.
#[cfg(unix)]
#[tokio::test]
async fn a_detached_job_whose_started_process_the_launch_ended_keeps_no_first_part_of_a_slots_value()
 {
    let jobs = Jobs::new();
    let (shell, status) = jobs.tools(declaring(
        sh_config(&jobs.work),
        &["ROW_SLOT"],
        Some(HeldValues::holding(&[("ROW_SLOT", CUT_CANARY)])),
    ));

    let submitted = shell
        .call(json!({"command": command_that_leaves_a_process(true, ""), "background": true}))
        .await
        .expect("the job was submitted");
    let job_id = shown(submitted).0["job_id"].as_str().unwrap().to_owned();
    let (value, text) = ended(&status, &job_id).await;

    let read = format!("{value} {text}");
    assert_eq!(
        value["status"]["status"],
        json!("completed"),
        "the row's shell ended by itself: {read}"
    );
    assert!(
        read.contains("out:[REDACTED]") && read.contains("err:[REDACTED]"),
        "each stream ends with the replacement: {read}"
    );
    assert_eq!(
        part_shown(CUT_CANARY, &format!("{read}\n{}", jobs.stored_results())),
        None,
        "the job's status or its stored result shows a part of the slot's value: {read}"
    );
}

/// A finished detached job over `config` whose two streams were each
/// shortened inside `variable`'s value, with the manager that ran it and its
/// id.
#[cfg(unix)]
async fn shortened_job(
    jobs: &Jobs,
    slotted: Slotted,
    variable: &str,
) -> (Arc<super::JobManager>, String) {
    let manager = jobs.manager(slotted.clone());
    let shell = ShellTool::with_job_manager(slotted.config, manager.clone());

    let submitted = shell
        .call(json!({"command": cut_command(variable), "background": true}))
        .await
        .expect("the job was submitted");
    let job_id = shown(submitted).0["job_id"].as_str().unwrap().to_owned();
    ended(&super::ShellJobStatusTool::new(manager.clone()), &job_id).await;
    (manager, job_id)
}

/// What a finished job's session is told when it ends.
#[cfg(unix)]
async fn end_notice(manager: &super::JobManager, job_id: &str) -> String {
    use meerkat_core::completion_feed::{CompletionEnrichment, CompletionEnrichmentProvider};

    let operation = manager
        .canonical_operation_for_job(&super::JobId::from_string(job_id))
        .expect("the job has its operation");
    let notice = tokio::time::timeout(std::time::Duration::from_mins(1), async {
        loop {
            match manager.enrich(&operation) {
                CompletionEnrichment::Found(data) => break data,
                CompletionEnrichment::Busy => tokio::task::yield_now().await,
                CompletionEnrichment::Missing => panic!("a finished job has its notice"),
            }
        }
    })
    .await
    .expect("the notice is read");
    assert_eq!(notice.job_id, job_id);
    notice.detail
}

/// `text` holds shortened output, no three characters in a row of the cut
/// rows' value, and the replacement where the value stood.
#[track_caller]
fn assert_shortened_without_a_part(what: &str, text: &str) {
    assert!(
        text.contains("omitted"),
        "{what} holds output longer than its cap: {text}"
    );
    assert_eq!(
        part_shown(CUT_CANARY, text),
        None,
        "{what} shows a part of the value: {text}"
    );
    assert!(
        text.contains("aaaa[REDACTED]") && text.contains("[REDACTED]bbbb"),
        "{what} shows the replacement at both ends: {text}"
    );
}

/// A detached job's status read shows no part of a slot's value at either
/// end of a shortened stream.
#[cfg(unix)]
#[tokio::test]
async fn a_shortened_jobs_status_shows_no_part_of_a_slots_value() {
    let jobs = Jobs::new();
    let (manager, job_id) = shortened_job(&jobs, cut_config(&jobs.work), "ROW_SLOT").await;

    let (value, text) = shown(
        super::ShellJobStatusTool::new(manager)
            .call(json!({"job_id": job_id}))
            .await
            .unwrap(),
    );
    assert_shortened_without_a_part("the job's status", &format!("{value} {text}"));
}

/// The list of a session's jobs shows no part of a slot's value. (The list
/// holds no output today; the row keeps it so.)
#[cfg(unix)]
#[tokio::test]
async fn a_shortened_jobs_list_entry_shows_no_part_of_a_slots_value() {
    let jobs = Jobs::new();
    let (manager, job_id) = shortened_job(&jobs, cut_config(&jobs.work), "ROW_SLOT").await;

    let (value, text) = shown(
        super::ShellJobsListTool::new(manager)
            .call(json!({}))
            .await
            .unwrap(),
    );
    let read = format!("{value} {text}");
    assert!(read.contains(&job_id), "the list names the job: {read}");
    assert_eq!(
        part_shown(CUT_CANARY, &read),
        None,
        "the job list shows a part of the slot's value: {read}"
    );
}

/// The notice a finished job gives its session shows no part of a slot's
/// value.
#[cfg(unix)]
#[tokio::test]
async fn a_shortened_jobs_end_notice_shows_no_part_of_a_slots_value() {
    let jobs = Jobs::new();
    let (manager, job_id) = shortened_job(&jobs, cut_config(&jobs.work), "ROW_SLOT").await;

    let notice = end_notice(&manager, &job_id).await;
    assert_shortened_without_a_part("the job's end notice", &notice);
}

/// What is stored of a finished job shows no part of a slot's value: the
/// result on disk, the job store's rows, and the status another manager
/// reads back from them.
#[cfg(unix)]
#[tokio::test]
async fn a_shortened_jobs_stored_output_holds_no_part_of_a_slots_value() {
    let jobs = Jobs::new();
    let (manager, job_id) = shortened_job(&jobs, cut_config(&jobs.work), "ROW_SLOT").await;
    drop(manager);

    assert_shortened_without_a_part("the stored result", &jobs.stored_results());

    let rows = jobs
        .store
        .list_for_origin(JOBS_REALM, &jobs.session, 10)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        part_shown(CUT_CANARY, &format!("{rows:?}")),
        None,
        "the job store holds a part of the slot's value"
    );

    let (_shell, status) = jobs.tools(cut_config(&jobs.work));
    let (value, text) = shown(status.call(json!({"job_id": job_id})).await.unwrap());
    assert_shortened_without_a_part(
        "the status another manager reads from the store",
        &format!("{value} {text}"),
    );
}

/// The bytes a monitor keeps of its stderr in the monitor rows.
const KEPT_STDERR_BYTES: usize = 64;

/// A finished monitor over `config` whose stderr is longer than what a
/// monitor keeps, so the kept tail starts inside `variable`'s value; returns
/// everything stored of it and its status, as text.
#[cfg(unix)]
async fn monitor_with_a_cut_stderr_tail(jobs: &Jobs, slotted: Slotted, variable: &str) -> String {
    use super::job_manager::MonitorStartOptions;

    let manager = jobs.manager(slotted);
    // One hundred pad bytes, the value, then twelve bytes fewer than a
    // monitor keeps: the last bytes a monitor keeps start twelve bytes into
    // the value.
    let command = format!(
        "printf '%s%s%s' {} \"${variable}\" {} >&2; printf '%s\\n' '{{\"type\":\"complete\"}}'",
        "d".repeat(100),
        "e".repeat(KEPT_STDERR_BYTES - (CUT_CANARY.len() - 12))
    );
    let mut options = MonitorStartOptions::default();
    options.limits.max_retained_diagnostic_bytes = KEPT_STDERR_BYTES;
    let job_id = manager
        .spawn_monitor_for_call(&command, None, 30, "cut-stderr-row", options)
        .await
        .expect("the monitor started")
        .to_string();
    let (value, text) = ended(&super::ShellJobStatusTool::new(manager.clone()), &job_id).await;
    drop(manager);
    format!("{value} {text}\n{}", jobs.stored_results())
}

/// `read` holds a monitor's kept stderr tail, starting with the replacement
/// and with no three characters in a row of the value.
#[track_caller]
fn assert_kept_tail_without_a_part(read: &str) {
    assert!(
        read.contains("eeeeeeee"),
        "the read holds the monitor's kept stderr: {read}"
    );
    assert_eq!(
        part_shown(CUT_CANARY, read),
        None,
        "the monitor's kept stderr shows a part of the value: {read}"
    );
    assert!(
        read.contains("[REDACTED]eeee"),
        "the kept stderr starts with the replacement: {read}"
    );
}

/// A monitor keeps the end of its stderr. Where that kept part starts inside
/// a slot's value, the rest of the value is replaced, not shown.
#[cfg(unix)]
#[tokio::test]
async fn a_monitors_kept_stderr_shows_no_part_of_a_slots_value() {
    let jobs = Jobs::new();
    let read = monitor_with_a_cut_stderr_tail(&jobs, cut_config(&jobs.work), "ROW_SLOT").await;
    assert_kept_tail_without_a_part(&read);
}

// ==================== A confined launch ====================

/// A confined launch of a session with slots takes nothing from the host's
/// environment: the host variables its host named for a launch from an
/// empty environment reach a trusted launch only. The slot's value and the
/// configured variables reach both.
#[tokio::test]
async fn a_confined_launch_of_a_session_with_slots_reads_no_host_variable() {
    use std::ffi::OsStr;

    use meerkat_core::confinement::{
        ConfinementSpec, FilesystemAccess, IpNetworkAccess, PathAccess, PlatformBaseline,
    };

    use super::custody_spawn::{ConfinementBinding, environment};

    // An observed parent environment canary, never mutated by tests.
    assert!(
        std::env::var_os("PATH").is_some(),
        "parent PATH canary required"
    );
    let project = tempfile::tempdir().unwrap();
    let mut slotted = declaring(
        sh_config(project.path()),
        &["ROW_SLOT"],
        Some(HeldValues::holding(&[("ROW_SLOT", CANARY)])),
    );
    slotted.slots.inherit.insert("PATH".to_owned());
    slotted
        .config
        .env_vars
        .insert("EXPLICIT_VALUE".into(), "explicit".into());
    let names = |variables: &BTreeMap<std::ffi::OsString, std::ffi::OsString>| {
        variables
            .keys()
            .map(|name| name.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };

    let trusted = environment(
        &slotted.config,
        &slotted.slots,
        project.path(),
        &ConfinementBinding::TrustedHost,
    )
    .await
    .expect("the slot resolves");
    assert_eq!(
        names(&trusted.variables),
        ["EXPLICIT_VALUE", "PATH", "PWD", "ROW_SLOT"],
        "a trusted launch takes the host variable its host named"
    );

    let required = ConfinementBinding::new(&super::ShellConfinement::Required {
        requirement: ConfinementSpec {
            baseline: PlatformBaseline::CommandRuntimeV1,
            read: FilesystemAccess::Paths(vec![PathAccess::Subtree(project.path().to_owned())]),
            write: FilesystemAccess::Paths(vec![PathAccess::Subtree(project.path().to_owned())]),
            deny_read: vec![],
            deny_write: vec![],
            network: IpNetworkAccess::Denied,
            unix_connect: vec![],
            require_descendant_termination: false,
        }
        .try_into()
        .unwrap(),
    });
    let confined = environment(&slotted.config, &slotted.slots, project.path(), &required)
        .await
        .expect("the slot resolves");
    assert_eq!(
        names(&confined.variables),
        ["EXPLICIT_VALUE", "PWD", "ROW_SLOT"],
        "a confined launch holds the working directory, the configured variables and the \
         slots, and no host variable"
    );
    assert_eq!(
        confined.variables.get(OsStr::new("ROW_SLOT")),
        Some(&std::ffi::OsString::from(CANARY)),
        "the confined launch receives the slot's value"
    );
    assert_eq!(confined.slot_values, [CANARY.to_owned()]);
}

// ==================== A monitor's standard output ====================

/// A value of three lines: a stream that is read line by line holds it on
/// no one line.
const LINES_CANARY: &str = "Mx4Kq9Zt2Lp7\nVb8Nw3Hs6Dj1\nRc5Fy0Gu4Ae9";

/// A value that JSON writes with an escape: a frame that carries it holds
/// other text than the value. It also holds a single quote, which an error
/// that quotes a string leaves as it is.
const QUOTED_CANARY: &str = "Qw7Jz3Kd9'Rm4Hs6Yc2\"Tn5Lm2Xb8";

/// A finished monitor of a session whose slot `ROW_SLOT` holds `value`, run
/// over `command` under `protocol`; returns its status, everything stored of
/// it and the session's stored jobs, as text.
#[cfg(unix)]
async fn monitor_read(
    jobs: &Jobs,
    value: &str,
    command: &str,
    protocol: super::MonitorOutputProtocol,
    label: &str,
) -> String {
    use super::job_manager::MonitorStartOptions;

    let manager = jobs.manager(declaring(
        sh_config(&jobs.work),
        &["ROW_SLOT"],
        Some(HeldValues::holding(&[("ROW_SLOT", value)])),
    ));
    let options = MonitorStartOptions {
        protocol,
        ..MonitorStartOptions::default()
    };
    let job_id = manager
        .spawn_monitor_for_call(command, None, 30, label, options)
        .await
        .expect("the monitor started")
        .to_string();
    let (status, text) = ended(&super::ShellJobStatusTool::new(manager.clone()), &job_id).await;
    drop(manager);
    let stored = jobs
        .store
        .list_for_origin(JOBS_REALM, &jobs.session, 10)
        .await
        .unwrap();
    format!("{status} {text}\n{}\n{stored:?}", jobs.stored_results())
}

/// `read` holds no line of the three-line value, and the replacement where
/// its first and its last line stood.
#[track_caller]
fn assert_no_line_of_the_value(read: &str) {
    for line in LINES_CANARY.split('\n') {
        assert!(
            !read.contains(line),
            "what the monitor keeps holds a line of the slot's value: {read}"
        );
    }
    assert!(
        read.contains("head:[REDACTED]") && read.contains("[REDACTED]:tail"),
        "the value's first and last line are replaced where they stood: {read}"
    );
}

/// Under the `lines` protocol every line of a monitor's standard output is a
/// stored notification. A slot's value that holds line ends is on several
/// lines, and none of those notifications holds a line of it.
#[cfg(unix)]
#[tokio::test]
async fn a_lines_monitor_keeps_no_line_of_a_slots_value_that_holds_line_ends() {
    let jobs = Jobs::new();
    let read = monitor_read(
        &jobs,
        LINES_CANARY,
        "printf 'head:%s:tail\\n' \"$ROW_SLOT\"; printf 'after\\n'",
        super::MonitorOutputProtocol::Lines,
        "lines-row",
    )
    .await;
    assert_no_line_of_the_value(&read);
    assert!(
        read.contains("after"),
        "the monitor's later line is kept: {read}"
    );
}

/// Under the framed protocol a line that is no frame is kept as diagnostic
/// output, and the kept lines are the monitor's stored output. A slot's
/// value that holds line ends is on several such lines, and the stored
/// output holds no line of it.
#[cfg(unix)]
#[tokio::test]
async fn a_framed_monitor_keeps_no_line_of_a_slots_value_that_holds_line_ends() {
    let jobs = Jobs::new();
    let read = monitor_read(
        &jobs,
        LINES_CANARY,
        "printf 'head:%s:tail\\n' \"$ROW_SLOT\"; printf '%s\\n' '{\"type\":\"complete\"}'",
        super::MonitorOutputProtocol::FramedJsonl,
        "framed-lines-row",
    )
    .await;
    assert_no_line_of_the_value(&read);
}

/// A frame's text is stored as it reads after decoding. A slot's value that
/// a frame carries in JSON's escaped form is replaced in every decoded text
/// that is stored (a notification's key, title and message, a checkpoint, a
/// progress message) and in what a refused frame's error says of it.
#[cfg(unix)]
#[tokio::test]
async fn a_framed_monitor_keeps_no_slots_value_that_a_frame_carried_escaped() {
    let jobs = Jobs::new();
    // The script writes the value as JSON writes it, with a backslash before
    // its quote: no raw line holds the value's own text, and neither does
    // the command.
    let command = concat!(
        r#"v=$ROW_SLOT; e="${v%%\"*}\\\"${v#*\"}"; "#,
        r#"printf '{"type":"notify","key":"k-%s","title":"t %s","message":"m %s end"}\n' "$e" "$e" "$e"; "#,
        r#"printf '{"type":"checkpoint","value":"c-%s"}\n' "$e"; "#,
        r#"printf '{"type":"progress","cursor":1,"message":"p %s end"}\n' "$e"; "#,
        r#"printf '{"type":"progress","cursor":"%s","message":"x"}\n' "$e"; "#,
        r#"printf '%s\n' '{"type":"complete"}'"#,
    );
    let read = monitor_read(
        &jobs,
        QUOTED_CANARY,
        command,
        super::MonitorOutputProtocol::FramedJsonl,
        "framed-escaped-row",
    )
    .await;
    for part in QUOTED_CANARY.split(['\'', '"']) {
        assert!(
            !read.contains(part),
            "what the monitor keeps holds a part of the slot's value: {read}"
        );
    }
    assert!(
        read.contains("m [REDACTED] end"),
        "the notification's decoded message holds the replacement: {read}"
    );
}

/// A monitor that completes by its frame is ended there, while its script
/// may still be writing. The first characters of a slot's value at the end
/// of the error output it keeps are replaced, as at any cut.
#[cfg(unix)]
#[tokio::test]
async fn a_completed_monitors_kept_stderr_shows_no_first_part_of_a_slots_value_at_its_end() {
    let jobs = Jobs::new();
    // The value less its last eight characters on stderr, the frame that
    // completes the monitor, then a wait that only the monitor's end ends.
    let read = monitor_read(
        &jobs,
        CUT_CANARY,
        "printf 'err:%s' \"${ROW_SLOT%????????}\" >&2; \
         printf '%s\\n' '{\"type\":\"complete\"}'; /bin/sleep 30",
        super::MonitorOutputProtocol::FramedJsonl,
        "complete-stderr-row",
    )
    .await;
    assert!(
        read.contains("err:[REDACTED]"),
        "the kept stderr ends with the replacement: {read}"
    );
    assert_eq!(
        part_shown(CUT_CANARY, &read),
        None,
        "the completed monitor's kept stderr shows a part of the slot's value: {read}"
    );
}

/// A monitor whose script ended while a process it started still held the
/// error stream: the monitor ended with its script, the launch ended that
/// process, and the error output the monitor keeps shows no first characters
/// of a slot's value at its end.
#[cfg(unix)]
#[tokio::test]
async fn a_monitor_whose_started_process_the_launch_ended_keeps_no_first_part_of_a_slots_value() {
    let jobs = Jobs::new();
    // The wait keeps the error stream only: the monitor's standard output
    // closes with the script, which is what ends the monitor.
    let read = monitor_read(
        &jobs,
        CUT_CANARY,
        &command_that_leaves_a_process(false, ">/dev/null"),
        super::MonitorOutputProtocol::Lines,
        "left-process-stderr-row",
    )
    .await;
    assert!(
        read.contains("err:[REDACTED]"),
        "the kept stderr ends with the replacement: {read}"
    );
    assert_eq!(
        part_shown(CUT_CANARY, &read),
        None,
        "what the monitor keeps shows a part of the slot's value: {read}"
    );
}

/// A detached command, or its standard-input text, that holds a slot's value
/// is refused before the job is stored; so is a job whose slot has no value.
#[cfg(unix)]
#[tokio::test]
async fn a_detached_job_is_refused_before_it_is_stored() {
    let jobs = Jobs::new();
    let (shell, _status) = jobs.tools(declaring(
        sh_config(&jobs.work),
        &["ROW_SLOT"],
        Some(HeldValues::holding(&[("ROW_SLOT", CANARY)])),
    ));
    for arguments in [
        json!({"command": format!("printf '%s' '{CANARY}'"), "background": true}),
        json!({"command": "sh -s", "stdin": format!("printf '%s' '{CANARY}'\n"), "background": true}),
    ] {
        let refused = shell
            .call(arguments)
            .await
            .expect_err("the text holds the slot's value");
        assert!(
            !refused.to_string().contains(CANARY),
            "the refusal repeats the slot's value"
        );
    }

    // A value that ends with a line end is also refused in the form a
    // command would hold it, without that end.
    let with_line_end = format!("{CANARY}\n");
    let (line_ended, _status) = jobs.tools(declaring(
        sh_config(&jobs.work),
        &["ROW_SLOT"],
        Some(HeldValues::holding(&[("ROW_SLOT", &with_line_end)])),
    ));
    let refused = line_ended
        .call(json!({"command": format!("printf '%s' '{CANARY}'"), "background": true}))
        .await
        .expect_err("the text holds the slot's value without its line end");
    assert!(
        !refused.to_string().contains(CANARY),
        "the refusal repeats the slot's value"
    );

    let (unserved, _status) = jobs.tools(declaring(
        sh_config(&jobs.work),
        &["ROW_SLOT"],
        Some(HeldValues::holding(&[])),
    ));
    let refused = unserved
        .call(json!({"command": "printf ran > ran", "background": true}))
        .await
        .expect_err("no value is stored for the slot");
    match refused {
        BuiltinToolError::EntryRefused(refused) => match *refused {
            meerkat_core::ToolError::ExecutionFailedWithData { data, .. } => assert_eq!(
                data,
                json!({
                    "kind": "shell_secret_slot_refused",
                    "refusal": "not_stored",
                    "slot": "ROW_SLOT",
                })
            ),
            other => panic!("the refusal carries typed data, got {other:?}"),
        },
        other => panic!("the job is refused before its effect, got {other:?}"),
    }

    assert_eq!(jobs.stored_jobs().await, 0, "a refused job was stored");
    assert!(!jobs.work.join("ran").exists(), "a refused job ran");
}
