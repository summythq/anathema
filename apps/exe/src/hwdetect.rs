use std::arch::x86_64::__cpuid;

#[derive(Default, Clone, Debug)]
pub struct Profile {
    pub cpu_name: String,
    pub cpu_vendor: String,
    pub cpu_codename: String,
    pub cpu_generation: u32,
    pub cpu_family: u32,
    pub cpu_model: u32,
    pub cpu_stepping: u32,
    pub core_count: u32,
    pub thread_count: u32,
    pub ram_bytes: u64,

    pub has_x2apic: bool,
    pub has_htt: bool,
    pub has_hypervisor: bool,

    pub oc_platform: String,

    pub gpus: Vec<PciDev>,
    pub nvme: Vec<PciDev>,
    pub audio: Vec<PciDev>,
    pub net: Vec<PciDev>,

    pub board_vendor: String,
    pub board_name: String,
    pub virtual_machine: String,
}

#[derive(Default, Clone, Debug)]
pub struct PciDev {
    pub vendor_id: u16,
    pub device_id: u16,
    pub class: u32,
    pub name: String,
    pub vendor: String,
}

impl Profile {
    pub fn is_amd(&self) -> bool {
        self.cpu_vendor == "amd"
    }
    pub fn is_intel(&self) -> bool {
        self.cpu_vendor == "intel"
    }
    pub fn dgpu(&self) -> Option<&PciDev> {
        self.gpus.iter().find(|g| g.vendor == "nvidia" || g.vendor == "amd")
    }
    pub fn has_nvidia(&self) -> bool {
        self.gpus.iter().any(|g| g.vendor == "nvidia")
    }
}

fn cpuid(leaf: u32) -> (u32, u32, u32, u32) {
    unsafe {
        let r = __cpuid(leaf);
        (r.eax, r.ebx, r.ecx, r.edx)
    }
}

fn vendor_string() -> String {
    let (_, ebx, ecx, edx) = cpuid(0);
    let mut b = Vec::with_capacity(12);
    b.extend_from_slice(&ebx.to_le_bytes());
    b.extend_from_slice(&edx.to_le_bytes());
    b.extend_from_slice(&ecx.to_le_bytes());
    String::from_utf8_lossy(&b).trim().to_string()
}

fn brand_string() -> String {
    let max = cpuid(0x8000_0000).0;
    if max < 0x8000_0004 {
        return String::new();
    }
    let mut b = Vec::with_capacity(48);
    for leaf in 0x8000_0002u32..=0x8000_0004 {
        let (a, bx, c, d) = cpuid(leaf);
        for w in [a, bx, c, d] {
            b.extend_from_slice(&w.to_le_bytes());
        }
    }
    String::from_utf8_lossy(&b)
        .trim_end_matches(char::from(0))
        .trim()
        .to_string()
}

fn family_model_stepping() -> (u32, u32, u32) {
    let (eax, _, _, _) = cpuid(1);
    let base_family = (eax >> 8) & 0xf;
    let base_model = (eax >> 4) & 0xf;
    let stepping = eax & 0xf;
    let ext_model = (eax >> 16) & 0xf;
    let ext_family = (eax >> 20) & 0xff;
    let family = if base_family == 0xf {
        base_family + ext_family
    } else {
        base_family
    };
    let model = if base_family == 0x6 || base_family == 0xf {
        (ext_model << 4) + base_model
    } else {
        base_model
    };
    (family, model, stepping)
}

fn feature_bits() -> (bool, bool, bool) {
    let (_, _, ecx, edx) = cpuid(1);
    let htt = (edx & (1 << 28)) != 0;
    let hypervisor = (ecx & (1 << 31)) != 0;
    let x2apic = (ecx & (1 << 21)) != 0;
    (x2apic, htt, hypervisor)
}

fn physical_cores() -> u32 {
    let vendor = vendor_string();
    if vendor.contains("Intel") {
        let max = cpuid(0).0;
        if max >= 0xb {
            let (_, ebx1, _, _) = cpuid(0xb);
            let threads_per_core = ebx1 & 0xffff;
            if threads_per_core > 0 {
                let logical = logical_cores();
                return (logical / threads_per_core).max(1);
            }
        }
    } else if vendor.contains("AMD") {
        let max = cpuid(0x8000_0000).0;
        let logical = logical_cores();
        if max >= 0x8000_001e {
            let (_, ebx, _, _) = cpuid(0x8000_001e);
            let threads_per_core = ((ebx >> 8) & 0xff) + 1;
            if threads_per_core > 0 {
                return (logical / threads_per_core).max(1);
            }
        }
        if max >= 0x8000_0008 {
            let (_, _, ecx, _) = cpuid(0x8000_0008);
            return ((ecx & 0xff) + 1).min(logical);
        }
        return logical;
    }
    logical_cores()
}

fn logical_cores() -> u32 {
    std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1)
}

fn parse_intel(name: &str) -> (u32, String) {
    let low = name.to_lowercase();
    let codenames = intel_codenames();
    if low.contains("xeon") {
        return (0, String::new());
    }
    let bytes = name.as_bytes();
    let mut digits: Vec<(usize, String)> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            digits.push((start, name[start..i].to_string()));
        } else {
            i += 1;
        }
    }
    let marker = low.find("i3-").or_else(|| low.find("i5-")).or_else(|| low.find("i7-")).or_else(|| low.find("i9-"));
    if let Some(mpos) = marker {
        if let Some((_, num)) = digits.iter().find(|(pos, _)| *pos > mpos) {
            if num.len() == 3 {
                return (1, codenames.get(&1).cloned().unwrap_or_default());
            }
            if num.len() >= 4 {
                let gen: u32 = if num.len() == 5 || num.starts_with('1') {
                    num[..2].parse().unwrap_or(0)
                } else {
                    num[..1].parse().unwrap_or(0)
                };
                if (2..=15).contains(&gen) {
                    let mut cn = codenames.get(&gen).cloned().unwrap_or_else(|| "Unknown".into());
                    if gen == 10 {
                        cn = if num.len() == 4 { "Ice Lake" } else { "Comet Lake" }.into();
                    } else if gen == 11 {
                        cn = if num.len() == 4 { "Tiger Lake" } else { "Rocket Lake" }.into();
                    }
                    return (gen, cn);
                }
            }
        }
    }
    (0, String::new())
}

fn parse_amd(name: &str) -> (u32, String) {
    let low = name.to_lowercase();
    if low.contains("ryzen ai") {
        return (12, "Zen 5".into());
    }
    if !(low.contains("ryzen") || low.contains("threadripper")) {
        return (8, "AMD (unknown)".into());
    }
    let compact: String = low.chars().filter(|c| !c.is_whitespace()).collect();
    let model = first_four_digit(&low);
    let model = match model {
        Some(m) => m,
        None => return (8, "Zen (Ryzen)".into()),
    };
    let sfx = suffix_after(&compact, model);
    let u_series = sfx.starts_with('u');
    let g_series = sfx.starts_with('g');
    let hundreds = (model / 100) % 10;
    let gen_cn = if model >= 9000 {
        (12, "Zen 5")
    } else if model >= 8000 {
        (12, "Zen 4")
    } else if model >= 7000 {
        match (model / 10) % 10 {
            2 => (10, "Zen 2"),
            3 => (11, "Zen 3"),
            _ => (12, "Zen 4"),
        }
    } else if model >= 6000 {
        (11, "Zen 3+")
    } else if model >= 5000 {
        if u_series && matches!(hundreds, 3 | 5 | 7) {
            (10, "Zen 2")
        } else {
            (11, "Zen 3")
        }
    } else if model >= 3000 {
        if g_series || u_series {
            (8, "Zen+")
        } else {
            (10, "Zen 2")
        }
    } else if model >= 2000 {
        if g_series {
            (8, "Zen")
        } else {
            (8, "Zen+")
        }
    } else {
        (8, "Zen")
    };
    (gen_cn.0, gen_cn.1.into())
}

fn first_four_digit(s: &str) -> Option<u32> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i - start == 4 {
                return s[start..i].parse().ok();
            }
        } else {
            i += 1;
        }
    }
    None
}

fn suffix_after(compact: &str, model: u32) -> String {
    let key = model.to_string();
    if let Some(pos) = compact.find(&key) {
        let after = &compact[pos + key.len()..];
        after.chars().take_while(|c| c.is_ascii_alphabetic()).collect()
    } else {
        String::new()
    }
}

fn intel_codenames() -> std::collections::HashMap<u32, String> {
    [
        (15, "Arrow Lake"),
        (14, "Raptor Lake"),
        (13, "Raptor Lake"),
        (12, "Alder Lake"),
        (11, "Tiger Lake"),
        (10, "Ice Lake"),
        (9, "Coffee Lake"),
        (8, "Coffee Lake"),
        (7, "Kaby Lake"),
        (6, "Skylake"),
        (5, "Broadwell"),
        (4, "Haswell"),
        (3, "Ivy Bridge"),
        (2, "Sandy Bridge"),
        (1, "Nehalem/Westmere"),
    ]
    .iter()
    .map(|(k, v)| (*k, v.to_string()))
    .collect()
}

pub fn scan() -> Profile {
    let mut p = Profile::default();
    let vendor = vendor_string();
    p.cpu_vendor = if vendor.contains("Intel") {
        "intel".into()
    } else if vendor.contains("AMD") {
        "amd".into()
    } else {
        vendor.to_lowercase()
    };
    p.cpu_name = brand_string();
    let (fam, model, step) = family_model_stepping();
    p.cpu_family = fam;
    p.cpu_model = model;
    p.cpu_stepping = step;
    let (x2apic, htt, hyp) = feature_bits();
    p.has_x2apic = x2apic;
    p.has_htt = htt;
    p.has_hypervisor = hyp;
    p.thread_count = logical_cores();
    p.core_count = physical_cores().min(p.thread_count).max(1);
    p.ram_bytes = crate::platform::total_ram();

    if p.is_intel() {
        let (gen, cn) = parse_intel(&p.cpu_name);
        p.cpu_generation = gen;
        p.cpu_codename = cn;
        p.oc_platform = intel_codenames().get(&gen).cloned().unwrap_or_else(|| "Unknown".into());
    } else if p.is_amd() {
        let (gen, cn) = parse_amd(&p.cpu_name);
        p.cpu_generation = gen;
        p.cpu_codename = cn;
        p.oc_platform = "Ryzen".into();
    }

    if p.has_hypervisor {
        p.virtual_machine = "hypervisor".into();
    }

    let pci = crate::platform::enumerate_pci();
    for d in pci {
        match d.class >> 16 {
            0x03 => p.gpus.push(classify_gpu(d)),
            0x01 if (d.class >> 8) & 0xff == 0x08 => p.nvme.push(d),
            0x04 => p.audio.push(d),
            0x02 => p.net.push(d),
            _ => {}
        }
    }

    let (bv, bn) = crate::platform::board_info();
    p.board_vendor = bv;
    p.board_name = bn;

    p
}

fn classify_gpu(mut d: PciDev) -> PciDev {
    d.vendor = match d.vendor_id {
        0x10de => "nvidia",
        0x1002 | 0x1022 => "amd",
        0x8086 => "intel",
        _ => "other",
    }
    .into();
    d
}
