//! The Kernel Debug Kits anathema-xboot's kernel files come from, pinned by size and sha256
//! (GitHub's asset digests for dortania/KdkSupportPkg releases).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kdk {
    pub build: &'static str,
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// macOS 26.7.3 (Tahoe): the platform drivers.
pub const KDK_TAHOE: Kdk = Kdk {
    build: "25G342",
    url: "https://github.com/dortania/KdkSupportPkg/releases/download/25G342/Kernel_Debug_Kit_26.7.3_build_25G342.dmg",
    size: 1_181_028_172,
    sha256: "219f27c7e039b6ab3426496e0d5852d55a31d00b3d3984d855cba04377c5dba0",
};

/// The macOS 27.3 system build: the installer and the system the userspace pieces are built for. Apple published no
/// KDK for it, so [`KDK_27`] is another build. tools/m27/r273/pipeline/builds.conf holds both for shell and Python.
pub const M27_BUILD: &str = "26C62";

/// macOS 27.3: the kernel, and corecrypto, Image4, pthread, Libm, Compression and friends. 26C60 has the same xnu
/// as [`M27_BUILD`].
pub const KDK_27: Kdk = Kdk {
    build: "26C60",
    url: "https://github.com/dortania/KdkSupportPkg/releases/download/26C60/Kernel_Debug_Kit_27.3_build_26C60.dmg",
    size: 1_258_773_035,
    sha256: "9950f78107eaab7447598456045c3c0e0478398cd1c915c07d9d61444ea78126",
};

pub const ALL: [Kdk; 2] = [KDK_TAHOE, KDK_27];

/// Where the kernel sits inside the KDK payload.
pub const KERNEL_PATH: &str = "System/Library/Kernels/kernel";
/// xnu-13432.61.2~6 RELEASE_X86_64: the kernel anathema-xboot's patch tables are written for.
pub const KERNEL_UUID: [u8; 16] = [0xA1, 0xAA, 0x6C, 0x15, 0x51, 0x37, 0x35, 0x6B, 0x87, 0x95, 0x9A, 0x13, 0x5D, 0x3E, 0x8A, 0x0A];
pub const KERNEL_SHA256: &str = "7c4084c5069889d7a343e49ccc06a91f862f18055096a90e4c30ae90f7d2f8b7";

pub fn by_build(build: &str) -> Option<&'static Kdk> {
    ALL.iter().find(|k| k.build == build)
}

/// `A1AA6C15-5137-…` form of a Mach-O UUID.
pub fn uuid_string(u: &[u8; 16]) -> String {
    let h: Vec<String> = u.iter().map(|b| format!("{b:02X}")).collect();
    format!("{}-{}-{}-{}-{}", h[..4].concat(), h[4..6].concat(), h[6..8].concat(), h[8..10].concat(), h[10..].concat())
}
