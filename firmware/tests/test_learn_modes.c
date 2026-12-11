#include "../src/hardware_config.h"
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

static uint8_t gates[NUM_GATES], led;
static uint16_t dac[NUM_GATES];
static uint8_t eeprom[512];
static unsigned mode_updates, map_updates;
static unsigned button_reads, menu_presses;
static uint8_t playing;

// Stub hardware boundaries; compile the actual menu, dispatcher, mapper and learn code.
#define TWI_CONTROL_H
#define TW_MT_DATA_ACK 0x28
enum { PC2 = 2 };
static uint8_t PORTC = 1 << PC2;
static uint16_t code[NUM_GATES];
static uint8_t command, high, phase, nack, latch_mask, latch_at, staged_at[NUM_GATES];
static unsigned latches;
static void twi_init(void) {}
static uint8_t twi_start(uint8_t address);
static uint8_t twi_write(uint8_t byte);
static uint8_t twi_stop(void) {
  return 1;
}
static void _delay_us(double us);

#define main firmware_main
#include "../src/main.c"
#undef main

uint8_t UBRRH, UBRRL, UCSRB, UCSRC, TCCR2, OCR2, TCNT2, TIMSK, UDR;

static uint8_t twi_start(uint8_t address) {
  assert(address == 0x20 && (PORTC & (1 << PC2)));
  phase = 0;
  return 1;
}

static uint8_t twi_write(uint8_t byte) {
  if (phase == 0) {
    command = byte;
  } else if (phase == 1) {
    high = byte;
  } else {
    uint8_t ch = command & 0x0F;
    assert(ch < NUM_GATES && !(byte & 0x0F));
    if (nack == ch + 1)
      return 0;
    code[ch] = ((uint16_t)high << 4) | (byte >> 4);
    if ((command & 0xF0) == 0xB0) {
      dac[ch] = code[ch];
    } else {
      assert((command & 0xF0) == 0x80);
      staged_at[ch] = rb_tail;
    }
  }
  phase = (phase + 1) % 3;
  return TW_MT_DATA_ACK;
}

static void _delay_us(double us) {
  (void)us;
  if (PORTC & (1 << PC2))
    return;
  ++latches;
  latch_at = rb_tail;
  latch_mask = 0;
  for (uint8_t i = 0; i < NUM_GATES; ++i)
    latch_mask |= gates[i] << i;
  memcpy(dac, code, sizeof(dac));
}

void test_tick(void) {
  timer_ticks = 255;
}

uint8_t eeprom_read_byte(const uint8_t* address) {
  assert((uintptr_t)address < sizeof(eeprom));
  return eeprom[(uintptr_t)address];
}

void eeprom_read_block(void* dest, const void* address, size_t size) {
  assert((uintptr_t)address + size <= sizeof(eeprom));
  memcpy(dest, eeprom + (uintptr_t)address, size);
}

void eeprom_update_byte(uint8_t* address, uint8_t value) {
  assert((uintptr_t)address < sizeof(eeprom));
  if ((uintptr_t)address == EEPROM_MODE_ADDR) {
    ++mode_updates;
  } else if ((uintptr_t)address == EEPROM_CHANNEL_ADDR) {
    ++map_updates;
  }
  eeprom[(uintptr_t)address] = value;
}

void eeprom_update_block(const void* src, void* address, size_t size) {
  assert((uintptr_t)address == EEPROM_NOTEMAP_ADDR && size == NUM_GATES);
  ++map_updates;
  memcpy(eeprom + (uintptr_t)address, src, size);
}

void gpio_init(void) {}
void gate_set(uint8_t gate, uint8_t value) {
  assert(gate < NUM_GATES);
  gates[gate] = value;
}
void gate_set_mask(uint8_t mask) {
  for (uint8_t gate = 0; gate < NUM_GATES; ++gate) {
    gate_set(gate, (mask >> gate) & 1);
  }
}
void led_on(void) {
  led = 1;
}
void led_off(void) {
  led = 0;
}

uint8_t read_button(void) {
  assert(++button_reads < 100);
  if (playing) {
    return rb_tail == rb_head;
  }
  unsigned step = button_reads - 1;
  if (step < 2) {
    return 0; // Release the hold that opened the menu.
  }
  step -= 2;
  if (step < menu_presses * 4) {
    return step % 4 < 2; // Debounced press, release, then idle.
  }
  return 1; // Hold to select the highlighted entry.
}

static void select_menu(uint8_t index) {
  playing = 0;
  button_reads = 0;
  menu_presses = index;
  learn_button.state = BUTTON_HELD;
  learn_button.ticks = 0;
  menu_mode_loop();
}

static void reset(uint8_t mode) {
  memset(eeprom, 0xFF, sizeof(eeprom));
  eeprom[EEPROM_CHANNEL_ADDR] = 9;
  eeprom[EEPROM_MODE_ADDR] = mode;
  for (uint8_t gate = 0; gate < NUM_GATES; ++gate) {
    eeprom[EEPROM_NOTEMAP_ADDR + gate] = 60 + gate;
  }
  g_learn = (LearnState){0};
  led = 0;
  rb_head = rb_tail = rb_overflow = 0;
  mode_updates = map_updates = 0;
  midi_mapper_init();
  set_mode(mode);
}

static void assert_saved_map(void) {
  assert(midi_mapper_get_channel() == 9);
  for (uint8_t gate = 0; gate < NUM_GATES; ++gate) {
    assert(midi_mapper_get_note_for_gate(gate) == 60 + gate);
  }
  assert(midi_mapper_get_gates(80) == 0);
}

static void test_cancel(uint8_t target, uint8_t partial) {
  reset(MODE_CC);
  select_menu(0);
  assert(learn_is_active() && led && gates[0]);
  assert(module_mode == MODE_CC && mode_updates == 0 && map_updates == 0);
  assert(midi_mapper_get_gates(60) == 0);

  if (partial) {
    MidiMsg note = {0x92, 80, 100, 3};
    handle_midi_message(&note);
    assert(learn_get_current_gate() == 1 && midi_mapper_get_channel() == 2);
  }
  select_menu(target);
  assert(!learn_is_active() && !led && module_mode == target);
  assert_saved_map();
  assert(eeprom[EEPROM_MODE_ADDR] == target && mode_updates == 1 && map_updates == 0);
  for (uint8_t gate = 0; gate < NUM_GATES; ++gate) {
    assert(gates[gate] == 0 && dac[gate] == 0);
  }

  MidiMsg note = {0x99, 60, 100, 3};
  handle_midi_message(&note);
  assert(gates[0] && !learn_is_active());
  assert(dac[0] == (target == MODE_VELOCITY ? 100 << 5 : 0));
  note.status = 0x89;
  handle_midi_message(&note);
  assert(!gates[0]);
}

static void test_learn_from_sysex(void) {
  reset(MODE_SYSEX);
  select_menu(0);
  assert(module_mode == MODE_VELOCITY && learn_is_active());
  assert(eeprom[EEPROM_MODE_ADDR] == MODE_SYSEX && mode_updates == 0 && map_updates == 0);

  // Feed real MIDI bytes through the playback parser and learn handler.
  for (uint8_t gate = 0; gate < NUM_GATES; ++gate) {
    rb[rb_head++] = 0x92;
    rb[rb_head++] = 80 + gate;
    rb[rb_head++] = 100;
  }
  playing = 1;
  button_reads = 0;
  play_mode_loop();
  assert(!learn_is_active() && !led && map_updates == 2 && mode_updates == 0);
  assert(eeprom[EEPROM_MODE_ADDR] == MODE_SYSEX && eeprom[EEPROM_CHANNEL_ADDR] == 2);
  for (uint8_t gate = 0; gate < NUM_GATES; ++gate) {
    assert(midi_mapper_get_note_for_gate(gate) == 80 + gate);
    assert(eeprom[EEPROM_NOTEMAP_ADDR + gate] == 80 + gate);
    assert(!gates[gate] && dac[gate] == 0);
  }
  select_menu(MODE_SYSEX);
  assert(midi_mapper_get_channel() == 2 && midi_mapper_get_gates(80) == 1);
  assert(map_updates == 2 && mode_updates == 1);
}

static void test_cc_and_velocity_routing(void) {
  reset(MODE_CC);
  MidiMsg control = {0xB9, 69, 92, 3};
  MidiMsg note = {0x99, 60, 100, 3};
  handle_midi_message(&control);
  handle_midi_message(&note);
  assert(gates[0] && dac[0] == 92 << 5);
  note.d2 = 0;
  handle_midi_message(&note);
  assert(!gates[0] && dac[0] == 92 << 5);

  select_menu(MODE_VELOCITY);
  note.d2 = 100;
  handle_midi_message(&note);
  handle_midi_message(&control);
  assert(gates[0] && dac[0] == 100 << 5);
  note.d2 = 0;
  handle_midi_message(&note);
  assert(!gates[0] && dac[0] == 0);
}

static void test_menu_discards_pending_notes(void) {
  reset(MODE_VELOCITY);
  rb[rb_head++] = 0x92;
  rb[rb_head++] = 80;
  rb[rb_head++] = 100;
  select_menu(0);
  playing = 1;
  button_reads = 0;
  learn_button.state = BUTTON_IDLE;
  play_mode_loop();
  assert(learn_get_current_gate() == 0 && midi_mapper_get_channel() == 9);
}

static void receive_sysex(const uint8_t* stream, uint8_t len) {
  assert(len < RB_SIZE);
  rb_head = rb_tail = 0;
  for (uint8_t i = 0; i < len; ++i)
    rb[rb_head++] = stream[i];
  playing = 1;
  button_reads = 0;
  learn_button.state = BUTTON_IDLE;
  learn_button.ticks = 0;
  latches = 0;
  sysex_mode_loop();
}

static void test_interrupted_sysex(void) {
  reset(MODE_SYSEX);
  // Note and CC status cancel frames. A real-time clock can interleave.
  const uint8_t stream[] = {
      0xF0, 0x7D, 0x10, 0x91, 0, 0xF7, 0xF0, 0x7D, 0x40, 0xB2, 0xF7, 0xF0, 0x7D, 0xF8, 0x21, 0xF7};
  receive_sysex(stream, sizeof(stream));
  assert(!gates[0] && !gates[4] && gates[1] && dac[0] == 0);
}

static void test_sysex_latch(void) {
  reset(MODE_SYSEX);
  const uint16_t values[] = {0x123, 0xFFF, 0xABC, 0x789, 1, 31, 32, 0x800};
  uint8_t buf[40];
  uint8_t len = tram8_pack(buf, 0xA5, values, TRAM8_FORM_FULL);
  receive_sysex(buf, len - 1);
  const uint8_t ready[] = {13, 14, 15, 15, 16, 17, 17, 18};
  assert(memcmp(staged_at, ready, sizeof(ready)) == 0);
  assert(memcmp(code, values, sizeof(code)) == 0);
  assert(!latches && !gates[0] && !dac[0]);

  buf[len - 2] |= 0x40;
  receive_sysex(buf, len);
  assert(!latches && !gates[0]);
  buf[len - 2] &= 0x3F;
  nack = 4;
  receive_sysex(buf, len);
  assert(!latches && !gates[0]);
  nack = 0;

  // A 20-byte state frame must be discarded before the next valid snapshot.
  uint8_t stream[20 + TRAM8_LEN_FULL + 1] = {0xF0, 0x7D, 0x10, 1, [19] = 0xF7};
  receive_sysex(stream, 20);
  assert(!latches && !gates[0]);
  memcpy(stream + 20, buf, 15);
  stream[35] = 0xF8;
  memcpy(stream + 36, buf + 15, len - 15);
  receive_sysex(stream, sizeof(stream));
  assert(latches == 1 && latch_at == sizeof(stream) && latch_mask == 0xA5);
  assert(memcmp(dac, values, sizeof(dac)) == 0);

  reset(MODE_SYSEX);
  uint8_t pos = len - 1;
  pos += tram8_pack(buf + pos, 2, values, TRAM8_FORM_GATES);
  pos += tram8_pack_dac_full_target(buf + pos, 3, 0x456);
  receive_sysex(buf, pos);
  assert(!latches && gates[1] && !dac[0] && dac[3] == 0x456);

  len = tram8_pack(buf, 0x42, values, TRAM8_FORM_COARSE);
  receive_sysex(buf, len);
  assert(latches == 1 && latch_at == len && latch_mask == 0x42);
  for (uint8_t i = 0; i < NUM_GATES; ++i)
    assert(dac[i] == (values[i] & 0xFE0) && staged_at[i] == i + 6);
}

int main(void) {
  for (uint8_t mode = MODE_VELOCITY; mode <= MODE_CC; ++mode) {
    test_cancel(mode, 0);
    test_cancel(mode, 1);
  }
  test_learn_from_sysex();
  test_cc_and_velocity_routing();
  test_menu_discards_pending_notes();
  test_interrupted_sysex();
  test_sysex_latch();
  puts("All learn mode transition tests passed!");
  return 0;
}
