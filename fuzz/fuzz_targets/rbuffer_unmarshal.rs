#![no_main]

use libfuzzer_sys::fuzz_target;
use oxyroot::{RBuffer, Slice, TH1D, Unmarshaler};
use std::collections::{HashMap, HashSet};

fuzz_target!(|data: &[u8]| {
    if data.is_empty() {
        return;
    }
    let selector = data[0] % 10;
    let payload = &data[1..];
    let mut r = RBuffer::new(payload, 0);

    match selector {
        0 => {
            let _ = r.read_string();
        }
        1 => {
            let _ = r.read_object_into::<Vec<f64>>();
        }
        2 => {
            let _ = r.read_object_into::<Vec<i32>>();
        }
        3 => {
            let _ = r.read_object_into::<Vec<String>>();
        }
        4 => {
            let _ = r.read_object_into::<Vec<Vec<i32>>>();
        }
        5 => {
            let _ = r.read_object_into::<Slice<f64>>();
        }
        6 => {
            let _ = r.read_object_into::<Slice<String>>();
        }
        7 => {
            let _ = r.read_object_into::<HashMap<String, i32>>();
            let mut r2 = RBuffer::new(payload, 0);
            let _ = r2.read_object_into::<HashSet<i32>>();
        }
        8 => {
            let _ = r.read_object_into::<[f64; 4]>();
            let mut r2 = RBuffer::new(payload, 0);
            let _ = r2.read_object_into::<[[i32; 2]; 2]>();
        }
        _ => {
            let mut h = TH1D::default();
            let _ = h.unmarshal(&mut r);
        }
    }
});
