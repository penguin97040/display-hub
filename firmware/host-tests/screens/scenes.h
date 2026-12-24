// The scenes to picture: what the firmware would know, and which of its screen functions to call.

#pragma once

#include <stdbool.h>
#include <stddef.h>

#include "ui.h"

// What storage_key_assess() would read from the chip. From 1 to 16: one thing is wrong, the one
// with that K code (storage_key.h).
#define CHIP_GOOD       0
#define CHIP_MUCH_WRONG 99 // several at once

typedef enum {
    CALL_SHOW_STATE,
    CALL_RESET_COUNTDOWN, // after the state, as when BOOT is held
    CALL_RESET_ERASING,
} scene_call_t;

// Swipe past every page, to the status screen.
#define TO_STATUS 99

typedef struct {
    const char *name;     // of the PNG
    const char *snapshot; // see below, or NULL when the display holds no pages
    int swipes;           // how many times to swipe left, or TO_STATUS
    int drag_up;          // then drag up by so many pixels, to scroll down
    bool saved;           // the pages were kept from before a restart
    int held_s;           // how long ago they came, in seconds
    scene_call_t call;
    int chip;
    storage_facts_t storage;
    hub_status_t hub;
    storage_fw_facts_t fw;
    const char *note, *kept_note, *kept_line;
} scene_t;

// A snapshot is a file in snapshots/, or one in protocol/v1/ when it starts with "v1/". A sizing
// file (protocol/v1/layout/) is shown as a page of its own.

extern const scene_t scenes[];
extern const size_t scene_count;
