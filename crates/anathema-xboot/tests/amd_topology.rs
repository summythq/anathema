use anathema_xboot::patches::{amd_topology, amd_topology_patches, AmdTopology};

fn t(cores: u32, threads: u32, llc_threads: u32) -> AmdTopology {
    AmdTopology { cores, threads, llc_threads }
}

#[test]
fn counts_from_cpuid_values() {
    // arguments: threads per package, threads per core, threads sharing the last level cache
    assert_eq!(amd_topology(12, 2, 12), t(6, 12, 12)); // ryzen 5600x
    assert_eq!(amd_topology(24, 2, 12), t(12, 24, 12)); // 5900x: two ccds
    assert_eq!(amd_topology(32, 2, 16), t(16, 32, 16)); // 7950x
    assert_eq!(amd_topology(8, 1, 8), t(8, 8, 8)); // smt off
    assert_eq!(amd_topology(16, 2, 32), t(8, 16, 16)); // cache id space larger than the package
}

#[test]
fn inconsistent_values_never_give_a_zero_divisor() {
    // a sharing count that does not divide the threads falls back to one cache for the whole package
    assert_eq!(amd_topology(12, 2, 16), t(6, 12, 12));
    assert_eq!(amd_topology(12, 2, 5), t(6, 12, 12));
    assert_eq!(amd_topology(24, 2, 3), t(12, 24, 24)); // would split a core
    assert_eq!(amd_topology(7, 2, 7), t(7, 7, 7)); // odd thread count: treat as one thread per core
    assert_eq!(amd_topology(0, 0, 0), t(1, 1, 1));
}

#[test]
fn patches_carry_the_counts() {
    let p = amd_topology_patches(&t(6, 12, 12));
    assert!(p.iter().all(|x| x.expect.len() == x.replace.len()));
    // MSR_CORE_THREAD_COUNT value: cores in the high half, threads in the low half
    assert_eq!(p.iter().filter(|x| x.replace.starts_with(&[0xb8, 12, 0, 6, 0, 0x85, 0xc0])).count(), 2);
    assert!(p.iter().any(|x| x.replace == [0xba, 6, 0, 0, 0])); // cores per package
    assert_eq!(p.iter().filter(|x| x.replace == [0xb9, 12, 0, 0, 0, 0x90]).count(), 2); // cache sharing
    assert!(p.iter().any(|x| x.replace == [0xb8, 12, 0, 0, 0, 0x66, 0x90])); // logical per package
}

#[test]
fn flat_topology_is_one_core_one_thread() {
    let p = amd_topology_patches(&AmdTopology::FLAT);
    assert_eq!(p.iter().filter(|x| x.replace.starts_with(&[0xb8, 1, 0, 1, 0])).count(), 2);
}
