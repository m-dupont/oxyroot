//! Read-back tests for STL containers (`std::string`, `std::vector`,
//! `std::set`, `std::map` branches of a ROOT file written by the
//! scikit-hep test-data `stl_containers.C` macro).
//!
//! # Module layout
//!
//! The suite is split into focused modules under `oxyroot/tests/stl_containers/`
//! (the `.root` data file lives alongside as `stl_containers/stl_containers.root`):
//!
//! * `strings` — the `string` / `tstring` scalar branches;
//! * `vectors` — `vector<T>`, nested `vector<vector<T>>` and `vector<set<T>>`;
//! * `sets` — the `set<T>` branches;
//! * `maps_int_keys` — `map<int32_t, ...>` branches;
//! * `maps_string_keys` — `map<string, ...>` branches.

mod stl_containers {
    #[cfg(test)]
    mod maps_int_keys;
    #[cfg(test)]
    mod maps_string_keys;
    #[cfg(test)]
    mod sets;
    #[cfg(test)]
    mod strings;
    #[cfg(test)]
    mod vectors;
}
