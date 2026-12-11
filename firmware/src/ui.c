#include "ui.h"

void button_update(button_t* button, uint8_t ticks) {
  uint8_t current_reading = button->get_reading();

  switch (button->state) {
    case BUTTON_IDLE:
      if (current_reading) {
        button->state = BUTTON_DEBOUNCING;
      }
      break;

    case BUTTON_DEBOUNCING:
      if (!current_reading) {
        button->state = BUTTON_IDLE;
        button->ticks = 0;
      } else {
        button->ticks += ticks;
        if (button->ticks >= DEBOUNCE_TICKS) {
          button->state = BUTTON_DOWN;
        }
      }
      break;

    case BUTTON_DOWN:
      if (!current_reading) {
        button->state = BUTTON_PRESSED;
      } else {
        button->ticks += ticks;
        if (button->ticks >= LONG_PRESS_TICKS) {
          button->state = BUTTON_HELD;
          button->ticks = 0;
        }
      }
      break;

    case BUTTON_PRESSED:
      button->state = BUTTON_IDLE;
      button->ticks = 0;
      break;

    case BUTTON_HELD:
      button->state = BUTTON_HELD_WAIT_RELEASE;
      break;

    case BUTTON_HELD_WAIT_RELEASE:
      if (!current_reading) {
        button->state = BUTTON_IDLE;
        button->ticks = 0;
      }
      break;
  }
}
