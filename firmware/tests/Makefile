CC = gcc
CFLAGS = -Wall -Wextra -std=c99 -g -I../src
SRC_DIR = ../src

TESTS = test_midi_parser test_button test_sysex test_note_stack test_learn_modes test_mapper_eeprom
HEADERS = $(wildcard $(SRC_DIR)/*.h stubs/*/*.h) ../../protocol/tram8_sysex.h

.PHONY: all clean test

all: $(TESTS)

test: all
	@echo "Running tests..."
	@./test_midi_parser
	@./test_button
	@./test_sysex
	@./test_note_stack
	@./test_learn_modes
	@./test_mapper_eeprom
	@echo "All tests completed!"

test_midi_parser: $(SRC_DIR)/midi_parser.c
test_button: $(SRC_DIR)/ui.c
test_note_stack: $(SRC_DIR)/note_stack.c
test_mapper_eeprom: $(SRC_DIR)/midi_mapper.c
test_learn_modes: $(SRC_DIR)/main.c $(SRC_DIR)/midi_learn.c $(SRC_DIR)/midi_mapper.c \
                  $(SRC_DIR)/midi_parser.c $(SRC_DIR)/ui.c $(SRC_DIR)/note_stack.c

# test_learn_modes.c includes main.c directly to stub hardware access.
$(TESTS): %: %.c $(HEADERS) Makefile
	$(CC) $(CFLAGS) -Istubs -o $@ $(filter-out $(SRC_DIR)/main.c,$(filter %.c,$^))

clean:
	rm -f $(TESTS)
