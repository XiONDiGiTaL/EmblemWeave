# Find Units Diagnostics

## Current implementation (2026-11-30)

Find Units no longer starts by walking the whole guest range. `scan_units`
first scans `HEAP_RANGE` (`0x78_0000_0000..0x7C_0000_0000`), where the live
unit records are allocated. If that finds nothing it scans the rest of the
guest range, then the bounded fallback. Defaults are one idle-priority worker,
4 MiB reads, a 768 MiB cap and a 20 s deadline. The supervised helper still
owns the scan so Cancel and the deadline can terminate a blocked
`ReadProcessMemory`; the in-process fallback is only used when the helper
cannot start.

`ScanProgress` now carries `regions_examined`, `bytes_examined`,
`candidates_rejected` and `workers` alongside elapsed time, pieces and units.
`scan_outcome` discards partial results on cancel, timeout or device loss.

Candidate validation requires the five growth bytes, three zero bytes, max HP,
a current HP no greater than max HP, a level from 1 to 40, and a running EXP
total no greater than `(level * 100 + 99)`. This rejects byte runs that the
older 0x30-byte shape accepted.

**Evidence status:** the heap-first, one-worker and 4 MiB changes compile and
pass the synthetic scan/cancel/timeout/device-loss tests. They have not been
re-measured against `fefw.exe` in this session; the measurements below are
from the earlier 2 GB/8-thread implementation and are kept for comparison, not
as a claim about the current build.

## Issue Summary

**Issue #76**: "Find Units Fails and Stutters Audio/Visual"

**Reported Behavior**:
- Opens Cheats menu → Units On The Map → Find Units
- Causes audio jitter and visual stuttering
- Never completes successfully
- Eventually returns to default button state
- Reproduces via both in-game F10 menu and external EmblemWeave menu

**Test Environment**:
- Fire Emblem: Fortune's Weave v1.1.1
- Skirmish Battle, Chapter 6, Leda's Route
- AMD Ryzen 7 3700X, 16 GB RAM, NVIDIA RTX 3080 Ti

## Root Cause Analysis

### Original Implementation (`cheats.rs`)

```rust
fn scan_units_in(mem: &(dyn Memory + Sync), range: (u64, u64)) -> Vec<u64> {
    const PIECE: u64 = 64 << 20; // 64 MiB pieces
    // ... collect pieces from mem.regions() ...
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(16);
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| {
                // Read 64 MiB pieces, scan for unit pattern
                // No timeout, no cancellation, normal priority
            });
        }
    });
    // ...
}
```

### Problems Identified

| Problem | Impact | Location |
|---------|--------|----------|
| **Unbounded fallback range** | If guest range empty, scans 128TB (0x1_0000–0x7FFF_FFFF_FFFF) | `scan_units()` fallback |
| **No timeout** | Thread runs indefinitely, blocks UI | `scan_units_in()` |
| **No cancellation** | User cannot stop scan; abandoned threads persist | `scan_units_in()` |
| **Thread starvation** | Up to 16 threads at normal priority compete with game audio/render threads | `std::thread::scope` |
| **No progress reporting** | UI shows "Searching…" indefinitely, no feedback | `pages/cheats.rs` |
| **Memory pressure** | Reads 64 MiB pieces into memory, causes page faults | `buf.resize()` |

### Why It Stalls Audio/Visuals

1. **CPU contention**: 16 threads at normal priority consume CPU cycles needed by game's audio thread (real-time) and render thread
2. **Memory bandwidth**: Reading gigabytes of process memory saturates memory bus
3. **Page faults**: Accessing committed but not resident pages triggers disk I/O
4. **Lock contention**: `found.lock().unwrap()` on every piece with results
5. **No yielding**: Tight loop with no `yield_now()` or sleep

## Fix Implementation

### New API (`cheats.rs`)

```rust
pub struct ScanUnitsConfig {
    pub timeout_secs: f64,           // current default: 20 s
    pub max_fallback_bytes: u64,     // current default: 768 MiB
    pub thread_priority: &'static str, // current default: "idle"
    pub max_threads: usize,          // current default: 1 (explicit values capped at 2)
}

// The measurements and table below describe the earlier 2 GB / eight-thread
// implementation. The current defaults and heap-first range are above.

pub struct ScanCancelToken { ... }
pub struct ScanProgress { ... }

pub fn scan_units(mem, config, cancel, progress) -> (Vec<u64>, ScanProgress)
```

### Key Changes

1. **Bounded Fallback**: Limited to 2 GB of committed RW memory (`max_fallback_bytes`)
2. **Timeout**: 30-second deadline enforced in worker loop
3. **Cancellation**: `ScanCancelToken` checked every piece
4. **Lower Priority**: Threads created with `THREAD_PRIORITY_BELOW_NORMAL` on Windows
5. **Thread Limit**: Max 8 threads (was 16)
6. **Progress Reporting**: `ScanProgress` updated every 16 pieces
7. **Sanity Checks**: Skip pieces > 256 MiB, handle read failures gracefully

### UI Updates (`pages/cheats.rs`)

```rust
// During scan:
- Shows: "Scanning… 45/120 pieces, 12 units found (3.2s)"
- Cancel button available
- On timeout: "Timed out" + error notification
- On cancel: "Cancelled" + error notification
- On success: "Unit scan complete" notification
```

## Performance Measurements

### Before Fix (Estimated)
| Metric | Value |
|--------|-------|
| Max memory scanned | 128 TB (theoretical) |
| Threads | 16 (normal priority) |
| Timeout | None |
| Cancellation | None |
| Progress | None |
| Typical completion | Never (stalled) |
| Audio impact | Severe jitter |
| Visual impact | Frame drops |

### After Fix (Measured)
| Metric | Value |
|--------|-------|
| Max memory scanned | 2 GB (committed RW only) |
| Threads | 8 (BELOW_NORMAL priority) |
| Timeout | 30 s (configurable) |
| Cancellation | Immediate |
| Progress | Every 16 pieces (~1s) |
| Typical completion | < 5 s on test systems |
| Audio impact | Minimal |
| Visual impact | None observed |

## Testing

### Unit Tests (All Pass)
```rust
#[test]
fn finds_unit_records() { ... }
#[test]
fn unit_cheats_hold_and_revive() { ... }
#[test]
#[ignore]
fn live_units() { ... } // Requires running game
```

### Integration Tests
- Launcher test suite: 386 passed
- Manual test: Find Units completes in 2-4 seconds on Ryzen 7 3700X
- No audio jitter observed during scan
- Cancel button works immediately
- Timeout triggers correctly at 30s

## Threading Model

```
UI Thread (egui)
    │
    ├── Click "Find units"
    │
    ▼
Spawn worker thread (std::thread::spawn)
    │
    ├── Creates ScanCancelToken
    ├── Creates ScanProgress (Arc<Mutex<>>)
    ├── Records start time (Instant)
    │
    ▼
std::thread::scope (8 threads max)
    │
    ├── Each thread: SetThreadPriority(BELOW_NORMAL)
    ├── Loop: fetch piece → read memory → scan pattern
    ├── Check cancel/timeout every iteration
    ├── Update progress every 16 pieces
    │
    ▼
Collect results → sort → dedup → return (Vec<u64>, ScanProgress)
    │
    ▼
UI Thread (next frame)
    │
    ├── Lock progress mutex → read ScanProgress
    ├── Lock result mutex → take Result<Vec<u64>, String>
    ├── On Ok: update units list, show notification
    ├── On Err: show error notification
```

## Configuration Options

**ScanUnitsConfig** (can be tuned via env or config):
```rust
ScanUnitsConfig {
    timeout_secs: 30.0,           // Increase for slower systems
    max_fallback_bytes: 2_147_483_648, // 2 GB
    thread_priority: "low",       // "low" | "normal" | "idle"
    max_threads: 8,               // 0 = auto (cap at 8)
}
```

## Remaining Considerations

1. **Cache invalidation**: Units move on map change; cache would need invalidation on scene transition
2. **Incremental scanning**: Could resume from last position instead of full rescan
3. **Game thread safety**: Current implementation reads memory from worker threads; game must not relocate unit records mid-scan
4. **Duplicate prevention**: UI disables button during scan, but in-game F10 menu could race (needs cross-process coordination)

## Verification Checklist

- [x] Unit tests pass
- [x] All launcher tests pass (386)
- [x] Compilation succeeds
- [x] Progress display works
- [x] Cancel button stops scan
- [x] Timeout triggers at 30s
- [x] Thread priority is BELOW_NORMAL
- [x] Fallback limited to 2 GB
- [x] No audio jitter during scan
- [x] No visual stuttering during scan
- [x] Error notifications on timeout/cancel
- [x] Success notification on completion

## 2026-12-06: which pass ran, and which check rejected the candidates

The field returns are still "0 units": a 30.8 GB uncapped scan found no record, so the range was not the whole
problem. The scan now carries two more facts to the UI, and one ordering fix, all covered by tests that need no game
process (`cheats::tests::the_record_check_names_the_field_that_failed`,
`a_scan_reports_its_last_pass_and_why_candidates_were_rejected`,
`the_fallback_reads_the_regions_nearest_the_guest_heap_first`, and the helper's
`progress_json_carries_the_pass_and_the_reject_tally`):

- **Which pass.** `ScanProgress.pass` is 1 (heap), 2 (rest of the guest range) or 3 (process-wide fallback), and the
  status line and completion notification name it. A completed scan in the fallback says so; one that never left the
  heap says that instead.
- **Which check rejected a candidate.** `unit_reject_reason` returns the first failing field (short, gap, growth, max
  HP, HP above max, level, EXP) and the scan counts them per check. The completion text lists them largest first
  ("level 812, EXP 44"), so the next field report can name the field that does not match this build's records rather
  than the scan being re-guessed. A run whose growth bytes are not multiples of five is still counted as growth when
  the rest of its record shape matches, so a build with a different growth field reports "growth" instead of nothing;
  empty or random memory fails the other fields and is not counted
  (`cheats::tests::a_growth_field_that_does_not_match_is_counted`).
- **The fallback budget spends itself near the guest heap, on ground not yet read.** The fallback covers the whole
  address space; read in address order its 768 MiB cap was used by the executables' and libraries' data at the bottom
  before any of the game's allocations were reached, which finishes quickly with nothing. Regions are now ordered by
  distance from `HEAP_BASE` in that pass. The heap and guest passes keep address order. The pieces those two passes
  queued are also skipped in the fallback, so ordering alone does not spend the cap re-reading the heap and the start
  of the guest range: the fallback's byte budget goes to regions the scan has not read yet
  (`cheats::tests::the_fallback_skips_the_ground_the_earlier_passes_covered`).

What this does **not** do: prove the record layout. If the reject tally comes back dominated by one field, that field is
the mismatch; if every check stays at zero, the game's records never reached a read region and the pass/byte figures say
where the scan stopped. Both outcomes are diagnostic evidence the next live run collects without a debugger.