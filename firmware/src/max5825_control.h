#ifndef MAX5825_CONTROL_H
#define MAX5825_CONTROL_H

#include "hardware_config.h"
#include "twi_control.h"
#include <util/delay.h>

#define MAX5825_ADDR 0x20
#define MAX5825_REG_REF 0x20
#define MAX5825_REG_CODE_ALL_LOAD_ALL 0xC2
#define MAX5825_REG_CODEn_LOADn 0xB0
#define MAX5825_REG_CODEn 0x80

static inline uint8_t max5825_command(uint8_t cmd, uint16_t value) {
  return twi_write(cmd) == TW_MT_DATA_ACK && twi_write(value >> 4) == TW_MT_DATA_ACK &&
         twi_write((uint8_t)(value << 4)) == TW_MT_DATA_ACK;
}

static inline void max5825_send(uint8_t cmd, uint16_t value) {
  if (twi_start(MAX5825_ADDR))
    max5825_command(cmd, value);
  twi_stop();
}

static inline void max5825_init(void) {
  _delay_us(250); // Wait for DAC power-up calibration (200us typ)
  max5825_send(MAX5825_REG_REF | 0b101, 0);
  max5825_send(MAX5825_REG_CODE_ALL_LOAD_ALL, 0);
}

static inline void max5825_write(uint8_t channel, uint16_t value) {
  max5825_send(MAX5825_REG_CODEn_LOADn | (channel & 0x0F), value);
}

static inline uint8_t max5825_stage(uint8_t first, const uint16_t* values, uint8_t count) {
  uint8_t ok = twi_start(MAX5825_ADDR);
  for (uint8_t i = 0; ok && i < count; ++i)
    ok = max5825_command(MAX5825_REG_CODEn | (first + i), values[i]);
  return twi_stop() && ok;
}

static inline void max5825_latch(void) {
  LDAC_PORT &= (uint8_t)~(1 << LDAC_PIN);
  _delay_us(1);
  LDAC_PORT |= (1 << LDAC_PIN);
}

#endif
