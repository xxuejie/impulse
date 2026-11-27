/*
 * impulse/sdk: imp_abi.h — the C ABI between a deterministic game core
 * (.so / guest ELF) and its host (engine server plugin, native runner,
 * zkVM verifier guest).
 *
 * A game core implements these entry points over its own opaque state.
 * Engine-specific plugin packages (sdk/unity, later sdk/<engine>) bind to
 * this header and nothing else; the game logic itself lives in the game
 * repo, built together with impulse's
 * SDK into one artifact per target:
 *
 *   lib<game>_core.so   native, loaded by the game server (P/Invoke etc.)
 *   <game>_core_native  native test binary (determinism self-checks)
 *   <game>_core         OpenVM guest ELF (execute / prove / verify)
 *
 * ABI rules:
 *   - plain C, opaque handle, no engine types, no allocations cross the
 *     boundary except into caller-provided buffers
 *   - all methods are pure functions of (instance state, arguments):
 *     the SAME sequence of calls with the SAME bytes must land on the
 *     same internal state on every platform (x86-64, rv32im_zfinx)
 *   - integers and caller-owned byte buffers only; endianness of
 *     serialized blobs is little-endian (x86-64 and RISC-V both are)
 *   - every method returns IMP_OK (0) or a negative IMP_ERR_* code
 */

#ifndef IMP_ABI_H
#define IMP_ABI_H

#include <stdint.h>

/* Export marker: cores are built with -fvisibility=hidden (matching the
 * Jolt library flags) so the ABI surface must be exported explicitly.
 * Harmless in static/test builds. */
#if defined(_WIN32)
	#define IMP_API
#else
	#define IMP_API __attribute__((visibility("default")))
#endif

#ifdef __cplusplus
extern "C" {
#endif

/* Version of this ABI surface. Bump on any breaking change and whenever
 * an entry point is added (a host built against the new header must refuse
 * a core that lacks it); hosts check imp_abi_version() and refuse to load
 * mismatches. */
#define IMP_ABI_VERSION 2

/* Error codes. */
#define IMP_OK                0
#define IMP_ERR_ARG         (-1)   /* null handle / bad argument        */
#define IMP_ERR_STATE       (-2)   /* call order violation              */
#define IMP_ERR_OVERFLOW    (-3)   /* output buffer too small           */
#define IMP_ERR_FORMAT      (-4)   /* malformed config / session bytes  */
#define IMP_ERR_UNSUPPORTED (-5)   /* unknown version / game id         */

/* Opaque core instance: one simulated match/session. */
typedef struct imp_instance imp_instance;

/* -------------------------------------------------------------------------
 * Lifecycle
 * ---------------------------------------------------------------------- */

/* Returns the IMP_ABI_VERSION this core was built against. */
IMP_API uint32_t imp_abi_version(void);

/* Game identifier of this core (allocated by the game; IMP_GAME_NONE is
 * invalid). Games keep their id registry in their own headers.
 * Lets a host verify it loaded the right .so before calling imp_create. */
IMP_API uint32_t imp_game_id(void);

/* Human-readable core name + version, e.g. "mygame-core 1.2.0".
 * Returns the pointer (static storage); never null. */
IMP_API const char *imp_core_version_string(void);

/* Create an instance from a game-specific config blob (little-endian,
 * game-defined layout, described by the game's own headers).
 * The instance starts at tick 0 in its initial state; imp_initial_hash()
 * is immediately available. Config bytes are copied. */
IMP_API imp_instance *imp_create(const void *game_config, uint32_t game_config_size);

IMP_API void imp_destroy(imp_instance *instance);

/* -------------------------------------------------------------------------
 * Simulation (authoritative stepping)
 * ---------------------------------------------------------------------- */

/* Queue one player command for one tick. Commands may be pushed ahead of
 * time or just-in-time; at most one per (tick, player). Re-pushing an
 * already-consumed tick is IMP_ERR_STATE. cmd_size is game-defined
 * (at most 8 bytes, so the session envelope can record it). Bytes are
 * copied. */
IMP_API int32_t imp_push_cmd(imp_instance *instance, uint32_t tick, uint32_t player,
                            const void *cmd, uint32_t cmd_size);

/* Advance the simulation to `to_tick` (inclusive), consuming queued
 * commands. Ticks without a queued command repeat the player's last
 * command (missing-input policy; see the game's design doc). Cannot run
 * backwards; running past match end is a no-op (state stays frozen). */
IMP_API int32_t imp_advance(imp_instance *instance, uint32_t to_tick);

/* Current tick the instance has advanced to. */
IMP_API uint32_t imp_tick(imp_instance *instance);

/* -------------------------------------------------------------------------
 * State & outcome
 * ---------------------------------------------------------------------- */

/* Outcome / phase code. Game-defined values >= 0; the envelope only
 * requires: 0 = match still running. */
IMP_API int32_t imp_outcome(imp_instance *instance);

/* The game's state hash over the full deterministic state at the
 * current tick; 32 bytes, out must have room for them. Games hash with
 * impulse_keccak256 (sdk/imp_hash.h) so a chain can recompute it with the
 * EVM keccak256 opcode. Matches the hash the VM replay must reproduce
 * bit-for-bit. */
IMP_API int32_t imp_state_hash(imp_instance *instance, uint8_t out[32]);

/* State hash of the initial state (tick 0, before any command), by the
 * same function as imp_state_hash. Constant for the lifetime of an
 * instance; recorded in the session envelope. */
IMP_API int32_t imp_initial_hash(imp_instance *instance, uint8_t out[32]);

/* Serialize the render-relevant state (positions, velocities, look,
 * HP, attack phase — whatever the engine needs to draw/interpolate) into
 * a caller buffer. Game-defined layout, little-endian. Returns the
 * number of bytes written, or IMP_ERR_OVERFLOW (with *out_size set to
 * the required size) when cap is too small. NOT part of the state hash
 * contract unless the game says so. */
IMP_API int32_t imp_state_blob(imp_instance *instance, void *out, uint32_t cap,
                              uint32_t *out_size);

/* -------------------------------------------------------------------------
 * Session (record / replay)
 * ---------------------------------------------------------------------- */

/* Serialize the full session so far: impulse session envelope
 * (sdk/imp_session.h) + game config + every accepted command, in push
 * order (the replay side sorts by tick). final_hash is left zero unless
 * the match is over. Same overflow convention as imp_state_blob. */
IMP_API int32_t imp_serialize_session(imp_instance *instance, void *out,
                                    uint32_t cap, uint32_t *out_size);

/* Rebuild a session from serialized bytes (same layout imp_serialize_session
 * writes, e.g. produced by a Unity recorder on the server). Replays every
 * command deterministically and returns the instance advanced to the
 * session's last tick. The claimed final hash in the envelope is checked
 * only if non-zero and the match is over; a mismatch is IMP_ERR_FORMAT.
 * This is the single entry the zkVM verifier guest uses. */
IMP_API imp_instance *imp_load_session(const void *bytes, uint32_t size);

/* -------------------------------------------------------------------------
 * State snapshot (client-side prediction)
 * ---------------------------------------------------------------------- */

/* Serialize the game-defined state needed to continue the simulation
 * bit-identically from the instance's current tick — for a client that
 * restores to an authoritative snapshot and replays its own pending
 * inputs. Game-defined layout, little-endian. Same overflow convention as
 * imp_state_blob. */
IMP_API int32_t imp_save_state(imp_instance *instance, void *out, uint32_t cap,
                               uint32_t *out_size);

/* Re-seed the instance from imp_save_state bytes: it continues from the
 * snapshot's tick, its command bookkeeping restarts there (the next
 * imp_push_cmd must be for a later tick) and its recorded session is
 * discarded (imp_serialize_session fails with IMP_ERR_STATE afterwards).
 * IMP_ERR_FORMAT on bytes that are not a snapshot of the same game config;
 * the simulation state is then undefined. */
IMP_API int32_t imp_restore_state(imp_instance *instance, const void *bytes,
                                  uint32_t size);

#ifdef __cplusplus
} /* extern "C" */
#endif

#endif /* IMP_ABI_H */
