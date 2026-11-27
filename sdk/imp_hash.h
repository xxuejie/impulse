// impulse/sdk: the hash for deterministic state hashing, header-only so the
// native .so, the guest ELF and engine plugins all hash identically.
//
//   impulse_keccak256  Keccak-256 with the original Keccak padding (0x01 .. 0x80),
//                     the hash Ethereum calls keccak256 and recomputes with an EVM
//                     opcode: the one game state hashes use, so a chain can check
//                     a session's claims without a second hash in the protocol.
//                     NOT NIST SHA3-256, whose padding byte differs.
//
// The first-party demos keep their own SHA-256 (demo/sha256.h); a game that
// needs another hash (a BLAKE, say) adds it here, next to this one.
//
// Compact public-domain-style implementation of integer arithmetic only;
// only ever applied to small state blobs (< a few KiB).

#pragma once

#include <stdint.h>
#include <string.h>

// ---------------------------------------------------------------------------
// Keccak-256: sponge with rate 1088 bits (136 bytes), capacity 512,
// Keccak-f[1600] with 24 rounds, multi-rate padding 0x01 ... 0x80.
// Lanes are loaded and stored byte by byte (little-endian), so the code
// assumes nothing about alignment or the host's byte order.
// ---------------------------------------------------------------------------

static const uint64_t impulse_keccak_rc[24] =
{
	0x0000000000000001ULL, 0x0000000000008082ULL, 0x800000000000808aULL, 0x8000000080008000ULL,
	0x000000000000808bULL, 0x0000000080000001ULL, 0x8000000080008081ULL, 0x8000000000008009ULL,
	0x000000000000008aULL, 0x0000000000000088ULL, 0x0000000080008009ULL, 0x000000008000000aULL,
	0x000000008000808bULL, 0x800000000000008bULL, 0x8000000000008089ULL, 0x8000000000008003ULL,
	0x8000000000008002ULL, 0x8000000000000080ULL, 0x000000000000800aULL, 0x800000008000000aULL,
	0x8000000080008081ULL, 0x8000000000008080ULL, 0x0000000080000001ULL, 0x8000000080008008ULL
};

// Rho offsets by lane index x + 5 * y.
static const unsigned char impulse_keccak_rho[25] =
{
	 0,  1, 62, 28, 27,
	36, 44,  6, 55, 20,
	 3, 10, 43, 25, 39,
	41, 45, 15, 21,  8,
	18,  2, 61, 56, 14
};

static inline uint64_t impulse_keccak_rotl(uint64_t x, unsigned n)
{
	return n == 0 ? x : (x << n) | (x >> (64 - n));
}

static inline void impulse_keccak_f(uint64_t a[25])
{
	for (int round = 0; round < 24; ++round)
	{
		// theta
		uint64_t c[5];
		for (int x = 0; x < 5; ++x)
			c[x] = a[x] ^ a[x + 5] ^ a[x + 10] ^ a[x + 15] ^ a[x + 20];
		for (int x = 0; x < 5; ++x)
		{
			uint64_t d = c[(x + 4) % 5] ^ impulse_keccak_rotl(c[(x + 1) % 5], 1);
			for (int y = 0; y < 5; ++y)
				a[x + 5 * y] ^= d;
		}
		// rho + pi: B[y][(2x + 3y) mod 5] = rot(A[x][y], r[x][y])
		uint64_t b[25];
		for (int x = 0; x < 5; ++x)
			for (int y = 0; y < 5; ++y)
				b[y + 5 * ((2 * x + 3 * y) % 5)] = impulse_keccak_rotl(a[x + 5 * y], impulse_keccak_rho[x + 5 * y]);
		// chi
		for (int y = 0; y < 25; y += 5)
			for (int x = 0; x < 5; ++x)
				a[x + y] = b[x + y] ^ (~b[(x + 1) % 5 + y] & b[(x + 2) % 5 + y]);
		// iota
		a[0] ^= impulse_keccak_rc[round];
	}
}

static inline void impulse_keccak_absorb(uint64_t a[25], const unsigned char *block)
{
	for (int i = 0; i < 17; ++i) // 136-byte rate = 17 lanes
	{
		uint64_t lane = 0;
		for (int j = 0; j < 8; ++j)
			lane |= (uint64_t)block[i * 8 + j] << (8 * j);
		a[i] ^= lane;
	}
	impulse_keccak_f(a);
}

static inline void impulse_keccak256(const unsigned char *data, size_t len, unsigned char out[32])
{
	uint64_t a[25];
	for (int i = 0; i < 25; ++i)
		a[i] = 0;

	const size_t rate = 136;
	size_t full = len / rate;
	for (size_t i = 0; i < full; ++i)
		impulse_keccak_absorb(a, data + i * rate);

	// Original Keccak padding: 0x01 after the message, zeros, and 0x80 in the
	// last byte of the block (both in one byte when the message fills the block
	// but for its last byte).
	unsigned char block[136];
	size_t rem = len - full * rate;
	memcpy(block, data + full * rate, rem);
	memset(block + rem, 0, rate - rem);
	block[rem] ^= 0x01;
	block[rate - 1] ^= 0x80;
	impulse_keccak_absorb(a, block);

	for (int i = 0; i < 4; ++i)
		for (int j = 0; j < 8; ++j)
			out[i * 8 + j] = (unsigned char)(a[i] >> (8 * j));
}

// Checks the implementation against the canonical Keccak-256 vectors (the empty
// string and "abc"). Returns 1 when both match. Every build target runs this once
// before trusting a hash: the native test binary, and the guest as its first check.
static inline int impulse_keccak256_selftest(void)
{
	static const unsigned char kEmpty[32] =
	{
		0xc5, 0xd2, 0x46, 0x01, 0x86, 0xf7, 0x23, 0x3c, 0x92, 0x7e, 0x7d, 0xb2, 0xdc, 0xc7, 0x03, 0xc0,
		0xe5, 0x00, 0xb6, 0x53, 0xca, 0x82, 0x27, 0x3b, 0x7b, 0xfa, 0xd8, 0x04, 0x5d, 0x85, 0xa4, 0x70
	};
	static const unsigned char kAbc[32] =
	{
		0x4e, 0x03, 0x65, 0x7a, 0xea, 0x45, 0xa9, 0x4f, 0xc7, 0xd4, 0x7b, 0xa8, 0x26, 0xc8, 0xd6, 0x67,
		0xc0, 0xd1, 0xe6, 0xe3, 0x3a, 0x64, 0xa0, 0x36, 0xec, 0x44, 0xf5, 0x8f, 0xa1, 0x2d, 0x6c, 0x45
	};
	unsigned char h[32];
	impulse_keccak256((const unsigned char *)"", 0, h);
	if (memcmp(h, kEmpty, 32) != 0)
		return 0;
	impulse_keccak256((const unsigned char *)"abc", 3, h);
	return memcmp(h, kAbc, 32) == 0;
}
