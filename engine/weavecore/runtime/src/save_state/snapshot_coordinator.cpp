// SPDX-License-Identifier: GPL-3.0-or-later
// Snapshot coordinator (nxrt/save_state.h): subsystem registry, dependency ordering, versioned chunks, execution barrier,
// validate-before-restore and rollback. No runtime subsystem or execution barrier is registered in this build; the framework is
// exercised by tests and leaves capabilities() at capture=false, restore=false.
#include "nxrt/save_state.h"

#include <algorithm>
#include <atomic>
#include <exception>
#include <mutex>
#include <new>
#include <string>
#include <unordered_map>
#include <utility>
#include <vector>

namespace nxrt::save_state {
namespace {

constexpr char kChunkMagic[4] = {'E', 'W', 'S', 'C'};

void put_u32(std::vector<uint8_t>& out, uint32_t v) {
    for (int i = 0; i < 4; ++i) out.push_back(static_cast<uint8_t>((v >> (8 * i)) & 0xFF));
}
uint32_t get_u32(const uint8_t* p) {
    uint32_t v = 0;
    for (int i = 0; i < 4; ++i) v |= static_cast<uint32_t>(p[i]) << (8 * i);
    return v;
}

bool set_error(std::string* err, CoordinatorError* kind, CoordinatorError k, const std::string& msg) {
    if (err) *err = msg;
    if (kind) *kind = k;
    return false;
}

std::string callback_error(const std::string& prefix, const std::string& detail) {
    return detail.empty() ? prefix : prefix + ": " + detail;
}

// Stable dependency order: dependencies before dependents, registration order as the tie-break.
bool compute_order(const std::vector<SnapshotSubsystem>& subs, std::vector<size_t>* out, std::string* err) {
    if (subs.empty()) {
        if (err) *err = "no subsystems are registered";
        return false;
    }
    std::unordered_map<std::string, size_t> index;
    index.reserve(subs.size());
    for (size_t i = 0; i < subs.size(); ++i) index.emplace(subs[i].id, i);
    std::vector<unsigned char> state(subs.size(), 0);
    std::vector<size_t> order;
    order.reserve(subs.size());
    auto visit = [&](auto&& self, size_t i) -> bool {
        if (state[i] == 2) return true;
        if (state[i] == 1) {
            if (err) *err = "subsystem dependency cycle at '" + subs[i].id + "'";
            return false;
        }
        state[i] = 1;
        for (const std::string& dep : subs[i].dependencies) {
            const auto it = index.find(dep);
            if (it == index.end()) {
                if (err) *err = "subsystem '" + subs[i].id + "' depends on unknown subsystem '" + dep + "'";
                return false;
            }
            if (!self(self, it->second)) return false;
        }
        state[i] = 2;
        order.push_back(i);
        return true;
    };
    for (size_t i = 0; i < subs.size(); ++i)
        if (!visit(visit, i)) return false;
    *out = std::move(order);
    return true;
}

struct OpGuard {
    std::mutex& mu;
    std::atomic<bool>& active;
    bool locked = false;
    OpGuard(std::mutex& m, std::atomic<bool>& a) : mu(m), active(a) {
        locked = mu.try_lock();
        if (locked) active.store(true, std::memory_order_release);
    }
    ~OpGuard() {
        if (locked) {
            active.store(false, std::memory_order_release);
            mu.unlock();
        }
    }
    OpGuard(const OpGuard&) = delete;
    OpGuard& operator=(const OpGuard&) = delete;
};

struct QuiesceGuard {
    ExecutionBarrier* barrier = nullptr;
    CoordinatorError failure_kind = CoordinatorError::QuiesceFailed;

    bool quiesce(ExecutionBarrier& b, std::string* err) {
        std::string detail;
        execution::BarrierOutcome outcome;
        outcome.status = execution::BarrierStatus::Unknown;
        try {
            outcome = b.quiesce_outcome(&detail);
        } catch (const std::exception& e) {
            detail = std::string("exception: ") + e.what();
        } catch (...) {
            detail = "unknown exception";
        }
        if (!outcome.quiesced()) {
            switch (outcome.status) {
                case execution::BarrierStatus::Busy: failure_kind = CoordinatorError::QuiesceBusy; break;
                case execution::BarrierStatus::TimedOut: failure_kind = CoordinatorError::QuiesceTimedOut; break;
                case execution::BarrierStatus::Unsafe: failure_kind = CoordinatorError::QuiesceUnsafe; break;
                case execution::BarrierStatus::ShuttingDown: failure_kind = CoordinatorError::QuiesceShuttingDown; break;
                case execution::BarrierStatus::Unavailable: failure_kind = CoordinatorError::QuiesceUnavailable; break;
                case execution::BarrierStatus::Quiesced: break;
                case execution::BarrierStatus::Unknown: failure_kind = CoordinatorError::QuiesceFailed; break;
            }
            if (detail.empty()) detail = outcome.reason;
            if (err) *err = detail.empty() ? "execution barrier refused to quiesce" : detail;
            return false;
        }
        barrier = &b;
        return true;
    }
    ~QuiesceGuard() {
        if (barrier) {
            try {
                barrier->resume();
            } catch (...) {
                // A barrier must not throw from resume(); never let a destructor terminate the runtime.
            }
        }
    }
    QuiesceGuard() = default;
    QuiesceGuard(const QuiesceGuard&) = delete;
    QuiesceGuard& operator=(const QuiesceGuard&) = delete;
};

bool call_capture(const SnapshotSubsystem& s, std::vector<uint8_t>* payload, std::string* err) {
    try {
        return s.capture(payload, err);
    } catch (const std::bad_alloc&) {
        if (err) *err = "out of memory";
        return false;
    } catch (const std::exception& e) {
        if (err) *err = std::string("exception: ") + e.what();
        return false;
    } catch (...) {
        if (err) *err = "unknown exception";
        return false;
    }
}

bool call_restore(const SnapshotSubsystem& s, const std::vector<uint8_t>& payload, std::string* err) {
    try {
        return s.restore(payload, err);
    } catch (const std::bad_alloc&) {
        if (err) *err = "out of memory";
        return false;
    } catch (const std::exception& e) {
        if (err) *err = std::string("exception: ") + e.what();
        return false;
    } catch (...) {
        if (err) *err = "unknown exception";
        return false;
    }
}

// Rollback must run after mutations even if building error text would allocate. This path never allocates inside the
// coordinator (the callback sees a valid error string, whose own allocation failure is caught here).
bool call_restore_noexcept(const SnapshotSubsystem& s, const std::vector<uint8_t>& payload) noexcept {
    try {
        std::string ignored;
        return s.restore(payload, &ignored);
    } catch (...) {
        return false;
    }
}

bool capture_with_subsystems(const std::vector<SnapshotSubsystem>& subs, ExecutionBarrier& barrier, const CaptureSpec& spec,
                             std::vector<Section>* out_sections, Manifest* out_manifest, std::string* err,
                             CoordinatorError* kind) {
    std::vector<size_t> order;
    std::string oerr;
    if (!compute_order(subs, &order, &oerr)) return set_error(err, kind, CoordinatorError::InvalidRegistry, oerr);

    Manifest manifest;
    manifest.runtime_abi = spec.runtime_abi;
    manifest.runtime_version = spec.runtime_version;
    manifest.game_id = spec.game_id;
    manifest.game_build = spec.game_build;
    manifest.platform = spec.platform;
    manifest.mod_fingerprint = spec.mod_fingerprint;
    manifest.captured_frame = spec.captured_frame;
    manifest.captured_tick = spec.captured_tick;
    manifest.capture_complete = true;
    manifest.required_features = spec.extra_required_features;
    for (size_t idx : order) {
        const std::string feature = subsystem_feature(subs[idx].id, subs[idx].version);
        if (std::find(manifest.required_features.begin(), manifest.required_features.end(), feature) ==
            manifest.required_features.end())
            manifest.required_features.push_back(feature);
    }
    // Reject an invalid identity or feature list before stopping the world.
    std::vector<uint8_t> probe;
    std::string merr;
    if (!encode_manifest(manifest, &probe, &merr))
        return set_error(err, kind, CoordinatorError::CaptureFailed, "capture manifest is invalid: " + merr);

    QuiesceGuard q;
    std::string qerr;
    if (!q.quiesce(barrier, &qerr))
        return set_error(err, kind, q.failure_kind, "execution barrier refused to quiesce: " + qerr);

    std::vector<Section> chunks;
    chunks.reserve(order.size());
    for (size_t idx : order) {
        const SnapshotSubsystem& sub = subs[idx];
        std::vector<uint8_t> payload;
        std::string cerr;
        if (!call_capture(sub, &payload, &cerr))
            return set_error(err, kind, CoordinatorError::CaptureFailed,
                             callback_error("subsystem '" + sub.id + "' capture failed", cerr));
        std::vector<uint8_t> chunk;
        std::string eerr;
        if (!encode_subsystem_chunk(sub.version, payload, &chunk, &eerr))
            return set_error(err, kind, CoordinatorError::CaptureFailed, "subsystem '" + sub.id + "': " + eerr);
        ManifestSection entry;
        entry.tag = sub.id;
        entry.required = true;
        entry.size = chunk.size();
        entry.checksum = checksum_bytes(chunk.data(), chunk.size());
        manifest.sections.push_back(std::move(entry));
        chunks.push_back(Section{sub.id, std::move(chunk)});
    }
    std::vector<uint8_t> manifest_bytes;
    if (!encode_manifest(manifest, &manifest_bytes, &merr))
        return set_error(err, kind, CoordinatorError::CaptureFailed, "capture manifest is invalid: " + merr);
    std::vector<Section> sections;
    sections.reserve(chunks.size() + 1);
    sections.push_back(Section{kManifestTag, std::move(manifest_bytes)});
    for (Section& s : chunks) sections.push_back(std::move(s));
    if (out_sections) *out_sections = std::move(sections);
    if (out_manifest) *out_manifest = std::move(manifest);
    return true;
}

bool restore_with_subsystems(const std::vector<SnapshotSubsystem>& subs, ExecutionBarrier& barrier,
                             const std::vector<Section>& sections, const ReaderSupport& reader, std::string* err,
                             CoordinatorError* kind) {
    std::vector<size_t> order;
    std::string oerr;
    if (!compute_order(subs, &order, &oerr)) return set_error(err, kind, CoordinatorError::InvalidRegistry, oerr);

    // Everything below up to quiesce is read-only: compatibility, section checksums, presence and chunk versions.
    const Validation validation = validate_snapshot(sections, reader);
    if (!validation.ok())
        return set_error(err, kind, CoordinatorError::ValidationFailed,
                         std::string("snapshot rejected (") + reject_text(validation.code) + "): " + validation.reason);

    std::unordered_map<std::string, const Section*> by_tag;
    by_tag.reserve(sections.size());
    for (const Section& s : sections)
        if (s.tag != kManifestTag) by_tag.emplace(s.tag, &s);

    std::vector<std::vector<uint8_t>> payloads(subs.size());
    for (size_t idx : order) {
        const SnapshotSubsystem& sub = subs[idx];
        const auto it = by_tag.find(sub.id);
        if (it == by_tag.end())
            return set_error(err, kind, CoordinatorError::MissingSubsystem,
                             "required subsystem '" + sub.id + "' is missing from the state");
        std::vector<uint8_t> payload;
        std::string cerr;
        CoordinatorError ck = CoordinatorError::None;
        if (!decode_subsystem_chunk(it->second->bytes, sub.version, &payload, &ck, &cerr))
            return set_error(err, kind, ck == CoordinatorError::None ? CoordinatorError::CorruptSubsystem : ck,
                             "subsystem '" + sub.id + "': " + cerr);
        payloads[idx] = std::move(payload);
    }

    QuiesceGuard q;
    std::string qerr;
    if (!q.quiesce(barrier, &qerr))
        return set_error(err, kind, q.failure_kind, "execution barrier refused to quiesce: " + qerr);

    // Save the live payload of every subsystem before the first mutation so a failed restore can roll back.
    std::vector<std::vector<uint8_t>> backups(subs.size());
    for (size_t idx : order) {
        const SnapshotSubsystem& sub = subs[idx];
        std::vector<uint8_t> payload;
        std::string cerr;
        if (!call_capture(sub, &payload, &cerr))
            return set_error(err, kind, CoordinatorError::RestoreFailed,
                             callback_error("could not capture rollback state for subsystem '" + sub.id + "'", cerr));
        backups[idx] = std::move(payload);
    }

    std::vector<size_t> applied;
    applied.reserve(order.size());
    for (size_t idx : order) {
        const SnapshotSubsystem& sub = subs[idx];
        std::string cerr;
        const bool ok = call_restore(sub, payloads[idx], &cerr);
        applied.push_back(idx);   // a failed callback may have mutated part of its state, so roll it back too.
        if (ok) continue;

        // Roll back first, before any error-message string can allocate. The failing callback may have mutated part of
        // its state, so it is rolled back too. All state is safe before the final message is built below.
        bool rollback_ok = true;
        const SnapshotSubsystem* rollback_failed = nullptr;
        for (auto it = applied.rbegin(); it != applied.rend(); ++it) {
            const SnapshotSubsystem& prior = subs[*it];
            if (!call_restore_noexcept(prior, backups[*it])) {
                rollback_ok = false;
                if (!rollback_failed) rollback_failed = &prior;
            }
        }
        if (kind) *kind = rollback_ok ? CoordinatorError::RestoreFailed : CoordinatorError::RollbackFailed;
        const std::string first = callback_error("subsystem '" + sub.id + "' restore failed", cerr);
        if (!rollback_ok)
            return set_error(err, nullptr, CoordinatorError::RollbackFailed,
                             first + "; rollback failed for subsystem '" + rollback_failed->id + "'");
        return set_error(err, nullptr, CoordinatorError::RestoreFailed, first + "; restored previous subsystem state");
    }
    return true;
}

}  // namespace

struct SnapshotCoordinator::Impl {
    mutable std::mutex reg_mu;
    std::mutex op_mu;
    std::atomic<bool> op_active{false};
    std::vector<SnapshotSubsystem> subs;
};

SnapshotCoordinator::SnapshotCoordinator() : impl_(std::make_unique<Impl>()) {}
SnapshotCoordinator::~SnapshotCoordinator() = default;
SnapshotCoordinator::SnapshotCoordinator(SnapshotCoordinator&&) noexcept = default;
SnapshotCoordinator& SnapshotCoordinator::operator=(SnapshotCoordinator&&) noexcept = default;

const char* coordinator_error_text(CoordinatorError e) {
    switch (e) {
        case CoordinatorError::None: return "no error";
        case CoordinatorError::Busy: return "another save or load is already running";
        case CoordinatorError::InvalidRegistry: return "subsystem registry is invalid";
        case CoordinatorError::QuiesceFailed: return "execution barrier refused to quiesce";
        case CoordinatorError::CaptureFailed: return "snapshot capture failed";
        case CoordinatorError::ValidationFailed: return "snapshot compatibility validation failed";
        case CoordinatorError::MissingSubsystem: return "a required subsystem section is missing";
        case CoordinatorError::UnsupportedSubsystemVersion: return "subsystem payload version is not supported";
        case CoordinatorError::CorruptSubsystem: return "subsystem payload is malformed";
        case CoordinatorError::RestoreFailed: return "snapshot restore failed";
        case CoordinatorError::RollbackFailed: return "snapshot restore and rollback both failed";
        case CoordinatorError::CommitFailed: return "slot commit failed";
        case CoordinatorError::QuiesceBusy: return "execution barrier is busy with another operation";
        case CoordinatorError::QuiesceTimedOut: return "execution barrier timed out waiting for guest threads to reach a checkpoint";
        case CoordinatorError::QuiesceUnsafe: return "execution is in a state that cannot be suspended safely";
        case CoordinatorError::QuiesceShuttingDown: return "runtime is shutting down";
        case CoordinatorError::QuiesceUnavailable: return "execution checkpointing is unavailable";
    }
    return "unknown";
}

std::string subsystem_feature(const std::string& id, uint32_t version) {
    return "subsystem." + id + ".v" + std::to_string(version);
}

bool encode_subsystem_chunk(uint32_t version, const std::vector<uint8_t>& payload, std::vector<uint8_t>* out,
                            std::string* err) {
    if (out) out->clear();
    if (!out) {
        if (err) *err = "no output buffer";
        return false;
    }
    if (version == 0) {
        if (err) *err = "subsystem chunk version 0 is invalid";
        return false;
    }
    if (payload.size() > kMaxContainerBytes - sizeof(kChunkMagic) - 4) {
        if (err) *err = "subsystem payload exceeds the container limit";
        return false;
    }
    out->reserve(sizeof(kChunkMagic) + 4 + payload.size());
    out->insert(out->end(), kChunkMagic, kChunkMagic + sizeof(kChunkMagic));
    put_u32(*out, version);
    out->insert(out->end(), payload.begin(), payload.end());
    return true;
}

bool decode_subsystem_chunk(const std::vector<uint8_t>& bytes, uint32_t expected_version, std::vector<uint8_t>* payload,
                            CoordinatorError* kind, std::string* err) {
    auto fail = [&](CoordinatorError k, const std::string& msg) {
        if (kind) *kind = k;
        if (err) *err = msg;
        if (payload) payload->clear();
        return false;
    };
    if (kind) *kind = CoordinatorError::None;
    if (expected_version == 0) return fail(CoordinatorError::InvalidRegistry, "expected subsystem version is 0");
    if (bytes.size() < sizeof(kChunkMagic) + 4) return fail(CoordinatorError::CorruptSubsystem, "subsystem chunk is truncated");
    if (std::equal(kChunkMagic, kChunkMagic + sizeof(kChunkMagic), bytes.begin()) == false)
        return fail(CoordinatorError::CorruptSubsystem, "subsystem chunk magic is not EWSC");
    const uint32_t version = get_u32(bytes.data() + sizeof(kChunkMagic));
    if (version == 0) return fail(CoordinatorError::CorruptSubsystem, "subsystem chunk version is 0");
    if (version != expected_version)
        return fail(CoordinatorError::UnsupportedSubsystemVersion,
                    "subsystem chunk version " + std::to_string(version) + " does not match supported version " +
                        std::to_string(expected_version));
    if (payload)
        payload->assign(bytes.begin() + static_cast<std::ptrdiff_t>(sizeof(kChunkMagic) + 4), bytes.end());
    return true;
}

bool SnapshotCoordinator::add_subsystem(SnapshotSubsystem subsystem, std::string* err) {
    if (!impl_) {
        if (err) *err = "coordinator is not initialized";
        return false;
    }
    if (subsystem.id.empty() || subsystem.id.size() > 32) {
        if (err) *err = "subsystem id must be 1..32 bytes";
        return false;
    }
    if (subsystem.id == kManifestTag) {
        if (err) *err = "subsystem id 'manifest' is reserved";
        return false;
    }
    if (subsystem.version == 0) {
        if (err) *err = "subsystem '" + subsystem.id + "' version must be at least 1";
        return false;
    }
    if (!subsystem.capture) {
        if (err) *err = "subsystem '" + subsystem.id + "' needs a capture callback";
        return false;
    }
    if (!subsystem.restore) {
        if (err) *err = "subsystem '" + subsystem.id + "' needs a restore callback";
        return false;
    }
    for (const std::string& dep : subsystem.dependencies) {
        if (dep.empty()) {
            if (err) *err = "subsystem '" + subsystem.id + "' has an empty dependency";
            return false;
        }
        if (dep == subsystem.id) {
            if (err) *err = "subsystem '" + subsystem.id + "' cannot depend on itself";
            return false;
        }
    }
    if (subsystem.name.empty()) subsystem.name = subsystem.id;
    std::lock_guard<std::mutex> lock(impl_->reg_mu);
    if (impl_->op_active.load(std::memory_order_acquire)) {
        if (err) *err = "a capture or restore is in progress";
        return false;
    }
    for (const SnapshotSubsystem& existing : impl_->subs) {
        if (existing.id == subsystem.id) {
            if (err) *err = "subsystem '" + subsystem.id + "' is already registered";
            return false;
        }
    }
    impl_->subs.push_back(std::move(subsystem));
    return true;
}

bool SnapshotCoordinator::capture_order(std::vector<std::string>* order, std::string* err) const {
    return restore_order(order, err);
}

bool SnapshotCoordinator::restore_order(std::vector<std::string>* order, std::string* err) const {
    if (!impl_) {
        if (err) *err = "coordinator is not initialized";
        return false;
    }
    if (!order) {
        if (err) *err = "no output order buffer";
        return false;
    }
    std::vector<SnapshotSubsystem> subs;
    {
        std::lock_guard<std::mutex> lock(impl_->reg_mu);
        subs = impl_->subs;
    }
    std::vector<size_t> indices;
    if (!compute_order(subs, &indices, err)) return false;
    order->clear();
    order->reserve(indices.size());
    for (size_t idx : indices) order->push_back(subs[idx].id);
    return true;
}

bool SnapshotCoordinator::busy() const { return impl_ && impl_->op_active.load(std::memory_order_acquire); }

bool SnapshotCoordinator::capture(ExecutionBarrier& barrier, const CaptureSpec& spec, std::vector<Section>* sections,
                                  Manifest* manifest, std::string* err, CoordinatorError* kind) {
    if (kind) *kind = CoordinatorError::None;
    if (!impl_) return set_error(err, kind, CoordinatorError::InvalidRegistry, "coordinator is not initialized");
    try {
        OpGuard op(impl_->op_mu, impl_->op_active);
        if (!op.locked)
            return set_error(err, kind, CoordinatorError::Busy, "another capture or restore is already running");
        std::vector<SnapshotSubsystem> subs;
        {
            std::lock_guard<std::mutex> lock(impl_->reg_mu);
            subs = impl_->subs;
        }
        return capture_with_subsystems(subs, barrier, spec, sections, manifest, err, kind);
    } catch (const std::bad_alloc&) {
        return set_error(err, kind, CoordinatorError::CaptureFailed, "snapshot capture ran out of memory");
    } catch (const std::exception& e) {
        return set_error(err, kind, CoordinatorError::CaptureFailed, std::string("snapshot capture failed: ") + e.what());
    } catch (...) {
        return set_error(err, kind, CoordinatorError::CaptureFailed, "snapshot capture failed with an unknown exception");
    }
}

bool SnapshotCoordinator::restore(ExecutionBarrier& barrier, const std::vector<Section>& sections, const ReaderSupport& reader,
                                  std::string* err, CoordinatorError* kind) {
    if (kind) *kind = CoordinatorError::None;
    if (!impl_) return set_error(err, kind, CoordinatorError::InvalidRegistry, "coordinator is not initialized");
    try {
        OpGuard op(impl_->op_mu, impl_->op_active);
        if (!op.locked)
            return set_error(err, kind, CoordinatorError::Busy, "another capture or restore is already running");
        std::vector<SnapshotSubsystem> subs;
        {
            std::lock_guard<std::mutex> lock(impl_->reg_mu);
            subs = impl_->subs;
        }
        return restore_with_subsystems(subs, barrier, sections, reader, err, kind);
    } catch (const std::bad_alloc&) {
        if (err) *err = "snapshot restore ran out of memory";
        if (kind && *kind == CoordinatorError::None) *kind = CoordinatorError::RestoreFailed;
        return false;
    } catch (const std::exception& e) {
        if (err) *err = std::string("snapshot restore failed: ") + e.what();
        if (kind && *kind == CoordinatorError::None) *kind = CoordinatorError::RestoreFailed;
        return false;
    } catch (...) {
        if (err) *err = "snapshot restore failed with an unknown exception";
        if (kind && *kind == CoordinatorError::None) *kind = CoordinatorError::RestoreFailed;
        return false;
    }
}

bool SnapshotCoordinator::capture_slot(ExecutionBarrier& barrier, const std::string& storage_dir, int slot,
                                       const CaptureSpec& spec, const ReaderSupport& reader, const SlotWrite& slot_payload,
                                       std::string* err, CoordinatorError* kind) {
    if (kind) *kind = CoordinatorError::None;
    if (!impl_) return set_error(err, kind, CoordinatorError::InvalidRegistry, "coordinator is not initialized");
    try {
        OpGuard op(impl_->op_mu, impl_->op_active);
        if (!op.locked)
            return set_error(err, kind, CoordinatorError::Busy, "another capture or restore is already running");
        std::vector<SnapshotSubsystem> subs;
        {
            std::lock_guard<std::mutex> lock(impl_->reg_mu);
            subs = impl_->subs;
        }
        std::vector<Section> sections;
        Manifest manifest;
        std::string cerr;
        if (!capture_with_subsystems(subs, barrier, spec, &sections, &manifest, &cerr, kind)) {
            if (err) *err = cerr;
            return false;
        }
        const Validation validation = validate_snapshot(sections, reader);
        if (!validation.ok())
            return set_error(err, kind, CoordinatorError::ValidationFailed,
                             std::string("captured snapshot rejected (") + reject_text(validation.code) + "): " +
                                 validation.reason);
        SlotWrite payload = slot_payload;
        payload.sections = std::move(sections);
        // Slot metadata must describe the captured manifest, not stale or caller-supplied identity values.
        payload.metadata.runtime_version = manifest.runtime_version;
        payload.metadata.game_build = manifest.game_build;
        payload.metadata.mod_fingerprint = manifest.mod_fingerprint;
        payload.metadata.captured_frame = manifest.captured_frame;
        std::string commit_err;
        if (!commit_slot(storage_dir, slot, payload, &commit_err))
            return set_error(err, kind, CoordinatorError::CommitFailed, "could not commit slot: " + commit_err);
        return true;
    } catch (const std::bad_alloc&) {
        return set_error(err, kind, CoordinatorError::CommitFailed, "slot capture ran out of memory");
    } catch (const std::exception& e) {
        return set_error(err, kind, CoordinatorError::CommitFailed, std::string("slot capture failed: ") + e.what());
    } catch (...) {
        return set_error(err, kind, CoordinatorError::CommitFailed, "slot capture failed with an unknown exception");
    }
}

bool SnapshotCoordinator::restore_slot(ExecutionBarrier& barrier, const std::string& storage_dir, int slot,
                                       const ReaderSupport& reader, std::string* err, CoordinatorError* kind) {
    if (kind) *kind = CoordinatorError::None;
    if (!impl_) return set_error(err, kind, CoordinatorError::InvalidRegistry, "coordinator is not initialized");
    try {
        OpGuard op(impl_->op_mu, impl_->op_active);
        if (!op.locked)
            return set_error(err, kind, CoordinatorError::Busy, "another capture or restore is already running");
        const SlotValidation slot_validation = validate_slot_state(storage_dir, slot, reader);
        if (!slot_validation.ok())
            return set_error(err, kind, CoordinatorError::ValidationFailed,
                             "slot " + std::to_string(slot) + " rejected (" + reject_text(slot_validation.state.code) +
                                 "): " + slot_validation.state.reason);
        if (slot_validation.slot.status != Status::Ok) {
            const std::string detail = slot_validation.slot.detail.empty() ? status_text(slot_validation.slot.status)
                                                                            : slot_validation.slot.detail;
            return set_error(err, kind, CoordinatorError::ValidationFailed,
                             "slot " + std::to_string(slot) + " is not loadable (" +
                                 status_text(slot_validation.slot.status) + "): " + detail);
        }
        std::vector<Section> sections;
        std::string rerr;
        ContainerError container_kind = ContainerError::None;
        if (!read_container(slot_validation.slot.state_path, &sections, &rerr, &container_kind))
            return set_error(err, kind, CoordinatorError::ValidationFailed, "could not read slot state: " + rerr);
        std::vector<SnapshotSubsystem> subs;
        {
            std::lock_guard<std::mutex> lock(impl_->reg_mu);
            subs = impl_->subs;
        }
        return restore_with_subsystems(subs, barrier, sections, reader, err, kind);
    } catch (const std::bad_alloc&) {
        if (err) *err = "slot restore ran out of memory";
        if (kind && *kind == CoordinatorError::None) *kind = CoordinatorError::RestoreFailed;
        return false;
    } catch (const std::exception& e) {
        if (err) *err = std::string("slot restore failed: ") + e.what();
        if (kind && *kind == CoordinatorError::None) *kind = CoordinatorError::RestoreFailed;
        return false;
    } catch (...) {
        if (err) *err = "slot restore failed with an unknown exception";
        if (kind && *kind == CoordinatorError::None) *kind = CoordinatorError::RestoreFailed;
        return false;
    }
}

}  // namespace nxrt::save_state
