#ifndef TRAM8_SYSEX_H
#define TRAM8_SYSEX_H

#ifdef __cplusplus
extern "C" {
#endif

#include <stdint.h>

/*
 * tram8+ SysEx protocol
 *
 * Header: F0 7D <command>
 *   7D = non-commercial/educational manufacturer ID
 *
 * State frames (GL = gate bits 0-6, GH = gate bit 7):
 *   F0 7D 10 GL GH F7                     gates only (6 bytes)
 *   F0 7D 10 GL GH D0..D7 F7              coarse DACs (14 bytes)
 *   F0 7D 11 GL D0..D7 L0..L5 F7          full DACs (19 bytes)
 *
 * D0..D7 carry the top seven bits of each 12-bit DAC value. L0..L5 carry
 * the low five bits of each value packed LSB-first. In the 19-byte frame,
 * bit 5 of L5 carries gate 8 and bit 6 is reserved (zero).
 *
 * Target frames:
 *   F0 7D 2n F7       set gate n
 *   F0 7D 3n F7       clear gate n
 *   F0 7D 4n D F7     coarse DAC n
 *   F0 7D 5n H L F7   full DAC n
 */

#define TRAM8_SYSEX_START 0xF0
#define TRAM8_SYSEX_END 0xF7
#define TRAM8_MANUFACTURER_ID 0x7D
#define TRAM8_CMD_STATE 0x10
#define TRAM8_CMD_STATE_FULL 0x11
#define TRAM8_CMD_GATE_SET_BASE 0x20
#define TRAM8_CMD_GATE_CLEAR_BASE 0x30
#define TRAM8_CMD_DAC_COARSE_BASE 0x40
#define TRAM8_CMD_DAC_FULL_BASE 0x50

#define TRAM8_NUM_GATES 8
#define TRAM8_DAC_BITS 12
#define TRAM8_DAC_MAX ((1 << TRAM8_DAC_BITS) - 1)

#define TRAM8_LEN_GATE_TARGET 4
#define TRAM8_LEN_DAC_COARSE_TARGET 5
#define TRAM8_LEN_DAC_FULL_TARGET 6
#define TRAM8_LEN_GATES 6
#define TRAM8_LEN_COARSE 14
#define TRAM8_LEN_FULL 19
#define TRAM8_HEADER_LEN 3
#define TRAM8_FULL_DAC_OFFSET (TRAM8_HEADER_LEN + 1)
#define TRAM8_COARSE_DAC_OFFSET (TRAM8_HEADER_LEN + 2)

typedef enum { TRAM8_FORM_GATES, TRAM8_FORM_COARSE, TRAM8_FORM_FULL } tram8_form_t;

static inline uint8_t
tram8_pack(uint8_t* buf, uint8_t gate_mask, const uint16_t dac[8], tram8_form_t form) {
  buf[0] = TRAM8_SYSEX_START;
  buf[1] = TRAM8_MANUFACTURER_ID;
  buf[2] = form == TRAM8_FORM_FULL ? TRAM8_CMD_STATE_FULL : TRAM8_CMD_STATE;
  buf[3] = gate_mask & 0x7F;

  uint8_t pos = 4;
  if (form != TRAM8_FORM_FULL)
    buf[pos++] = gate_mask >> 7;

  if (form == TRAM8_FORM_GATES) {
    buf[pos] = TRAM8_SYSEX_END;
    return pos + 1;
  }

  for (uint8_t i = 0; i < TRAM8_NUM_GATES; i++)
    buf[pos++] = (uint8_t)((dac[i] >> 5) & 0x7F);

  if (form == TRAM8_FORM_COARSE) {
    buf[pos] = TRAM8_SYSEX_END;
    return pos + 1;
  }

  uint16_t acc = 0;
  uint8_t bits = 0;

  for (uint8_t i = 0; i < TRAM8_NUM_GATES; i++) {
    acc |= (uint16_t)(dac[i] & 0x1F) << bits;
    bits += 5;
    if (bits >= 7) {
      buf[pos++] = (uint8_t)(acc & 0x7F);
      acc >>= 7;
      bits -= 7;
    }
  }
  buf[pos++] = (uint8_t)(acc | ((gate_mask & 0x80) >> 2));

  buf[pos] = TRAM8_SYSEX_END;
  return pos + 1;
}

static inline uint8_t tram8_pack_gate_target(uint8_t* buf, uint8_t gate, uint8_t state) {
  if (gate >= TRAM8_NUM_GATES)
    return 0;
  buf[0] = TRAM8_SYSEX_START;
  buf[1] = TRAM8_MANUFACTURER_ID;
  buf[2] = (state ? TRAM8_CMD_GATE_SET_BASE : TRAM8_CMD_GATE_CLEAR_BASE) | gate;
  buf[3] = TRAM8_SYSEX_END;
  return TRAM8_LEN_GATE_TARGET;
}

static inline uint8_t tram8_pack_dac_coarse_target(uint8_t* buf, uint8_t channel, uint16_t value) {
  if (channel >= TRAM8_NUM_GATES)
    return 0;
  buf[0] = TRAM8_SYSEX_START;
  buf[1] = TRAM8_MANUFACTURER_ID;
  buf[2] = TRAM8_CMD_DAC_COARSE_BASE | channel;
  buf[3] = (uint8_t)((value >> 5) & 0x7F);
  buf[4] = TRAM8_SYSEX_END;
  return TRAM8_LEN_DAC_COARSE_TARGET;
}

static inline uint8_t tram8_pack_dac_full_target(uint8_t* buf, uint8_t channel, uint16_t value) {
  if (channel >= TRAM8_NUM_GATES)
    return 0;
  buf[0] = TRAM8_SYSEX_START;
  buf[1] = TRAM8_MANUFACTURER_ID;
  buf[2] = TRAM8_CMD_DAC_FULL_BASE | channel;
  buf[3] = (uint8_t)((value >> 5) & 0x7F);
  buf[4] = (uint8_t)(value & 0x1F);
  buf[5] = TRAM8_SYSEX_END;
  return TRAM8_LEN_DAC_FULL_TARGET;
}

typedef struct {
  uint16_t acc;
  uint8_t bits;
  uint8_t channel;
} tram8_dac_decoder_t;

// One incoming byte completes at most two channels.
static inline void
tram8_decode_byte(tram8_dac_decoder_t* decoder, const uint8_t* buf, uint8_t pos, uint16_t* values) {
  if (pos < TRAM8_COARSE_DAC_OFFSET || buf[1] != TRAM8_MANUFACTURER_ID)
    return;
  if (buf[2] == TRAM8_CMD_STATE && pos < TRAM8_LEN_COARSE - 1) {
    *values = (uint16_t)(buf[pos] & 0x7F) << 5;
    decoder->channel++;
    return;
  }
  if (buf[2] != TRAM8_CMD_STATE_FULL || pos < TRAM8_FULL_DAC_OFFSET + TRAM8_NUM_GATES)
    return;

  decoder->acc |= (uint16_t)(buf[pos] & 0x7F) << decoder->bits;
  decoder->bits += 7;
  while (decoder->bits >= 5 && decoder->channel < TRAM8_NUM_GATES) {
    uint8_t i = decoder->channel++;
    *values++ = ((uint16_t)(buf[TRAM8_FULL_DAC_OFFSET + i] & 0x7F) << 5) | (decoder->acc & 0x1F);
    decoder->acc >>= 5;
    decoder->bits -= 5;
  }
}

static inline int
tram8_parse_header(const uint8_t* buf, uint8_t len, uint8_t* gate_mask, tram8_form_t* form) {
  if (len < TRAM8_LEN_GATES)
    return -1;
  if (buf[0] != TRAM8_SYSEX_START)
    return -1;
  if (buf[1] != TRAM8_MANUFACTURER_ID)
    return -1;
  const uint8_t packed_full = buf[2] == TRAM8_CMD_STATE_FULL;
  if (packed_full) {
    if (len != TRAM8_LEN_FULL || (buf[TRAM8_LEN_FULL - 2] & 0x40))
      return -1;
  } else if (buf[2] != TRAM8_CMD_STATE || (len != TRAM8_LEN_GATES && len != TRAM8_LEN_COARSE)) {
    return -1;
  }
  if (buf[len - 1] != TRAM8_SYSEX_END)
    return -1;

  const uint8_t gate_hi = packed_full ? ((buf[TRAM8_LEN_FULL - 2] >> 5) & 1) : (buf[4] & 1);
  *gate_mask = (buf[3] & 0x7F) | (gate_hi << 7);

  *form = len == TRAM8_LEN_GATES    ? TRAM8_FORM_GATES
          : len == TRAM8_LEN_COARSE ? TRAM8_FORM_COARSE
                                    : TRAM8_FORM_FULL;
  return 0;
}

static inline int tram8_parse(
    const uint8_t* buf, uint8_t len, uint8_t* gate_mask, uint16_t dac[8], tram8_form_t* form) {
  if (tram8_parse_header(buf, len, gate_mask, form) != 0)
    return -1;

  tram8_dac_decoder_t decoder = {0};
  for (uint8_t pos = TRAM8_COARSE_DAC_OFFSET; pos < len - 1; ++pos)
    tram8_decode_byte(&decoder, buf, pos, dac + decoder.channel);
  return 0;
}

#ifdef __cplusplus
}
#endif

#endif
