/*
 * impulse/sdk: imp_session.h — the session envelope, the on-disk / on-wire
 * record that makes a gameplay session replayable and provable.
 *
 * Layout (little-endian, packed):
 *
 *   +0   ImpSessionEnvelope         fixed header, magic "IMPSESV2"
 *   +64  game config blob           game-defined
 *   ..   ImpSessionCmd[num_cmds]    fixed 16-byte command records
 *
 * Native run writes it (recorder), the zkVM verifier guest reads it
 * (imp_load_session), and the host runner streams it on the OpenVM input
 * stream. The envelope is game-agnostic: game_id selects the core,
 * game_header_size bounds the config blob, commands are opaque 8-byte
 * payloads.
 *
 * Determinism note: floats never appear in the envelope except inside the
 * game config blob, whose bytes are fixed when the match is created.
 */

#ifndef IMP_SESSION_H
#define IMP_SESSION_H

#include <stdint.h>
#include <string.h>

#define IMP_SESSION_V2_MAGIC "IMPSESV2"
#define IMP_SESSION_VERSION 2

/* Game id registry. 0 is invalid; games allocate their own ids in their
 * own headers (one id per game, stable across versions). */
#define IMP_GAME_NONE 0

#pragma pack(push, 4)
typedef struct ImpSessionEnvelope
{
	char        magic[8];           /* IMP_SESSION_V2_MAGIC              */
	uint16_t    version;            /* IMP_SESSION_VERSION               */
	uint16_t    game_id;            /* IMP_GAME_*                        */
	uint32_t    tick_rate;          /* ticks per second                 */
	uint32_t    total_ticks;        /* ticks the match ran               */
	uint32_t    num_cmds;           /* command records following         */
	uint32_t    game_header_size;   /* config blob size in bytes         */
	uint32_t    reserved;           /* zero                              */
	uint8_t     initial_hash[32];   /* imp_initial_hash                  */
	uint8_t     final_hash[32];     /* imp_state_hash at match end, else 0 */
} ImpSessionEnvelope;

typedef struct ImpSessionCmd
{
	uint32_t    tick;               /* 1-based tick the command applied at */
	uint8_t     player;             /* 0..num_players-1                    */
	uint8_t     pad[3];             /* zero                                */
	uint8_t     cmd[8];             /* game-defined payload, <= 8 bytes   */
} ImpSessionCmd;
#pragma pack(pop)

/* --- little helpers (host + guest share them) ------------------------- */

static inline int imp_session_check_envelope(const ImpSessionEnvelope *e)
{
	if (memcmp(e->magic, IMP_SESSION_V2_MAGIC, 8) != 0)
		return 0;
	if (e->version != IMP_SESSION_VERSION)
		return 0;
	return 1;
}

static inline size_t imp_session_total_size(const ImpSessionEnvelope *e)
{
	return sizeof(ImpSessionEnvelope) + (size_t)e->game_header_size
		+ (size_t)e->num_cmds * sizeof(ImpSessionCmd);
}

#endif /* IMP_SESSION_H */
