//! Refresh the actor's independently owned watch value.
use super::MobMachineState;
use std::collections::{BTreeMap, BTreeSet};

/// Reuse old entries only if every one survives unchanged in the
/// sorted new collection. Otherwise copy the entire field as before.
/// Check before writing so a replacement or removal can never be missed.
fn additions<T, U>(
    old: impl ExactSizeIterator<Item = T>,
    new: impl ExactSizeIterator<Item = U>,
    same: impl Fn(&T, &U) -> bool,
) -> Option<Vec<U>> {
    let extra = new.len().checked_sub(old.len())?;
    // For large batches a whole-tree clone costs less than inserting
    // each new item. Reuse is for changes to a small part of the tree.
    if extra > old.len() / 4 {
        return None;
    }
    let mut remaining = old.peekable();
    let mut added = Vec::with_capacity(extra);
    for item in new {
        if remaining.peek().is_some_and(|entry| same(entry, &item)) {
            remaining.next();
        } else if added.len() == extra {
            return None;
        } else {
            added.push(item);
        }
    }
    Some(added)
}

fn refresh_map<K: Ord + Clone, V: Eq + Clone>(old: &mut BTreeMap<K, V>, new: &BTreeMap<K, V>) {
    if let Some(added) = additions(old.iter(), new.iter(), |a, b| a == b) {
        old.extend(added.into_iter().map(|(k, v)| (k.clone(), v.clone())));
    } else {
        old.clone_from(new);
    }
}

fn refresh_set<T: Ord + Clone>(old: &mut BTreeSet<T>, new: &BTreeSet<T>) {
    if let Some(added) = additions(old.iter(), new.iter(), |a, b| a == b) {
        old.extend(added.into_iter().cloned());
    } else {
        old.clone_from(new);
    }
}

macro_rules! project {
    ([$($map:ident,)*] [$($set:ident,)*] [$($other:ident,)*]) => {
        impl MobMachineState {
            pub(crate) fn refresh_owned_projection(&mut self, source: &Self) {
                $(refresh_map(&mut self.$map, &source.$map);)*
                $(refresh_set(&mut self.$set, &source.$set);)*
                $(self.$other.clone_from(&source.$other);)*
            }
        }
    };
}

MobMachineState_projection_fields!(project);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_projection_refreshes_a_directly_replaced_watch_value() {
        use super::super::{AgentIdentity, SessionId};

        let add = |state: &mut MobMachineState, name: &str| {
            let id = AgentIdentity::from(name);
            state
                .member_profile_names
                .insert(id.clone(), "worker".into());
            state.member_seat_session_unborn.insert(id.clone());
            state
                .member_session_bindings
                .insert(id, SessionId(name.into()));
        };
        let mut state = MobMachineState::default();
        for name in ["b", "c", "d", "e"] {
            add(&mut state, name);
        }
        let (tx, rx) = tokio::sync::watch::channel(state.clone());

        // A direct writer can replace the watch between actor publications.
        let mut direct = state.clone();
        let old = SessionId("superseded".into());
        direct.owner_bridge_session_id = Some(old.clone());
        direct
            .member_session_bindings
            .insert(AgentIdentity::from("e"), old);
        direct
            .member_seat_session_unborn
            .remove(&AgentIdentity::from("e"));
        direct
            .member_seat_session_unborn
            .insert(AgentIdentity::from("f"));
        assert!(tx.send(direct).is_ok());

        // All three collections grow by one at the reuse threshold. Only
        // the profiles are pure additions. The last binding must change
        // and the unborn set loses one old key while gaining two.
        add(&mut state, "a");
        state.topology_epoch += 1;
        tx.send_modify(|published| published.refresh_owned_projection(&state));
        let expected = state.clone();
        state = MobMachineState::default();
        assert_eq!(*rx.borrow(), expected);
        tx.send_modify(|published| published.refresh_owned_projection(&state));
        assert_eq!(*rx.borrow(), state);
    }

    #[test]
    fn owned_projection_matches_all_small_maps_and_sets() {
        // For every key, absent or one of two values. Compare every pair,
        // including replacements, deletions and growth with stale entries.
        let maps = (0..3_u32.pow(5))
            .map(|mut code| {
                let mut map = BTreeMap::new();
                for key in 0..5 {
                    let value = code % 3;
                    if value != 0 {
                        map.insert(key, value);
                    }
                    code /= 3;
                }
                map
            })
            .collect::<Vec<_>>();
        for before in &maps {
            for after in &maps {
                let mut map = before.clone();
                refresh_map(&mut map, after);
                assert_eq!(&map, after);
                let mut set = before.keys().copied().collect();
                let next = after.keys().copied().collect();
                refresh_set(&mut set, &next);
                assert_eq!(set, next);
            }
        }
    }

    #[test]
    fn owned_projection_reuses_entries_and_stays_independent() {
        let mut old = (1..16)
            .step_by(2)
            .map(|key| (key, key.to_string()))
            .collect::<BTreeMap<_, _>>();
        let original = old[&3].as_ptr();
        let mut next = old.clone();
        next.insert(0, String::from("zeroth"));
        next.insert(2, String::from("second"));
        refresh_map(&mut old, &next);
        assert_eq!(old, next);
        assert_eq!(original, old[&3].as_ptr());
        next.clear();
        assert_eq!(old[&2], "second");
    }
}
