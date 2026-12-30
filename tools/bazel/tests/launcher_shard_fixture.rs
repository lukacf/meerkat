//! A libtest binary of a few tests for `test_launcher_shards_test.sh`, which
//! runs it in shards under `test_launcher.sh`. Run on its own (it is a test
//! target too) every test passes.

#[cfg(test)]
mod alpha {
    #[test]
    fn a_first() {}

    #[test]
    fn b_second() {}

    #[test]
    #[ignore = "an ignored test stays ignored in its shard"]
    fn c_ignored() {}

    #[test]
    fn d_fourth() {}
}

#[cfg(test)]
mod beta {
    // One name is a prefix of the next: a shard takes its tests by exact name.
    #[test]
    fn a_first() {}

    #[test]
    fn a_first_longer_name() {}

    #[test]
    fn e_fails_when_asked() {
        assert!(
            std::env::var_os("LAUNCHER_SHARD_FIXTURE_FAIL").is_none(),
            "asked to fail"
        );
    }
}

#[cfg(test)]
mod skipped {
    // The shard test passes `--skip skipped::`, as a unit target passes the
    // modules that run as targets of their own: no shard may run this test.
    #[test]
    fn never_selected() {
        assert!(
            std::env::var_os("LAUNCHER_SHARD_FIXTURE_SKIP").is_none(),
            "a shard ran a test the target's --skip leaves out"
        );
    }
}
