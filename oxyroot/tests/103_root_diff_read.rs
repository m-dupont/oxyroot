//! Differential read suite for ROOT-written files, with exact per-entry value checks.
//!
//! Each test uses a unique `/tmp/rust/root_diff_read/<pid>-<test_name>` directory
//! and removes it on completion. Known unsupported topologies remain ignored with
//! their original strict assertions.

mod diff_read {
    #[cfg(test)]
    mod cardinality;
    pub(crate) mod common;
    #[cfg(test)]
    mod compression;
    #[cfg(test)]
    mod hygiene;
    #[cfg(test)]
    mod topologies;
}
