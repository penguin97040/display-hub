// The screens of this build: waiting for setup, the hub's pages, how things stand with the hub
// and with firmware updates, the factory reset countdown and the storage problem.
//
// Once the display is set up and holds pages, it shows one page at a time, in the hub's order;
// a swipe left or right moves between them, and the status screen comes after the last. Each
// page says what is wrong with the hub, if anything, in one short coloured line, and the status
// screen says what to do about it. Without pages (or setup, or working storage), the status
// screen is all there is. A firmware update takes over the whole screen while it is under way, and
// so does new firmware until it has reached the hub: both say not to unplug the display. The
// factory reset countdown takes over from everything.
//
// White text on black throughout: an AMOLED pixel that is black is off. Every few minutes the
// whole picture moves a few pixels and back, so nothing stays lit in one place for good. Nothing
// here shows a secret: not the Wi-Fi network's name or password, a hub address, or anything else
// from a bundle.
//
// Every function here must be called while holding the LVGL lock.

#pragma once

#include <stdbool.h>

#include "hub.h"
#include "storage.h"

#ifdef __cplusplus
extern "C" {
#endif

// Builds the screen. `version` is the firmware's, and `board_note` is NULL or a line about the
// board to keep at the bottom (a revision this firmware doesn't support). Both must stay valid.
void ui_start(const char *version, const char *board_note);

// Shows what fits the facts: waiting for setup, the pages and how things stand with the hub (for
// a display that is set up), or the storage problem. `pages` is NULL or the pages to draw: the
// screen keeps drawing from it (its ages are kept up to date), so it must stay valid, and it may
// only be changed while holding the LVGL lock, followed by another call to this. `note` is NULL
// or a line or two about what just happened ("The setup was erased.") or what didn't start,
// shown on the status screen. `kept_note` is NULL, or a note that the caller keeps passing
// until it no longer matters, such as a factory reset that didn't happen, and `kept_line` the
// same in a few words (at most 80 bytes). The status screen shows the kept note, a token that
// couldn't be saved and `note`, all that apply. Each page has room for one short line: a
// problem with the hub, or the token, comes first there, then `kept_line`, ahead of anything
// that is only news (ui_text.h, ui_line_pick). While an update covers the screen, `note` isn't
// said, and of a kept note only `kept_line` is. `fw` is how things stand with firmware updates:
// one being installed, a trial boot, or the last one's result.
void ui_show_state(const storage_facts_t *facts, const storage_key_status_t *key,
                   const hub_status_t *hub, const storage_fw_facts_t *fw,
                   const hub_pages_t *pages, const char *note, const char *kept_note,
                   const char *kept_line);

// The countdown while BOOT is held. It covers everything else until ui_show_state() is called.
void ui_show_reset_countdown(int seconds_left);
// BOOT was held to the end: the erase is about to begin. It too covers everything else until
// ui_show_state() is called.
void ui_show_reset_erasing(void);

#ifdef __cplusplus
}
#endif
