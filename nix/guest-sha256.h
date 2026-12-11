#include <stdint.h>
#include <stddef.h>
#include <string.h>

#define MOUNT_SHA256_BYTES 32
#define MOUNT_SHA256_HEX_BYTES (MOUNT_SHA256_BYTES * 2)
#define MOUNT_SHA256_BLOCK_BYTES 64
#define MOUNT_SHA256_LENGTH_BYTES 8

struct mount_sha256_state {
    uint32_t words[MOUNT_SHA256_BYTES / sizeof(uint32_t)];
    uint8_t block[MOUNT_SHA256_BLOCK_BYTES];
    size_t buffered;
    uint64_t length;
};

static uint32_t mount_rotate(uint32_t value, unsigned shift)
{
    return (value >> shift) | (value << (32 - shift));
}

static void mount_sha256_block(struct mount_sha256_state *hash)
{
    static const uint32_t constants[64] = {
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1,
        0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
        0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
        0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
        0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2
    };
    uint32_t *state = hash->words;
    const uint8_t *block = hash->block;
    uint32_t words[64];
    for (size_t index = 0; index < 16; index++) {
        size_t offset = index * 4;
        words[index] = ((uint32_t)block[offset] << 24)
            | ((uint32_t)block[offset + 1] << 16)
            | ((uint32_t)block[offset + 2] << 8) | block[offset + 3];
    }
    for (size_t index = 16; index < 64; index++) {
        uint32_t a = words[index - 15], b = words[index - 2];
        words[index] = words[index - 16]
            + (mount_rotate(a, 7) ^ mount_rotate(a, 18) ^ (a >> 3))
            + words[index - 7]
            + (mount_rotate(b, 17) ^ mount_rotate(b, 19) ^ (b >> 10));
    }
    uint32_t a = state[0], b = state[1], c = state[2], d = state[3];
    uint32_t e = state[4], f = state[5], g = state[6], h = state[7];
    for (size_t index = 0; index < 64; index++) {
        uint32_t choose = (e & f) ^ (~e & g);
        uint32_t majority = (a & b) ^ (a & c) ^ (b & c);
        uint32_t first = h + (mount_rotate(e, 6) ^ mount_rotate(e, 11)
            ^ mount_rotate(e, 25)) + choose + constants[index] + words[index];
        uint32_t second = (mount_rotate(a, 2) ^ mount_rotate(a, 13)
            ^ mount_rotate(a, 22)) + majority;
        h = g; g = f; f = e; e = d + first;
        d = c; c = b; b = a; a = first + second;
    }
    uint32_t round[8] = { a, b, c, d, e, f, g, h };
    for (size_t index = 0; index < 8; index++) { state[index] += round[index]; }
}

static void mount_sha256_init(struct mount_sha256_state *hash)
{
    *hash = (struct mount_sha256_state) {
        .words = {
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
            0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19
        }
    };
}

static void mount_sha256_update(struct mount_sha256_state *hash,
    const uint8_t *input, size_t length)
{
    hash->length += (uint64_t)length;
    while (length > 0) {
        size_t available = sizeof(hash->block) - hash->buffered;
        size_t copied = length < available ? length : available;
        memcpy(hash->block + hash->buffered, input, copied);
        hash->buffered += copied;
        input += copied;
        length -= copied;
        if (hash->buffered == sizeof(hash->block)) {
            mount_sha256_block(hash);
            hash->buffered = 0;
        }
    }
}

static void mount_sha256_finish(struct mount_sha256_state *hash,
    uint8_t digest[MOUNT_SHA256_BYTES])
{
    size_t payload_bytes = sizeof(hash->block) - MOUNT_SHA256_LENGTH_BYTES;
    hash->block[hash->buffered++] = 0x80;
    if (hash->buffered > payload_bytes) {
        memset(hash->block + hash->buffered, 0, sizeof(hash->block) - hash->buffered);
        mount_sha256_block(hash);
        hash->buffered = 0;
    }
    memset(hash->block + hash->buffered, 0, payload_bytes - hash->buffered);
    for (size_t index = 0; index < MOUNT_SHA256_LENGTH_BYTES; index++) {
        unsigned shift = (unsigned)((MOUNT_SHA256_LENGTH_BYTES - 1 - index) * 8);
        hash->block[payload_bytes + index] = (uint8_t)((hash->length * 8) >> shift);
    }
    mount_sha256_block(hash);
    const uint32_t *state = hash->words;
    for (size_t index = 0; index < 8; index++) {
        digest[index * 4] = (uint8_t)(state[index] >> 24);
        digest[index * 4 + 1] = (uint8_t)(state[index] >> 16);
        digest[index * 4 + 2] = (uint8_t)(state[index] >> 8);
        digest[index * 4 + 3] = (uint8_t)state[index];
    }
}

static void mount_sha256(const uint8_t *input, size_t length, uint8_t digest[MOUNT_SHA256_BYTES])
{
    struct mount_sha256_state hash;
    mount_sha256_init(&hash);
    mount_sha256_update(&hash, input, length);
    mount_sha256_finish(&hash, digest);
}
