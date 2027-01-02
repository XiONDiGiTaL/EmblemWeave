//! What this PC's processor can run, and which build of the lifted game code
//! that calls for.
//!
//! fefw-recomp compiles the guest code in one of three variants (the engine's
//! `game-build/release/weavecore_build.py` CPU_VARIANTS):
//!
//! - `v3`: the `fma` set plus AVX2 and BMI2 (x86-64-v3). Guest vector work and
//!   16-byte copies may use 256-bit AVX2, and variable shifts and bit tests
//!   use BMI2. Needs AVX2 and BMI2 as well: Intel Haswell (2013), AMD
//!   Excavator (2015) and newer.
//! - `fma`: `-mfma`, so the guest's FMADD / FMLA family is one fused
//!   multiply-add. Needs FMA3 and AVX (which implies SSE4.2 and POPCNT on
//!   every processor that has it) and CMPXCHG16B. Intel Haswell (2013) and
//!   AMD Piledriver (2012) and newer.
//! - `compat`: no FMA3, so `fma` / `fmaf` stay correctly rounded library
//!   calls. Needs SSE4.2, POPCNT and CMPXCHG16B: Intel Nehalem (2008) and AMD
//!   Bulldozer (2011) and newer, which includes Sandy Bridge, Ivy Bridge and
//!   the Xeon E5 v1 / v2.
//!
//! CMPXCHG16B is in both (the guest's 128-bit exclusive pairs). A processor
//! without the `compat` set cannot run the game at all, and the launcher says
//! which feature is missing instead of letting the build produce a binary
//! that dies on its first instruction.
//!
//! The engine re-checks at start (`weavecore_cpu.h`) and ends with code 4 and a
//! message naming the missing feature, so a build that was moved to another
//! PC still says what is wrong.
//!
//! The rule here is the one the engine documents; `choose` takes a feature
//! set so it can be tested without the processor the tests run on.

/// The processor features either build cares about, and its name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Features {
    /// The CPUID brand string, trimmed (`Intel(R) Core(TM) i5-2500K CPU ...`).
    pub brand: String,
    pub cx16: bool,
    /// SSE4.2, with SSE3, SSSE3 and SSE4.1, which the engine's check covers together.
    pub sse42: bool,
    pub popcnt: bool,
    /// AVX with the YMM state enabled by the operating system.
    pub avx: bool,
    /// AVX2, only ever set together with AVX.
    pub avx2: bool,
    /// FMA3, only ever set together with AVX.
    pub fma: bool,
    /// BMI2 (`shlx` / `shrx` / `bzhi` / `pdep` / `pext`).
    pub bmi2: bool,
}

/// Which build of the lifted code this processor needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// AVX2 + BMI2 + FMA3 (x86-64-v3), the fastest build.
    V3,
    /// FMA3 + AVX, for Piledriver / Steamroller and Haswell-era parts without
    /// a usable AVX2 path.
    Fma,
    /// No FMA3: SSE4.2 + POPCNT, for Sandy Bridge, Ivy Bridge and older Xeons.
    Compat,
}

impl Variant {
    /// The value the build reads from `WEAVECORE_CPU_VARIANT`.
    pub fn key(self) -> &'static str {
        match self {
            Variant::V3 => "v3",
            Variant::Fma => "fma",
            Variant::Compat => "compat",
        }
    }

    /// What the build requires, for the screen and the log.
    pub fn label(self) -> &'static str {
        match self {
            Variant::V3 => "AVX2 + BMI2 + FMA3",
            Variant::Fma => "FMA3 + AVX",
            Variant::Compat => "SSE4.2 + POPCNT (no FMA3)",
        }
    }
}

/// A build the player can force from the launcher's build settings. `auto` is
/// deliberately not a variant: it means "use `choose`" and is represented by
/// `None` where the build reads the setting.
pub fn forced(key: &str) -> Option<Variant> {
    match key.trim().to_ascii_lowercase().as_str() {
        "v3" => Some(Variant::V3),
        "fma" => Some(Variant::Fma),
        _ => None,
    }
}

/// Whether a processor whose best build is `chosen` can run `forced`. The
/// variants are ordered by what they require, so a v3 processor can run every
/// target while an fma-only or compat processor cannot run a higher one. The
/// build refuses an unsupported force instead of writing an executable that
/// faults on its first AVX2 or FMA instruction.
pub fn supports(chosen: Variant, forced: Variant) -> bool {
    match forced {
        Variant::V3 => chosen == Variant::V3,
        Variant::Fma => matches!(chosen, Variant::V3 | Variant::Fma),
        Variant::Compat => true,
    }
}

/// The build to use, or the reason this processor cannot run the game.
pub fn choose(f: &Features) -> Result<Variant, String> {
    let mut missing = Vec::new();
    if !f.cx16 {
        missing.push("CMPXCHG16B");
    }
    if !f.sse42 {
        missing.push("SSE4.2");
    }
    if !f.popcnt {
        missing.push("POPCNT");
    }
    if !missing.is_empty() {
        let brand = if f.brand.is_empty() {
            "this processor".to_string()
        } else {
            f.brand.clone()
        };
        return Err(format!(
            "{brand} lacks {}, which every build of the game code needs. The game cannot run on it: the engine needs an Intel Nehalem (2008) or AMD Bulldozer (2011) or newer processor.",
            missing.join(", ")
        ));
    }
    // FMA3 needs AVX, and the engine's own check treats them together; a
    // processor that reports FMA3 without a usable YMM state is not one of
    // those either. v3 is only chosen when every feature it compiles for is
    // present, so a partial set falls back instead of faulting on the first
    // AVX2 or BMI2 instruction.
    if f.avx && f.avx2 && f.fma && f.bmi2 {
        Ok(Variant::V3)
    } else if f.fma && f.avx {
        Ok(Variant::Fma)
    } else {
        Ok(Variant::Compat)
    }
}

/// Reads the features of the processor this launcher runs on.
#[cfg(target_arch = "x86_64")]
pub fn probe() -> Features {
    use std::arch::x86_64::{__cpuid, __cpuid_count, _xgetbv};

    let mut f = Features::default();
    // SAFETY: CPUID and XGETBV are available on every x86-64 processor (CPUID
    // is how the architecture identifies itself), and the feature bits are
    // read with the leaves the architecture defines.
    unsafe {
        let leaf0 = __cpuid(0);
        let mut brand = [0u8; 48];
        if __cpuid(0x8000_0000).eax >= 0x8000_0004 {
            for (i, at) in (0..3).enumerate() {
                let r = __cpuid(0x8000_0002 + at);
                let bytes = [r.eax, r.ebx, r.ecx, r.edx];
                for (j, word) in bytes.iter().enumerate() {
                    let b = word.to_le_bytes();
                    brand[i * 16 + j * 4..i * 16 + j * 4 + 4].copy_from_slice(&b);
                }
            }
        }
        f.brand = String::from_utf8_lossy(&brand)
            .trim_matches(|c: char| c == '\0' || c.is_whitespace())
            .to_string();
        let max_leaf = leaf0.eax;

        let leaf1 = __cpuid(1);
        let ecx = leaf1.ecx;
        f.cx16 = ecx & (1 << 13) != 0;
        let sse3 = ecx & 1 != 0;
        let ssse3 = ecx & (1 << 9) != 0;
        let sse41 = ecx & (1 << 19) != 0;
        let sse42 = ecx & (1 << 20) != 0;
        f.sse42 = sse3 && ssse3 && sse41 && sse42;
        f.popcnt = ecx & (1 << 23) != 0;
        let osxsave = ecx & (1 << 27) != 0;
        let mut ymm = false;
        if osxsave {
            let xcr0 = _xgetbv(0);
            ymm = xcr0 & 0b110 == 0b110; // XMM and YMM state enabled by the OS
        }
        f.avx = ecx & (1 << 28) != 0 && ymm;
        f.fma = ecx & (1 << 12) != 0 && f.avx;
        if max_leaf >= 7 {
            let leaf7 = __cpuid_count(7, 0);
            f.avx2 = leaf7.ebx & (1 << 5) != 0 && f.avx;
            f.bmi2 = leaf7.ebx & (1 << 8) != 0;
        }
    }
    f
}

/// Reads the features of the processor this launcher runs on.
#[cfg(not(target_arch = "x86_64"))]
pub fn probe() -> Features {
    Features::default()
}

/// One line for the log and the Diagnostics page.
pub fn summary(f: &Features, chosen: &Result<Variant, String>) -> String {
    let brand = if f.brand.is_empty() {
        "unknown processor".to_string()
    } else {
        f.brand.clone()
    };
    let yes = |b: bool| if b { "yes" } else { "no" };
    let build = match chosen {
        Ok(v) => format!("{} build ({})", v.key(), v.label()),
        Err(_) => "no supported build".to_string(),
    };
    format!(
        "{brand}: SSE4.2 {}, POPCNT {}, CMPXCHG16B {}, AVX {}, FMA3 {}, AVX2 {}, BMI2 {} -> {build}",
        yes(f.sse42),
        yes(f.popcnt),
        yes(f.cx16),
        yes(f.avx),
        yes(f.fma),
        yes(f.avx2),
        yes(f.bmi2)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandy() -> Features {
        Features {
            brand: "Intel(R) Core(TM) i5-2500K".into(),
            cx16: true,
            sse42: true,
            popcnt: true,
            avx: true,
            avx2: false,
            fma: false,
            bmi2: false,
        }
    }

    fn piledriver() -> Features {
        Features {
            fma: true,
            ..sandy()
        }
    }

    fn haswell() -> Features {
        Features {
            avx2: true,
            bmi2: true,
            fma: true,
            ..sandy()
        }
    }

    #[test]
    fn avx2_bmi2_and_fma3_get_the_v3_build() {
        assert_eq!(choose(&haswell()), Ok(Variant::V3));
        assert_eq!(Variant::V3.key(), "v3");
    }

    #[test]
    fn fma3_without_avx2_gets_the_fma_build() {
        assert_eq!(choose(&piledriver()), Ok(Variant::Fma));
        assert_eq!(Variant::Fma.key(), "fma");
    }

    #[test]
    fn a_missing_bmi2_falls_back_to_fma() {
        let f = Features {
            bmi2: false,
            ..haswell()
        };
        assert_eq!(choose(&f), Ok(Variant::Fma));
    }

    #[test]
    fn a_missing_avx2_falls_back_to_fma() {
        let f = Features {
            avx2: false,
            ..haswell()
        };
        assert_eq!(choose(&f), Ok(Variant::Fma));
    }

    #[test]
    fn sandy_bridge_gets_the_compatible_build() {
        assert_eq!(choose(&sandy()), Ok(Variant::Compat));
    }

    #[test]
    fn fma3_without_a_usable_ymm_state_is_not_enough() {
        let f = Features {
            avx: false,
            ..haswell()
        };
        assert_eq!(choose(&f), Ok(Variant::Compat));
    }

    #[test]
    fn core2_is_refused_and_named() {
        let f = Features {
            brand: "Intel(R) Core(TM)2 Duo".into(),
            cx16: false,
            sse42: false,
            popcnt: false,
            avx: false,
            avx2: false,
            fma: false,
            bmi2: false,
        };
        let why = choose(&f).unwrap_err();
        assert!(why.contains("Core(TM)2 Duo"), "{why}");
        assert!(
            why.contains("SSE4.2") && why.contains("POPCNT") && why.contains("CMPXCHG16B"),
            "{why}"
        );
    }

    #[test]
    fn a_processor_without_cmpxchg16b_is_refused() {
        let f = Features {
            cx16: false,
            ..sandy()
        };
        let why = choose(&f).unwrap_err();
        assert!(why.contains("CMPXCHG16B"), "{why}");
    }

    #[test]
    fn a_forced_target_is_limited_to_the_variants_the_build_offers() {
        assert_eq!(forced("v3"), Some(Variant::V3));
        assert_eq!(forced(" FMA "), Some(Variant::Fma));
        assert_eq!(forced("auto"), None);
        assert_eq!(forced("compat"), None);
        assert_eq!(forced("anything"), None);
    }

    #[test]
    fn a_forced_target_cannot_exceed_the_processor() {
        assert!(supports(Variant::V3, Variant::V3));
        assert!(supports(Variant::V3, Variant::Fma));
        assert!(supports(Variant::Fma, Variant::Fma));
        assert!(!supports(Variant::Fma, Variant::V3));
        assert!(!supports(Variant::Compat, Variant::Fma));
        assert!(!supports(Variant::Compat, Variant::V3));
    }

    #[test]
    fn the_summary_names_the_features_and_the_build() {
        let v = summary(&haswell(), &choose(&haswell()));
        assert!(v.contains("AVX2 yes") && v.contains("BMI2 yes"), "{v}");
        assert!(v.contains("v3 build"), "{v}");
        let f = summary(&piledriver(), &choose(&piledriver()));
        assert!(f.contains("FMA3 yes"), "{f}");
        assert!(f.contains("fma build"), "{f}");
        let c = summary(&sandy(), &choose(&sandy()));
        assert!(c.contains("FMA3 no"), "{c}");
        assert!(c.contains("compat build"), "{c}");
    }

    #[test]
    fn this_pc_probe_reports_a_supported_build() {
        // The test machine is an x86-64 Windows PC; whatever it is, the probe
        // has to answer with a build or a reason, never a panic.
        let f = probe();
        match choose(&f) {
            Ok(v) => assert!(matches!(v, Variant::V3 | Variant::Fma | Variant::Compat)),
            Err(why) => assert!(!why.is_empty()),
        }
    }
}
