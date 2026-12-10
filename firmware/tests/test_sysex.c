#include "../../protocol/tram8_sysex.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

static void test_gates_only(void) {
  uint8_t buf[24];
  uint16_t dac_in[8] = {100, 200, 300, 400, 500, 600, 700, 800};

  uint8_t len = tram8_pack(buf, 0xA5, dac_in, TRAM8_FORM_GATES);
  assert(len == 6);
  assert(buf[0] == 0xF0);
  assert(buf[1] == 0x7D);
  assert(buf[2] == 0x10);
  assert(buf[5] == 0xF7);

  uint8_t gate_out;
  uint16_t dac_out[8] = {0};
  tram8_form_t form;
  assert(tram8_parse(buf, len, &gate_out, dac_out, &form) == 0);
  assert(gate_out == 0xA5);
  assert(form == TRAM8_FORM_GATES);

  printf("gates_only passed\n");
}

static void test_coarse_roundtrip(void) {
  uint8_t buf[24];
  uint16_t dac_in[8];
  for (int i = 0; i < 8; i++)
    dac_in[i] = (uint16_t)(i * 500);

  uint8_t len = tram8_pack(buf, 0xFF, dac_in, TRAM8_FORM_COARSE);
  assert(len == 14);

  uint8_t gate_out;
  uint16_t dac_out[8];
  tram8_form_t form;
  assert(tram8_parse(buf, len, &gate_out, dac_out, &form) == 0);
  assert(gate_out == 0xFF);
  assert(form == TRAM8_FORM_COARSE);

  for (int i = 0; i < 8; i++) {
    uint16_t expected = dac_in[i] & 0xFE0;
    assert(dac_out[i] == expected);
  }

  printf("coarse_roundtrip passed\n");
}

static void test_full_roundtrip(void) {
  uint8_t buf[TRAM8_LEN_FULL];
  const uint8_t expected[] = {0xF0,
                              0x7D,
                              0x11,
                              0x25,
                              0x00,
                              0x7F,
                              0x09,
                              0x22,
                              0x3C,
                              0x55,
                              0x00,
                              0x40,
                              0x60,
                              0x1F,
                              0x6C,
                              0x44,
                              0x07,
                              0x20,
                              0xF7};
  uint16_t dac_in[8] = {0x000, 0xFFF, 0x123, 0x456, 0x789, 0xABC, 0x001, 0x800};

  uint8_t len = tram8_pack(buf, 0xA5, dac_in, TRAM8_FORM_FULL);
  assert(len == sizeof(expected));
  assert(memcmp(buf, expected, len) == 0);

  uint8_t gate_out;
  uint16_t dac_out[8];
  tram8_form_t form;
  assert(tram8_parse(buf, len, &gate_out, dac_out, &form) == 0);
  assert(gate_out == 0xA5);
  assert(form == TRAM8_FORM_FULL);

  for (int i = 0; i < 8; i++)
    assert(dac_out[i] == dac_in[i]);

  buf[len - 2] |= 0x40;
  assert(tram8_parse(buf, len, &gate_out, dac_out, &form) == -1);
  buf[len - 2] &= 0x3F;
  buf[2] = TRAM8_CMD_STATE;
  assert(tram8_parse(buf, len, &gate_out, dac_out, &form) == -1);

  printf("full_roundtrip passed\n");
}

static void test_legacy_full_frame(void) {
  const uint8_t frame[] = {0xF0, 0x7D, 0x10, 0x25, 0x01, 0x00, 0x7F, 0x09, 0x22, 0x3C,
                           0x55, 0x00, 0x40, 0x60, 0x1F, 0x6C, 0x44, 0x07, 0x00, 0xF7};
  const uint16_t expected[8] = {0x000, 0xFFF, 0x123, 0x456, 0x789, 0xABC, 0x001, 0x800};
  uint8_t gate_out;
  uint16_t dac_out[8];
  tram8_form_t form;
  assert(tram8_parse(frame, sizeof(frame), &gate_out, dac_out, &form) == 0);
  assert(gate_out == 0xA5);
  assert(form == TRAM8_FORM_FULL);
  assert(memcmp(dac_out, expected, sizeof(expected)) == 0);
  printf("legacy_full_frame passed\n");
}

static void test_gate8_bit7(void) {
  uint8_t buf[24];
  uint16_t dac_in[8] = {0};

  tram8_pack(buf, 0x80, dac_in, TRAM8_FORM_GATES);
  assert(buf[3] == 0x00);
  assert(buf[4] == 0x01);

  uint8_t gate_out;
  uint16_t dac_out[8];
  tram8_form_t form;
  assert(tram8_parse(buf, TRAM8_LEN_GATES, &gate_out, dac_out, &form) == 0);
  assert(gate_out == 0x80);

  printf("gate8_bit7 passed\n");
}

static void test_all_data_bytes_7bit(void) {
  uint8_t buf[24];
  uint16_t dac_in[8];
  for (int i = 0; i < 8; i++)
    dac_in[i] = TRAM8_DAC_MAX;

  uint8_t len = tram8_pack(buf, 0x7F, dac_in, TRAM8_FORM_FULL);

  for (int i = 1; i < len - 1; i++)
    assert(buf[i] <= 0x7F);

  printf("all_data_bytes_7bit passed\n");
}

static void test_velocity_precision(void) {
  uint8_t buf[24];
  uint16_t dac_in[8] = {0};
  dac_in[0] = 127 << 5;

  uint8_t len = tram8_pack(buf, 0x01, dac_in, TRAM8_FORM_COARSE);

  uint8_t gate_out;
  uint16_t dac_out[8];
  tram8_form_t form;
  assert(tram8_parse(buf, len, &gate_out, dac_out, &form) == 0);
  assert(dac_out[0] == 127 << 5);

  printf("velocity_precision passed\n");
}

static void test_roundtrip_zeros(void) {
  uint8_t buf[24];
  uint16_t dac_in[8] = {0};

  uint8_t len = tram8_pack(buf, 0x00, dac_in, TRAM8_FORM_FULL);

  uint8_t gate_out;
  uint16_t dac_out[8];
  tram8_form_t form;
  assert(tram8_parse(buf, len, &gate_out, dac_out, &form) == 0);
  assert(gate_out == 0x00);
  for (int i = 0; i < 8; i++)
    assert(dac_out[i] == 0);

  printf("roundtrip_zeros passed\n");
}

static void test_roundtrip_all_ones(void) {
  uint8_t buf[24];
  uint16_t dac_in[8];
  for (int i = 0; i < 8; i++)
    dac_in[i] = TRAM8_DAC_MAX;

  uint8_t len = tram8_pack(buf, 0xFF, dac_in, TRAM8_FORM_FULL);

  uint8_t gate_out;
  uint16_t dac_out[8];
  tram8_form_t form;
  assert(tram8_parse(buf, len, &gate_out, dac_out, &form) == 0);
  assert(gate_out == 0xFF);
  for (int i = 0; i < 8; i++)
    assert(dac_out[i] == TRAM8_DAC_MAX);

  printf("roundtrip_all_ones passed\n");
}

static void test_roundtrip_each_gate(void) {
  for (int g = 0; g < 8; g++) {
    uint8_t buf[24];
    uint8_t gate_mask = (uint8_t)(1 << g);
    uint16_t dac_in[8] = {0};

    tram8_pack(buf, gate_mask, dac_in, TRAM8_FORM_GATES);

    uint8_t gate_out;
    uint16_t dac_out[8];
    tram8_form_t form;
    assert(tram8_parse(buf, TRAM8_LEN_GATES, &gate_out, dac_out, &form) == 0);
    assert(gate_out == gate_mask);
  }

  printf("roundtrip_each_gate passed\n");
}

static void test_roundtrip_each_dac(void) {
  for (int ch = 0; ch < 8; ch++) {
    uint8_t buf[24];
    uint16_t dac_in[8] = {0};
    dac_in[ch] = TRAM8_DAC_MAX;

    uint8_t len = tram8_pack(buf, 0, dac_in, TRAM8_FORM_FULL);

    uint8_t gate_out;
    uint16_t dac_out[8];
    tram8_form_t form;
    assert(tram8_parse(buf, len, &gate_out, dac_out, &form) == 0);
    for (int i = 0; i < 8; i++)
      assert(dac_out[i] == dac_in[i]);
  }

  printf("roundtrip_each_dac passed\n");
}

static void test_parse_rejects_short(void) {
  uint8_t buf[24];
  uint16_t dac_in[8] = {0};
  tram8_pack(buf, 0, dac_in, TRAM8_FORM_GATES);

  uint8_t gate_out;
  uint16_t dac_out[8];
  tram8_form_t form;
  assert(tram8_parse(buf, TRAM8_LEN_GATES - 1, &gate_out, dac_out, &form) == -1);

  printf("parse_rejects_short passed\n");
}

static void test_parse_rejects_bad_header(void) {
  uint8_t buf[24];
  uint16_t dac_in[8] = {0};
  tram8_pack(buf, 0, dac_in, TRAM8_FORM_GATES);

  uint8_t gate_out;
  uint16_t dac_out[8];
  tram8_form_t form;

  buf[1] = 0x00;
  assert(tram8_parse(buf, TRAM8_LEN_GATES, &gate_out, dac_out, &form) == -1);

  printf("parse_rejects_bad_header passed\n");
}

static void test_parse_rejects_bad_footer(void) {
  uint8_t buf[24];
  uint16_t dac_in[8] = {0};
  uint8_t len = tram8_pack(buf, 0, dac_in, TRAM8_FORM_FULL);

  uint8_t gate_out;
  uint16_t dac_out[8];
  tram8_form_t form;

  buf[len - 1] = 0x00;
  assert(tram8_parse(buf, len, &gate_out, dac_out, &form) == -1);

  printf("parse_rejects_bad_footer passed\n");
}

static void test_parse_rejects_unsupported_lengths(void) {
  uint8_t buf[32] = {0};
  uint16_t dac_in[8] = {0};
  tram8_pack(buf, 0x5A, dac_in, TRAM8_FORM_FULL);

  uint8_t gate_out;
  uint16_t dac_out[8];
  tram8_form_t form;

  for (uint8_t len = TRAM8_LEN_GATES + 1; len < sizeof(buf); len++) {
    if (len == TRAM8_LEN_COARSE || len == TRAM8_LEN_FULL)
      continue;
    buf[len - 1] = TRAM8_SYSEX_END;
    assert(tram8_parse(buf, len, &gate_out, dac_out, &form) == -1);
    buf[len - 1] = 0;
  }

  printf("parse_rejects_unsupported_lengths passed\n");
}

static void test_message_framing(void) {
  uint8_t buf[24];
  uint16_t dac_in[8] = {0};

  uint8_t len = tram8_pack(buf, 0, dac_in, TRAM8_FORM_GATES);

  assert(buf[0] == TRAM8_SYSEX_START);
  assert(buf[1] == TRAM8_MANUFACTURER_ID);
  assert(buf[2] == TRAM8_CMD_STATE);
  assert(buf[len - 1] == TRAM8_SYSEX_END);

  printf("message_framing passed\n");
}

static void test_target_gate_pack(void) {
  uint8_t buf[24];

  uint8_t len = tram8_pack_gate_target(buf, 3, 1);
  assert(len == TRAM8_LEN_GATE_TARGET);
  assert(buf[0] == TRAM8_SYSEX_START);
  assert(buf[1] == TRAM8_MANUFACTURER_ID);
  assert(buf[2] == (TRAM8_CMD_GATE_SET_BASE | 3));
  assert(buf[3] == TRAM8_SYSEX_END);

  len = tram8_pack_gate_target(buf, 6, 0);
  assert(len == TRAM8_LEN_GATE_TARGET);
  assert(buf[2] == (TRAM8_CMD_GATE_CLEAR_BASE | 6));

  printf("target_gate_pack passed\n");
}

static void test_target_dac_coarse_pack(void) {
  uint8_t buf[24];

  uint8_t len = tram8_pack_dac_coarse_target(buf, 2, 127 << 5);
  assert(len == TRAM8_LEN_DAC_COARSE_TARGET);
  assert(buf[0] == TRAM8_SYSEX_START);
  assert(buf[1] == TRAM8_MANUFACTURER_ID);
  assert(buf[2] == (TRAM8_CMD_DAC_COARSE_BASE | 2));
  assert(buf[3] == 127);
  assert(buf[4] == TRAM8_SYSEX_END);

  printf("target_dac_coarse_pack passed\n");
}

static void test_target_dac_full_pack(void) {
  uint8_t buf[24];

  uint8_t len = tram8_pack_dac_full_target(buf, 5, 0x0ABC);
  assert(len == TRAM8_LEN_DAC_FULL_TARGET);
  assert(buf[0] == TRAM8_SYSEX_START);
  assert(buf[1] == TRAM8_MANUFACTURER_ID);
  assert(buf[2] == (TRAM8_CMD_DAC_FULL_BASE | 5));
  assert(buf[3] == ((0x0ABC >> 5) & 0x7F));
  assert(buf[4] == (0x0ABC & 0x1F));
  assert(buf[5] == TRAM8_SYSEX_END);

  printf("target_dac_full_pack passed\n");
}

static void test_target_pack_rejects_bad_index(void) {
  uint8_t buf[24];

  assert(tram8_pack_gate_target(buf, 8, 1) == 0);
  assert(tram8_pack_dac_coarse_target(buf, 8, 0) == 0);
  assert(tram8_pack_dac_full_target(buf, 8, 0) == 0);

  printf("target_pack_rejects_bad_index passed\n");
}

int main(void) {
  printf("Running SysEx protocol tests...\n");

  test_gates_only();
  test_coarse_roundtrip();
  test_full_roundtrip();
  test_legacy_full_frame();
  test_gate8_bit7();
  test_all_data_bytes_7bit();
  test_velocity_precision();
  test_roundtrip_zeros();
  test_roundtrip_all_ones();
  test_roundtrip_each_gate();
  test_roundtrip_each_dac();
  test_parse_rejects_short();
  test_parse_rejects_bad_header();
  test_parse_rejects_bad_footer();
  test_parse_rejects_unsupported_lengths();
  test_message_framing();
  test_target_gate_pack();
  test_target_dac_coarse_pack();
  test_target_dac_full_pack();
  test_target_pack_rejects_bad_index();

  printf("\nAll SysEx protocol tests passed!\n");
  return 0;
}
