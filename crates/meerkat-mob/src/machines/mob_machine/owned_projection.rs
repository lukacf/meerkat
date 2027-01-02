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

/// A small number of members left. Update retained values only after
/// checking that every source key survives. No references outlive removal.
fn refresh_shrinking_map<K: Ord + Clone, V: Eq + Clone>(
    old: &mut BTreeMap<K, V>,
    new: &BTreeMap<K, V>,
) -> bool {
    let missing = old.len() - new.len();
    let mut removed = Vec::with_capacity(missing);
    let mut replacements = Vec::new();
    let mut source = new.iter().peekable();
    for (key, slot) in old.iter_mut() {
        if let Some((_, value)) = source.next_if(|(next, _)| *next == key) {
            if slot != value {
                replacements.push((slot, value));
            }
        } else if removed.len() < missing {
            removed.push(key.clone());
        } else {
            return false;
        }
    }
    for (slot, value) in replacements {
        slot.clone_from(value);
    }
    for key in removed {
        old.remove(&key);
    }
    true
}

fn refresh_map<K: Ord + Clone, V: Eq + Clone>(old: &mut BTreeMap<K, V>, new: &BTreeMap<K, V>) {
    if old.len() == new.len() {
        // Bindings and phases can change without changing the roster.
        // Check all keys before writing. An unchanged map allocates nothing.
        let mut replacements = Vec::new();
        for ((old_key, old_value), (key, value)) in old.iter_mut().zip(new) {
            if old_key != key {
                old.clone_from(new);
                return;
            }
            if old_value != value {
                replacements.push((old_value, value));
            }
        }
        for (slot, value) in replacements {
            slot.clone_from(value);
        }
        return;
    }
    if old.len() > new.len() {
        if old.len() - new.len() > old.len() / 32 || !refresh_shrinking_map(old, new) {
            old.clone_from(new);
        }
        return;
    }
    if let Some(added) = additions(old.iter(), new.iter(), |a, b| a == b) {
        old.extend(added.into_iter().map(|(k, v)| (k.clone(), v.clone())));
    } else {
        old.clone_from(new);
    }
}

fn refresh_set<T: Ord + Clone>(old: &mut BTreeSet<T>, new: &BTreeSet<T>) {
    // A first wake can remove one identity and session from large sets.
    // Reverse the subset check, then own the missing keys before removal.
    if old.len() > new.len()
        && old.len() - new.len() <= old.len() / 32
        && let Some(missing) = additions(new.iter(), old.iter(), |a, b| a == b)
    {
        let keys: Vec<_> = missing.into_iter().cloned().collect();
        for key in keys {
            old.remove(&key);
        }
        return;
    }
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

    #[test]
    fn owned_projection_reuses_unchanged_values_on_replacement() {
        let mut old = (0..64)
            .map(|key| (key, key.to_string()))
            .collect::<BTreeMap<_, _>>();
        let kept = old[&0].as_ptr();
        let mut next = old.clone();
        next.insert(63, "new binding".to_owned());
        refresh_map(&mut old, &next);
        assert_eq!(old, next);
        assert_eq!(old[&0].as_ptr(), kept);
        next.insert(1, "another".to_owned());
        next.insert(63, "changed again".to_owned());
        refresh_map(&mut old, &next);
        assert_eq!(old, next);
        assert_eq!(old[&0].as_ptr(), kept);
        next.clear();
        assert_eq!(old[&63], "changed again");
    }

    #[test]
    fn owned_projection_reuses_surviving_set_members_only_for_a_subset() {
        let mut published: BTreeSet<_> = (0..128).map(|i| format!("member-{i:03}")).collect();
        let kept = published
            .get("member-072")
            .expect("retained member")
            .as_ptr();
        let mut next = published.clone();
        for key in ["member-000", "member-016", "member-098", "member-127"] {
            next.remove(key);
        }
        refresh_set(&mut published, &next);
        assert_eq!(published, next);
        assert_eq!(
            published
                .get("member-072")
                .expect("retained member")
                .as_ptr(),
            kept
        );

        // A direct writer left the same count difference but a new key.
        next.remove("member-021");
        next.remove("member-122");
        next.insert("member-128".to_string());
        refresh_set(&mut published, &next);
        assert_eq!(published, next);
        next.clear();
        assert!(published.contains("member-128"));
    }

    #[test]
    fn owned_projection_refreshes_retained_members_during_removal() {
        let mut map = (0..160)
            .map(|i| (i.to_string(), format!("session-{i}")))
            .collect::<BTreeMap<_, _>>();
        let mut set = map.keys().cloned().collect::<BTreeSet<_>>();
        let binding = map["4"].as_ptr();

        let mut next = map.clone();
        for id in ["0", "13", "5", "9"] {
            next.remove(id);
        }
        let mut remaining = next.keys().cloned().collect();
        refresh_map(&mut map, &next);
        refresh_set(&mut set, &remaining);
        assert_eq!(map, next);
        assert_eq!(set, remaining);
        assert_eq!(binding, map["4"].as_ptr());

        next.remove("1");
        next.remove("2");
        next.insert("8".into(), "updated".into());
        remaining.remove("1");
        remaining.remove("2");
        remaining.insert("new".into());
        refresh_map(&mut map, &next);
        refresh_set(&mut set, &remaining);
        assert_eq!(map, next);
        assert_eq!(set, remaining);
        assert_eq!(binding, map["4"].as_ptr());
        let mut swapped = next.clone();
        swapped.remove("10");
        swapped.remove("11");
        swapped.insert("new".into(), "another".into());
        refresh_map(&mut map, &swapped);
        assert_eq!(map, swapped);
        next.clear();
        remaining.clear();
        assert_eq!(map["8"], "updated");
        assert!(set.contains("new"));
    }
}
