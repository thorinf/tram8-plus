#ifndef TWI_CONTROL_H
#define TWI_CONTROL_H

#include <avr/io.h>
#include <util/twi.h>

#ifndef F_CPU
#define F_CPU 16000000UL
#endif

#ifndef TWI_FREQ
#define TWI_FREQ 400000UL
#endif

static inline void twi_init(void) {
  TWSR = 0x00;
  TWBR = (uint8_t)(((F_CPU / TWI_FREQ) - 16) / 2);
  TWCR = (1 << TWEN);
}

// A stuck bus must not block MIDI reception indefinitely.
static inline uint8_t twi_transfer(uint8_t flags) {
  TWCR = (1 << TWINT) | (1 << TWEN) | flags;
  uint8_t timeout = 255;
  while (!(TWCR & (1 << TWINT))) {
    if (!--timeout)
      return TW_NO_INFO;
  }
  return TW_STATUS;
}

static inline uint8_t twi_write(uint8_t data) {
  TWDR = data;
  return twi_transfer(0);
}

static inline uint8_t twi_start(uint8_t address) {
  return twi_transfer(1 << TWSTA) == TW_START && twi_write(address) == TW_MT_SLA_ACK;
}

static inline uint8_t twi_stop(void) {
  TWCR = (1 << TWINT) | (1 << TWSTO) | (1 << TWEN);
  uint8_t timeout = 255;
  while (TWCR & (1 << TWSTO)) {
    if (!--timeout) {
      TWCR = 0;
      twi_init();
      return 0;
    }
  }
  return 1;
}

#endif
