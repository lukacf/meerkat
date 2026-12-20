//! Complement the checked transition models with source checks on their
//! production callers. These are syntactic checks on the named Rust paths,
//! not an attempt to prove arbitrary host code or expand procedural macros.
use std::collections::BTreeMap;
use std::path::Path;

use syn::visit::{self, Visit};
use syn::{Expr, ExprAssign, ExprMethodCall, ImplItemFn, ItemFn, Local, Member, Pat};

struct Bridge {
    path: &'static str,
    machines: &'static [&'static str],
    // Each call to the generated mutator must project its effects here.
    consumers: &'static [(&'static str, usize)],
}

const BRIDGES: &[Bridge] = &[
    Bridge {
        path: "runtime/delivery/calls.rs",
        machines: &["AdapterCallsMachine"],
        consumers: &[("command", 1)],
    },
    Bridge {
        path: "runtime/supervisor.rs",
        machines: &["ModuleStartMachine"],
        consumers: &[("command", 1)],
    },
    Bridge {
        path: "runtime/gating/protocol.rs",
        machines: &["ApprovalChainMachine", "ApprovalNoticeMachine"],
        consumers: &[("admit", 2), ("notice_step", 1), ("change", 1)],
    },
    Bridge {
        path: "console_aggregator/state.rs",
        machines: &["ConsoleSendMachine"],
        consumers: &[("step", 1)],
    },
    Bridge {
        path: "mob_announcements/handling.rs",
        machines: &["AnnouncementHandlingMachine"],
        consumers: &[("handling_step", 1)],
    },
    Bridge {
        path: "mob_announcements/decision.rs",
        machines: &["AnnouncementBatchMachine"],
        consumers: &[("step", 1)],
    },
    Bridge {
        path: "unified_runtime/work_order_carrier.rs",
        machines: &["OrderRelayMachine"],
        consumers: &[("relay_command", 1)],
    },
    Bridge {
        path: "topology_control/transaction.rs",
        machines: &["TopologyTransactionMachine"],
        consumers: &[("apply", 1)],
    },
    Bridge {
        path: "identity_first/held_bootstrap.rs",
        machines: &["HeldSetupMachine"],
        consumers: &[("advance", 1)],
    },
    Bridge {
        path: "identity_first/runtime/lifecycle_projection.rs",
        machines: &["LifecycleAttemptMachine"],
        consumers: &[("step", 1)],
    },
    Bridge {
        path: "mob_announcements/registration/machine.rs",
        machines: &["AnnouncementRegistrationMachine"],
        consumers: &[("step", 1)],
    },
];

#[derive(Default)]
struct Scan<'a> {
    path: &'a str,
    function: String,
    // Method calls at each bridge, and the subset projected to effects.
    seen: BTreeMap<String, (usize, usize)>,
    errors: Vec<String>,
}

fn restores_book(expression: &Expr) -> bool {
    let Expr::Try(attempt) = expression else {
        return false;
    };
    let Expr::Call(call) = attempt.expr.as_ref() else {
        return false;
    };
    let Expr::Path(name) = call.func.as_ref() else {
        return false;
    };
    let mut parts = name.path.segments.iter();
    parts.next().is_some_and(|s| s.ident == "Book")
        && parts.next().is_some_and(|s| s.ident == "restore")
        && parts.next().is_none()
}

fn projects_apply(mut expression: &Expr) -> bool {
    loop {
        match expression {
            Expr::Try(fallible) => expression = &fallible.expr,
            Expr::MethodCall(call) if call.method == "ok" || call.method == "map_err" => {
                expression = &call.receiver;
            }
            Expr::MethodCall(call) => return call.method == "apply",
            _ => return false,
        }
    }
}

impl Scan<'_> {
    fn watches(&self) -> bool {
        BRIDGES.iter().any(|bridge| {
            bridge.path == self.path
                && bridge
                    .consumers
                    .iter()
                    .any(|(function, _)| *function == self.function)
        })
    }

    fn inspect(&mut self, source: &str) {
        let parsed = syn::parse_file(source).unwrap_or_else(|e| panic!("{}: {e}", self.path));
        self.visit_file(&parsed);
        for bridge in BRIDGES.iter().filter(|bridge| bridge.path == self.path) {
            for &(function, n) in bridge.consumers {
                if self.seen.get(function) != Some(&(n, n)) {
                    self.errors.push(format!(
                        "{}::{function} must consume all {n} generated result(s)",
                        self.path
                    ));
                }
            }
        }
    }
}

impl<'ast> Visit<'ast> for Scan<'_> {
    fn visit_impl_item_fn(&mut self, item: &'ast ImplItemFn) {
        let saved = std::mem::replace(&mut self.function, item.sig.ident.to_string());
        visit::visit_impl_item_fn(self, item);
        self.function = saved;
    }

    fn visit_item_fn(&mut self, item: &'ast ItemFn) {
        let saved = std::mem::replace(&mut self.function, item.sig.ident.to_string());
        visit::visit_item_fn(self, item);
        self.function = saved;
    }

    fn visit_ident(&mut self, ident: &'ast syn::Ident) {
        let token = ident.to_string();
        if let Some(name) = token
            .strip_suffix("Authority")
            .or_else(|| token.strip_suffix("Mutator"))
            && let Some(bridge) = BRIDGES
                .iter()
                .find(|b| b.path != self.path && b.machines.contains(&name))
        {
            self.errors
                .push(format!("{}: {ident} belongs in {}", self.path, bridge.path));
        }
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        if self.watches() {
            let (applied, projected) = self.seen.entry(self.function.clone()).or_default();
            *applied += usize::from(call.method == "apply");
            *projected +=
                usize::from(call.method == "into_effects" && projects_apply(&call.receiver));
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_local(&mut self, local: &'ast Local) {
        if self.watches() && matches!(local.pat, Pat::Wild(_)) {
            self.errors.push(format!(
                "{}::{} discards a result",
                self.path, self.function
            ));
        }
        visit::visit_local(self, local);
    }

    fn visit_expr_assign(&mut self, assign: &'ast ExprAssign) {
        if let Expr::Field(field) = assign.left.as_ref()
            && let Member::Named(name) = &field.member
            && name == "gates"
            && (self.path != "runtime/gating.rs"
                || self.function != "restore_gating_rows"
                || !restores_book(&assign.right))
        {
            self.errors.push(format!(
                "{}::{} directly replaces the approval book",
                self.path, self.function
            ));
        }
        if let Expr::Field(field) = assign.left.as_ref()
            && let Member::Named(name) = &field.member
            && name == "delivery_calls"
        {
            self.errors.push(format!(
                "{}::{} directly replaces the adapter call owner",
                self.path, self.function
            ));
        }
        visit::visit_expr_assign(self, assign);
    }
}

fn inspect_tree(root: &Path, dir: &Path, paths: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            inspect_tree(root, &path, paths);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            let source = std::fs::read_to_string(&path).unwrap();
            if BRIDGES.iter().any(|bridge| bridge.path == relative) {
                paths.push(relative.clone());
            } else if !source.contains(".gates")
                && !source.contains(".delivery_calls")
                && !BRIDGES
                    .iter()
                    .flat_map(|b| b.machines)
                    .any(|machine| source.contains(machine))
            {
                continue;
            }
            let mut scan = Scan {
                path: &relative,
                ..Default::default()
            };
            scan.inspect(&source);
            assert!(scan.errors.is_empty(), "{:?}", scan.errors);
        }
    }
}

#[test]
fn production_bridges_apply_the_declared_commands_and_consume_their_effects() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut seen = Vec::new();
    inspect_tree(&root, &root, &mut seen);
    for bridge in BRIDGES {
        assert!(
            seen.contains(&bridge.path.to_owned()),
            "missing {}",
            bridge.path
        );
    }
    let inventory = include_str!("../meta-machines.sha256");
    assert_eq!(
        inventory
            .lines()
            .map(|s| s.split_whitespace().next().unwrap())
            .collect::<Vec<_>>(),
        BRIDGES
            .iter()
            .flat_map(|b| b.machines.iter().copied())
            .collect::<Vec<_>>()
    );
}

#[test]
fn an_extra_writer_and_a_discarded_effect_fail_the_check() {
    let mut other = Scan {
        path: "http_console.rs",
        ..Default::default()
    };
    other.inspect(
        "fn write(){self.gates=Book::default(); let _=ApprovalChainMachineAuthority::new();}",
    );
    assert_eq!(other.errors.len(), 2);
    let mut bypass = Scan {
        path: "runtime/gating.rs",
        ..Default::default()
    };
    bypass.inspect("fn restore_gating_rows(){self.gates=Book::default();}");
    assert_eq!(bypass.errors.len(), 1);
    let good = r"
        fn admit() {let x=m.apply(a).ok()?.into_effects();let y=m.apply(b).ok()?.into_effects();}
        fn notice_step(){let x=m.apply(c).ok()?.into_effects();}
        fn change(){let x=m.apply(d).ok()?.into_effects();}
    ";
    let check = |src: &str| {
        let mut scan = Scan {
            path: "runtime/gating/protocol.rs",
            ..Default::default()
        };
        scan.inspect(src);
        scan.errors
    };
    assert!(check(good).is_empty());
    assert!(!check(&good.replace("let x=m.apply(d)", "let _=m.apply(d)")).is_empty());
    assert!(
        !check(&good.replace("m.apply(b).ok()?.into_effects()", "m.apply(b).ok()?")).is_empty()
    );
}

#[test]
fn an_extra_adapter_writer_and_a_discarded_effect_fail_the_check() {
    let mut other = Scan {
        path: "http_console.rs",
        ..Default::default()
    };
    other.inspect(
        "fn write(){self.delivery_calls=Calls::default(); let _=AdapterCallsMachineAuthority::new();}",
    );
    assert_eq!(other.errors.len(), 2);
    let good = "fn command() {let x=m.apply(a).ok()?.into_effects();}";
    let check = |src: &str| {
        let mut scan = Scan {
            path: "runtime/delivery/calls.rs",
            ..Default::default()
        };
        scan.inspect(src);
        scan.errors
    };
    assert!(check(good).is_empty());
    assert!(!check(&good.replace("let x=m.apply(a)", "let _=m.apply(a)")).is_empty());
    assert!(
        !check(&good.replace("m.apply(a).ok()?.into_effects()", "m.apply(a).ok()?")).is_empty()
    );
}
