// What stands in for the board: its clock, its storage key's readings and a 368 x 448 screen in
// memory.

#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "storage_key.h"

#define SCREEN_WIDTH  368
#define SCREEN_HEIGHT 448

// Starts LVGL with a screen in memory and a finger that isn't touching it.
void host_start(void);

// Lets so many milliseconds pass, with LVGL's timers running as they do on the display.
void host_run(uint32_t ms);

// A quick swipe left, which shows the next view.
void host_swipe_left(void);
// A slow drag up by so many pixels, which scrolls down.
void host_drag_up(int pixels);

// Writes what the screen shows as a PNG. False if it can't.
bool host_save_png(const char *path);

// Whether the firmware was built to store a setup safely (storage_key.c, hmac_scheme()).
void host_set_hmac_scheme(bool there);
