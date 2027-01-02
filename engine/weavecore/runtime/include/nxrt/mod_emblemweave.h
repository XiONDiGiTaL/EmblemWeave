/* SPDX-License-Identifier: GPL-3.0-or-later
 * EmblemWeave-owned extension interfaces for NxModApi 7 code mods.
 *
 * These tables are reached through NxModApi::get_interface (version 7, member added in version 6); the NxModApi table
 * itself does not change, so NxModApi 3 through 7 mods keep the same layout. A mod asks for a name with version 0 or 1:
 *
 *     const EmblemWeaveEvents* events =
 *         (const EmblemWeaveEvents*)api->get_interface(api, EMBLEMWEAVE_EVENTS_NAME, EMBLEMWEAVE_INTERFACE_VERSION);
 *
 * Every table starts with uint32_t size and uint32_t version, grows only at the end, and is owned by the mod that
 * received it from get_interface. The pointer is a handle back to the host, so pass the table as the first argument of
 * every call (the "self" argument). Passing NULL, a table that belongs to another mod, or a table after the owning mod
 * has shut down is safe: the call fails without touching another mod's state.
 *
 * Rules shared by all four interfaces:
 *   - They are served only to a loaded code-mod library (the owner of the NxModApi passed to get_interface).
 *   - Calls may come from any thread unless a comment says otherwise. No lock is held while a mod callback runs.
 *   - Tables and pointers returned by the host stay valid for the run, except service tables (use the handle every
 *     time: a withdrawn service's handle answers NULL) and event payload pointers (valid only during dispatch).
 *   - Strings are UTF-8 and NUL-terminated. Output structures are filled only when the caller sets out->size to
 *     sizeof(*out) and out->version to 1; a NULL or undersized output is refused.
 *   - Limits: interface names follow docs/MOD_INTERFACES.md (127 bytes, canonical lower-case); mod ids and storage
 *     keys are 1..63 bytes of [a-z0-9][a-z0-9._-]; event and service names are 127 bytes of the same canonical form.
 */
#ifndef NXRT_MOD_EMBLEMWEAVE_H
#define NXRT_MOD_EMBLEMWEAVE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define EMBLEMWEAVE_INTERFACE_VERSION 1u

/* Interface names for NxModApi::get_interface. */
#define EMBLEMWEAVE_EVENTS_NAME "emblemweave.events"
#define EMBLEMWEAVE_MODS_NAME "emblemweave.mods"
#define EMBLEMWEAVE_SERVICES_NAME "emblemweave.services"
#define EMBLEMWEAVE_STORAGE_NAME "emblemweave.storage"

/* Fixed capacities in bytes, including the terminating NUL. */
#define EMBLEMWEAVE_NAME_CAP 128u
#define EMBLEMWEAVE_ID_CAP 64u
#define EMBLEMWEAVE_PATH_CAP 256u
#define EMBLEMWEAVE_REASON_CAP 128u

/* ---- emblemweave.events, version 1 ---------------------------------------------------------------------------- */

/* Host event type ids. Custom ids start at EMBLEMWEAVE_EVENT_CUSTOM_FIRST and are allocated by register_type.
 * Host events cannot be emitted by a mod; a mod may subscribe to them. */
enum {
    EMBLEMWEAVE_EVENT_GAME_READY = 1,       /* every runnable mod finished nxmod_init; payload is EmblemWeaveGameEvent */
    EMBLEMWEAVE_EVENT_GAME_SHUTDOWN = 2,    /* play mode stops, before nxmod_shutdown callbacks; EmblemWeaveGameEvent */
    EMBLEMWEAVE_EVENT_SERVICE_PUBLISHED = 3,/* a service table became available; payload is EmblemWeaveServiceEvent */
    EMBLEMWEAVE_EVENT_SERVICE_WITHDRAWN = 4,/* a service table was withdrawn or its provider shut down; ServiceEvent */
    EMBLEMWEAVE_EVENT_CUSTOM_FIRST = 0x10000u
};

#define EMBLEMWEAVE_EVENT_NAME_GAME_READY "emblemweave.game.ready"
#define EMBLEMWEAVE_EVENT_NAME_GAME_SHUTDOWN "emblemweave.game.shutdown"
#define EMBLEMWEAVE_EVENT_NAME_SERVICE_PUBLISHED "emblemweave.service.published"
#define EMBLEMWEAVE_EVENT_NAME_SERVICE_WITHDRAWN "emblemweave.service.withdrawn"

/* Event flags. A custom type may ask for EMBLEMWEAVE_EVENT_FLAG_CANCELLABLE. HOST_ONLY is set by the host on its own
 * types and cannot be requested by a mod. */
#define EMBLEMWEAVE_EVENT_FLAG_CANCELLABLE (1u << 0)
#define EMBLEMWEAVE_EVENT_FLAG_HOST_ONLY (1u << 1)

/* Capability bits of an emblemweave.events table. */
enum {
    EMBLEMWEAVE_EVENTS_CAP_CUSTOM_TYPES = 1u << 0,
    EMBLEMWEAVE_EVENTS_CAP_PRIORITY_ORDER = 1u << 1,
    EMBLEMWEAVE_EVENTS_CAP_FILTERS = 1u << 2,
    EMBLEMWEAVE_EVENTS_CAP_CANCELLATION = 1u << 3,
    EMBLEMWEAVE_EVENTS_CAP_REENTRANT_DISPATCH = 1u << 4
};

/* Payload of the host game events. Check size and version before reading further fields. */
typedef struct EmblemWeaveGameEvent {
    uint32_t size;      /* sizeof(EmblemWeaveGameEvent) */
    uint32_t version;   /* 1 */
    uint32_t mod_count; /* started mods at ready; initialized mods at shutdown */
    uint32_t reserved;
} EmblemWeaveGameEvent;

/* Payload of the host service events. */
typedef struct EmblemWeaveServiceEvent {
    uint32_t size;             /* sizeof(EmblemWeaveServiceEvent) */
    uint32_t version;          /* 1 */
    char name[EMBLEMWEAVE_NAME_CAP];
    char provider[EMBLEMWEAVE_ID_CAP];
    uint32_t service_version;
    uint32_t reserved;
} EmblemWeaveServiceEvent;

/* Event view passed to a listener or filter. It is valid only during the callback. The payload pointer is read-only
 * and valid only during dispatch; a listener that keeps data must copy it. A filter receives a const view. A handler
 * receives a mutable view but may only set cancelled (to 1, and only when flags contains
 * EMBLEMWEAVE_EVENT_FLAG_CANCELLABLE); it must not change any other field. Cancellation stops later listeners, and
 * emit returns 0. More than one listener may subscribe; they run by priority (higher first), then registration order.
 * A listener added during dispatch runs on the next dispatch; a listener removed during dispatch is skipped if it has
 * not run. Withdrawal does not wait for callbacks already running on another thread: a mod must not free a callback's
 * user data while that callback can still execute. */
typedef struct EmblemWeaveEventView {
    uint32_t size;             /* sizeof(EmblemWeaveEventView) */
    uint32_t version;          /* 1 */
    uint32_t type;             /* event type id */
    uint32_t flags;            /* event type flags */
    uint64_t sequence;         /* strictly increasing for each accepted emit, starting at 1 */
    const char* type_name;     /* canonical type name, host-owned during dispatch */
    const void* payload;       /* NULL when payload_size is 0 */
    uint32_t payload_size;
    uint32_t cancelled;        /* 0 on entry; set to 1 to cancel a cancellable event */
} EmblemWeaveEventView;

/* A filter returns nonzero to deliver the event to its handler. A handler returns nothing. Neither may throw across
 * the C ABI; the host catches C++ exceptions as a failure-isolation measure and continues with the next listener. */
typedef int (*EmblemWeaveEventFilterFn)(const EmblemWeaveEventView* event, void* user);
typedef void (*EmblemWeaveEventHandlerFn)(EmblemWeaveEventView* event, void* user);

typedef struct EmblemWeaveEventTypeInfo {
    uint32_t size;   /* sizeof(EmblemWeaveEventTypeInfo) */
    uint32_t version;/* 1 */
    uint32_t type;
    uint32_t flags;
    char name[EMBLEMWEAVE_NAME_CAP];
    char owner[EMBLEMWEAVE_ID_CAP]; /* "emblemweave" for a host type, otherwise the mod id that registered it */
} EmblemWeaveEventTypeInfo;

typedef struct EmblemWeaveEvents {
    uint32_t size;         /* sizeof(EmblemWeaveEvents) */
    uint32_t version;      /* 1 */
    uint32_t capabilities; /* EMBLEMWEAVE_EVENTS_CAP_* */
    uint32_t reserved;

    /* Registers a custom event type. `name` must be canonical (`owner.local`, lower-case). `flags` may contain
     * EMBLEMWEAVE_EVENT_FLAG_CANCELLABLE; other bits are refused. Returns the type id, or 0 on failure (invalid name,
     * duplicate name, or the owner is not active). The type is removed when its owner withdraws. The payload of a
     * custom event is caller-defined; its first two uint32_t fields should hold size and version for future growth. */
    uint32_t (*register_type)(const EmblemWeaveEvents* self, const char* name, uint32_t flags);

    /* Subscribes to `type`. `filter` may be NULL. Returns a nonzero subscription id, or 0 on failure. Any active mod
     * may subscribe to any active type, including host types. Subscriptions are owner-bound and are removed when the
     * owner withdraws. */
    uint32_t (*subscribe)(const EmblemWeaveEvents* self, uint32_t type, int32_t priority, EmblemWeaveEventFilterFn filter,
                          void* filter_user, EmblemWeaveEventHandlerFn handler, void* user);

    /* Removes a subscription owned by this mod. Returns 1 when removed, 0 when not found or not owned. Safe during
     * dispatch: a removed subscription is skipped if it has not run yet. */
    int (*unsubscribe)(const EmblemWeaveEvents* self, uint32_t subscription);

    /* Emits a custom event type owned by this mod. Host event types cannot be emitted here. `payload` may be NULL
     * when payload_size is 0; otherwise it must point to payload_size readable bytes for the duration of the call.
     * Returns 1 when dispatch completed, 0 when a listener cancelled the event, -1 on an invalid argument, unknown
     * type, or a type this mod does not own. Dispatch is synchronous on the calling thread. Reentrant emit is safe. */
    int (*emit)(const EmblemWeaveEvents* self, uint32_t type, const void* payload, uint32_t payload_size);

    /* Describes a type. Returns 1 on success, 0 when unknown or the output is NULL, undersized or has a bad version. */
    int (*type_info)(const EmblemWeaveEvents* self, uint32_t type, EmblemWeaveEventTypeInfo* out);

    /* Number of active listeners on a type, 0 when none or unknown. */
    uint32_t (*listener_count)(const EmblemWeaveEvents* self, uint32_t type);
} EmblemWeaveEvents;

/* ---- emblemweave.mods, version 1 ------------------------------------------------------------------------------ */

enum {
    EMBLEMWEAVE_MOD_STATE_LOADED = 1,   /* library loaded; nxmod_early (if any) has not declined */
    EMBLEMWEAVE_MOD_STATE_STARTED = 2,  /* nxmod_init returned 0 */
    EMBLEMWEAVE_MOD_STATE_DECLINED = 3, /* nxmod_early, nxmod_init, a requirement or a cycle stopped it */
    EMBLEMWEAVE_MOD_STATE_STOPPED = 4   /* play mode stopped and the mod withdrew */
};

enum {
    EMBLEMWEAVE_MOD_FLAG_DECLARED = 1u << 0,       /* id and version were set by declare() */
    EMBLEMWEAVE_MOD_FLAG_REQUIREMENTS = 1u << 1,   /* the mod registered at least one requirement */
    EMBLEMWEAVE_MOD_FLAG_OPTIONAL_MISSING = 1u << 2, /* an optional requirement is absent or too old */
    EMBLEMWEAVE_MOD_FLAG_IDENTITY_CONFLICT = 1u << 3 /* another mod used the same id */
};

/* Flags for require(). */
enum {
    EMBLEMWEAVE_DEP_OPTIONAL = 1u << 0
};

/* Capability bits of an emblemweave.mods table. */
enum {
    EMBLEMWEAVE_MODS_CAP_IDENTITY = 1u << 0,
    EMBLEMWEAVE_MODS_CAP_DISCOVERY = 1u << 1,
    EMBLEMWEAVE_MODS_CAP_REQUIREMENTS = 1u << 2,
    EMBLEMWEAVE_MODS_CAP_DEPENDENCY_ORDER = 1u << 3
};

/* Discovery record for one loaded code-mod library. If declare() was not called, id is derived from the mod folder's
 * leaf name (lower-case, non-id characters replaced by '-'); declared_version is 0 and DECLARED is clear. `folder` is
 * the absolute mod folder, truncated on a UTF-8 boundary if it does not fit. `reason` is the decline reason, empty
 * while loaded or started. */
typedef struct EmblemWeaveModInfo {
    uint32_t size;   /* sizeof(EmblemWeaveModInfo) */
    uint32_t version;/* 1 */
    uint32_t declared_version;
    uint32_t state;  /* EMBLEMWEAVE_MOD_STATE_* */
    uint32_t flags;  /* EMBLEMWEAVE_MOD_FLAG_* */
    int32_t early_rc;
    int32_t init_rc;
    uint32_t reserved;
    char id[EMBLEMWEAVE_ID_CAP];
    char name[EMBLEMWEAVE_NAME_CAP]; /* mod folder and library file, e.g. "Example/exefs/Example.so" */
    char folder[EMBLEMWEAVE_PATH_CAP];
    char reason[EMBLEMWEAVE_REASON_CAP];
} EmblemWeaveModInfo;

typedef struct EmblemWeaveMods {
    uint32_t size;
    uint32_t version;
    uint32_t capabilities;
    uint32_t reserved;

    /* Number of loaded code-mod libraries in load order (including declined and stopped ones still in this run). */
    uint32_t (*count)(const EmblemWeaveMods* self);

    /* Fills info for index [0, count()). Returns 1 on success, 0 for an invalid index or output, -1 for a stale
     * owner table. */
    int (*info)(const EmblemWeaveMods* self, uint32_t index, EmblemWeaveModInfo* out);

    /* Finds the first loaded library with this effective id. Returns 1 found, 0 not found or invalid output. */
    int (*find)(const EmblemWeaveMods* self, const char* id, EmblemWeaveModInfo* out);

    /* Declares this library's identity and version for dependency resolution. Call from nxmod_early (before
     * dependency resolution). Returns 1 on success, 0 when invalid, already declared, or called too late. */
    int (*declare)(const EmblemWeaveMods* self, const char* id, uint32_t version);

    /* Declares a requirement on a provider id with version >= min_version (0 accepts any version). Optimally call
     * from nxmod_early. flags may be 0 or EMBLEMWEAVE_DEP_OPTIONAL. Returns 1 on success, 0 when invalid, duplicate,
     * over the limit of 16 requirements, or called too late. After all early phases the host resolves requirements:
     * a missing or too-old required provider declines this mod with a reason; optional ones set OPTIONAL_MISSING.
     * Runnable mods start in dependency order (provider first), with load order as the tie-break. A cycle declines
     * the mods in and after it. Before a mod's nxmod_init runs, the host again checks that each required provider
     * started; a provider whose nxmod_init declined also declines its dependents. Duplicate declared ids decline the
     * declared mods; undeclared mods use a folder-leaf id and never fail for sharing it, though a requirement for an
     * ambiguous id is not satisfied. */
    int (*require)(const EmblemWeaveMods* self, const char* id, uint32_t min_version, uint32_t flags);
} EmblemWeaveMods;

/* ---- emblemweave.services, version 1 -------------------------------------------------------------------------- */

/* Capability bits of an emblemweave.services table. */
enum {
    EMBLEMWEAVE_SERVICES_CAP_VERSION_NEGOTIATION = 1u << 0,
    EMBLEMWEAVE_SERVICES_CAP_STALE_SAFE_HANDLES = 1u << 1,
    EMBLEMWEAVE_SERVICES_CAP_WITHDRAW = 1u << 2,
    EMBLEMWEAVE_SERVICES_CAP_EVENTS = 1u << 3
};

/* A published service table. It must start with uint32_t size and uint32_t version (like every named interface
 * table) and grow only at the end. It must stay immutable and readable for the whole run (for example static data
 * in the provider library, which the host does not unload), because table() can return it just before another
 * thread withdraws the service and a caller may still be using the pointer. Lookup by acquired handle answers NULL
 * once the provider withdraws or shuts down, which stops new uses; it is not a barrier for calls already in flight. */
typedef struct EmblemWeaveServiceInfo {
    uint32_t size;
    uint32_t version;
    uint32_t service_version;
    uint32_t flags; /* reserved, 0 */
    char name[EMBLEMWEAVE_NAME_CAP];
    char provider[EMBLEMWEAVE_ID_CAP];
} EmblemWeaveServiceInfo;

typedef struct EmblemWeaveServices {
    uint32_t size;
    uint32_t version;
    uint32_t capabilities;
    uint32_t reserved;

    /* Publishes `table` under canonical `name`. The table's own size and version are read; size must be at least 8
     * and version at least 1. Returns 1 on success, 0 on an invalid name/table, an active duplicate, or an inactive
     * owner. The service is owned by this mod and is withdrawn automatically at shutdown. Publishing emits
     * emblemweave.service.published. */
    uint32_t (*publish)(const EmblemWeaveServices* self, const char* name, const void* table);

    /* Withdraws a service owned by this mod. Returns 1 when withdrawn, 0 when unknown or owned by another mod.
     * Every handle to the service becomes stale (table() answers NULL) and emblemweave.service.withdrawn is emitted. */
    int (*withdraw)(const EmblemWeaveServices* self, const char* name);

    /* Acquires a handle to an active service. `version` is the version the caller was written for; 0 asks for any
     * version, and a service at a newer compatible (append-only) version answers an older request. A request newer
     * than the published table returns 0. Handles are owned by the acquiring mod and are released at shutdown. */
    uint64_t (*acquire)(const EmblemWeaveServices* self, const char* name, uint32_t version);

    /* Returns the service table for a handle owned by this mod, or NULL when the handle is invalid, released, not
     * owned by this mod, or its provider withdrew or shut down. Call this for every use; do not cache the pointer. */
    const void* (*table)(const EmblemWeaveServices* self, uint64_t handle);

    /* Releases a handle owned by this mod. Returns 1 when released, 0 for an unknown handle or another owner's. */
    int (*release)(const EmblemWeaveServices* self, uint64_t handle);

    /* Number of active services. */
    uint32_t (*count)(const EmblemWeaveServices* self);

    /* Fills info for index [0, count()) in publication order. Returns 1 on success, 0 invalid. */
    int (*info)(const EmblemWeaveServices* self, uint32_t index, EmblemWeaveServiceInfo* out);

    /* Advisory check: 1 when a service named `name` is active at version >= min_version (0 accepts any), else 0.
     * Use acquire/table for calls; a withdrawal between this check and acquire is handled by acquire returning 0. */
    int (*available)(const EmblemWeaveServices* self, const char* name, uint32_t min_version);
} EmblemWeaveServices;

/* ---- emblemweave.storage, version 1 --------------------------------------------------------------------------- */

/* Per-mod persistent key/value storage under <mod folder>/.emblemweave-storage/. Keys are lower-case
 * [a-z0-9][a-z0-9._-]{0,63}; files are stored as k_<key>.dat with a checksummed, length-checked binary record, a
 * last-known-good backup (k_<key>.bak) and an atomic replace through a temporary file. The store is separate from the
 * game's saves and from other mods' stores. A schema_version is any caller-defined uint32_t; the mod checks it on
 * read and writes a migrated record with a new version when needed. */
enum {
    EMBLEMWEAVE_STORAGE_OK = 1,
    EMBLEMWEAVE_STORAGE_NOT_FOUND = 0,
    EMBLEMWEAVE_STORAGE_ERR_ARGUMENT = -1,
    EMBLEMWEAVE_STORAGE_ERR_IO = -2,
    EMBLEMWEAVE_STORAGE_ERR_CORRUPT = -3,
    EMBLEMWEAVE_STORAGE_ERR_BUFFER = -4,
    EMBLEMWEAVE_STORAGE_ERR_TOO_LARGE = -5,
    EMBLEMWEAVE_STORAGE_ERR_STALE = -6
};

enum {
    EMBLEMWEAVE_STORAGE_MAX_PAYLOAD = 16 * 1024 * 1024,
    EMBLEMWEAVE_STORAGE_KEY_CAP = 64
};

enum {
    EMBLEMWEAVE_STORAGE_INFO_MAIN_EXISTS = 1u << 0,
    EMBLEMWEAVE_STORAGE_INFO_MAIN_VALID = 1u << 1,
    EMBLEMWEAVE_STORAGE_INFO_BACKUP_EXISTS = 1u << 2,
    EMBLEMWEAVE_STORAGE_INFO_BACKUP_VALID = 1u << 3
};

/* Capability bits of an emblemweave.storage table. */
enum {
    EMBLEMWEAVE_STORAGE_CAP_SCHEMA_VERSION = 1u << 0,
    EMBLEMWEAVE_STORAGE_CAP_ATOMIC_WRITE = 1u << 1,
    EMBLEMWEAVE_STORAGE_CAP_BACKUP = 1u << 2,
    EMBLEMWEAVE_STORAGE_CAP_CORRUPTION_CHECK = 1u << 3
};

typedef struct EmblemWeaveStorageInfo {
    uint32_t size;
    uint32_t version;
    uint32_t schema_version; /* from a valid main record, else a valid backup, else 0 */
    uint32_t payload_size;
    uint32_t flags;          /* EMBLEMWEAVE_STORAGE_INFO_* */
    uint32_t reserved;
} EmblemWeaveStorageInfo;

typedef struct EmblemWeaveStorage {
    uint32_t size;
    uint32_t version;
    uint32_t capabilities;
    uint32_t reserved;

    /* Atomically replaces `key` with `size` bytes of `data` (NULL allowed when size is 0) tagged with schema_version.
     * If a valid previous record exists it is copied to the backup before the replacement. Returns
     * EMBLEMWEAVE_STORAGE_OK or a negative error code. */
    int (*write)(const EmblemWeaveStorage* self, const char* key, uint32_t schema_version, const void* data,
                 uint32_t size);

    /* Reads a record. On EMBLEMWEAVE_STORAGE_OK, *schema_version (when non-NULL) and *payload_size (when non-NULL) are
     * set and the payload is copied to buf. With buf == NULL and cap == 0 the call is a metadata query and copies
     * nothing. If cap is smaller than the payload, *payload_size is still set and ERR_BUFFER is returned. Returns
     * NOT_FOUND when main is absent, ERR_CORRUPT when it fails its checksum/header checks, or another negative code. */
    int (*read)(const EmblemWeaveStorage* self, const char* key, uint32_t* schema_version, void* buf, uint32_t cap,
                uint32_t* payload_size);

    /* Deletes main, backup and temporary files for key. Returns 1 when anything was removed, 0 when nothing existed,
     * or a negative error code. */
    int (*remove)(const EmblemWeaveStorage* self, const char* key);

    /* 1 when a main record file exists, 0 when it does not. Use info() to tell whether it is valid. */
    int (*exists)(const EmblemWeaveStorage* self, const char* key);

    /* Describes a key without copying its payload. Returns 1 when either main or backup exists (see flags for
     * validity and schema_version/payload_size from the valid one), 0 when neither exists, or a negative error. */
    int (*info)(const EmblemWeaveStorage* self, const char* key, EmblemWeaveStorageInfo* out);

    /* Recovery: when main is missing or corrupt and a valid backup exists, atomically copies backup to main and
     * returns 1. Returns 0 when main is already valid or neither file exists, and a negative code when main is corrupt
     * with no valid backup, or on I/O/argument/stale-owner errors. */
    int (*recover)(const EmblemWeaveStorage* self, const char* key);
} EmblemWeaveStorage;

#ifdef __cplusplus
}
#endif

#endif /* NXRT_MOD_EMBLEMWEAVE_H */
