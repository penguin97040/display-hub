// The words and figures the screens show, worked out in plain C with no LVGL and no ESP-IDF, so
// the host tests can check them (firmware/host-tests/ui_tests.c).
//
// The wording follows the desktop app's preview of a page (apps/hub-manager/src/shown.rs, and
// hub_core's short_duration): "Updated 10 min ago", "Stale. Updated 2 d ago", "Resets in 3 h 20
// min", "Reset due", and a dash for a figure that isn't known. One difference: the screen
// brings ages and countdowns up to date every 30 seconds, so under a minute it says "Updated
// just now" and "Resets in under a minute" where the app would count the seconds. Ages and
// countdowns are on the hub's clock: the snapshot's own times, plus how long it has been held by
// a monotonic timer. The display's own date is never used.

#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "dh_snapshot.h"
#include "dh_update.h"

#ifdef __cplusplus
extern "C" {
#endif

// The dash for a figure that isn't known (an en dash, as the desktop app draws it). Never 0.
#define UI_DASH "\xE2\x80\x93"

// Room for any of the texts below.
#define UI_TEXT_ROOM 64

// A duration as the desktop app writes it: "45 s", "12 min", "3 h", "3 h 20 min", "2 d", "2 d 4 h".
// A negative duration counts as 0.
void ui_duration(int64_t seconds, char *out, size_t size);

typedef enum {
    UI_AGE_FRESH,   // "Updated 10 min ago", or "Updated just now" under a minute
    UI_AGE_STALE,   // "Stale. Updated 2 d ago"
    UI_AGE_NEVER,   // "Never updated": the page has never had figures
    UI_AGE_UNKNOWN, // "Saved; age unknown": restored from flash, and no poll has succeeded since
} ui_age;

// The line about a page's age. `saved` is true for pages restored from flash after a restart:
// how old they are isn't known, so nothing is guessed. `held_seconds` is how long the snapshot
// has been held, by a monotonic timer.
ui_age ui_age_text(const dh_snapshot *s, const dh_page *p, bool saved, int64_t held_seconds,
                   char *out, size_t size);

// "Resets in 3 h 20 min", "Resets in under a minute", "Reset due", or "" when the item has no
// reset time or the hub's clock isn't known (saved pages).
void ui_reset_text(const dh_snapshot *s, const dh_meter_item *item, bool saved,
                   int64_t held_seconds, char *out, size_t size);

// A share: "42%", "42.5%", or "unknown". Never "0%" for unknown.
void ui_percent_text(bool has_percent, double percent, char *out, size_t size);

// How much of a bar to fill, from 0 to 1000. 0 for unknown, which draws no fill at all.
int ui_percent_fill(bool has_percent, double percent);

// A big number's figure: `decimals` places (0 to 3), or a dash when it isn't known. A figure
// outside +-1e15, or not a number at all, can't come from the hub and reads as a dash too. A
// negative figure that rounds to zero is written "0", not "-0". No thousands separators, as in
// the desktop app.
#define UI_NUMBER_ROOM 32
void ui_number_text(bool has_value, double value, unsigned decimals, char *out, size_t size);

// The figure with its unit, as the desktop app writes it: "21.5 °C", "1200", or a dash.
#define UI_BIG_NUMBER_ROOM (UI_NUMBER_ROOM + DH_UTF8_ROOM(DH_MAX_UNIT_CHARS) + 1)
void ui_big_number_text(const dh_big_number *b, char *out, size_t size);

// The biggest of `count` font sizes (largest first) at which `width_at(size)` fits in
// `max_width`. Returns the index of that size, or count - 1 (the smallest) when none fits: the
// caller then wraps the text rather than cut it off.
size_t ui_pick_size(const int32_t *sizes, size_t count, int32_t max_width,
                    int32_t (*width_at)(int32_t size, void *ctx), void *ctx);

// How a page is drawn.
typedef enum {
    UI_FORM_CARD,       // the "can't show this" card: the title and dh_card_lines(), nothing else
    UI_FORM_NO_FIGURES, // an unavailable page: its title, its note and its quality, no figures
    UI_FORM_FIGURES,    // one of the four shapes
} ui_form;

ui_form ui_form_of(const dh_page *p);

// The card's lines under the title: 1, or 2 for an unknown kind.
size_t ui_card_lines(const dh_page *p, const char *lines[2]);

// What an unavailable page says under its title: its note, or "No data available".
const char *ui_no_figures_text(const dh_page *p);

// The views in the swipe row: one per page (or one saying there are no pages yet), then the
// status screen at the end.
size_t ui_view_count(size_t page_count);

// The page ids being looked at, kept from one snapshot to the next.
typedef struct {
    size_t count;
    char id[DH_MAX_PAGES][DH_MAX_ID_BYTES + 1];
} ui_page_ids;

void ui_page_ids_of(const dh_snapshot *s, ui_page_ids *out);

// Which view to show once a new snapshot arrives, given the view shown before (an index into
// the old row). The same page by id if it is still there; if it has gone, the nearest page of
// the old row that is still there (the one after it first, then the one before, and so on);
// failing that, the same position, as far as the new row goes. The status screen stays the
// status screen.
size_t ui_keep_view(const ui_page_ids *before, size_t view, const dh_snapshot *after);

// Why storage is out of use until a restart, for the amber "Storage problem" screen (storage.h
// has the same list, as storage_stop_t).
typedef enum {
    UI_STORAGE_NOT_STARTED,      // it didn't start or couldn't be read; nothing was erased
    UI_STORAGE_ERASE_UNFINISHED, // an erase of the setup began and couldn't finish
    UI_STORAGE_ERASE_UNSURE,     // a reset erased nothing, and a restart may not either
    UI_STORAGE_ERASED,           // the setup was erased
    UI_STORAGE_WRITE_FAILED,     // a write failed and couldn't be undone
} ui_storage_stop;

// What that screen says: what happened, then what to do. It says "Nothing was erased" only
// when nothing was, says that a restart finishes an erase only when the reset's mark is known
// to be in flash, always says to unplug the display and plug it back in first, and names
// Reinstall firmware over USB only as what to do if that keeps failing.
const char *ui_storage_stopped_text(ui_storage_stop why);

// The way out of a fault that lasts, the same wherever it is said.
#define UI_REINSTALL "Reinstall firmware over USB in Display Hub on your computer"
#define UI_LAST_RESORT \
    "Only if this keeps happening, use " UI_REINSTALL ", which erases everything on this display."

// The red "Storage problem" screen when what is in flash can't be used as it is.
#define UI_STORAGE_UNUSABLE_TEXT \
    "What this display has stored can't be used, so it can't be set up.\n\n" \
    "Use " UI_REINSTALL ". That erases everything on this display."

// The same screen when the storage key can't be used. `codes` are storage_key.h's, one for each
// reason. When the only one is UI_CODE_BUILD the firmware is at fault and a reinstall mends it;
// anything else is the chip, which a reinstall can't change.
#define UI_CODE_BUILD 1
const char *ui_storage_key_text(const uint8_t *codes, size_t count);

// The codes in small text under it, for whoever is asked for help: "Code K3", or "Codes K3,
// K14". Returns `out`, or NULL when there are none. One that doesn't fit whole is left out.
#define UI_CODES_ROOM 80
const char *ui_codes_text(const uint8_t *codes, size_t count, char *out, size_t size);

// A factory reset that may not have erased anything (its mark can't be told to be in flash, so
// there is no promise that a restart finishes it), and one that a restart does finish.
#define UI_RESET_UNSURE_TEXT \
    "This display may still hold its setup.\n\n" \
    "Unplug it and plug it back in, then hold BOOT for 10 seconds again.\n\n" UI_LAST_RESORT
#define UI_RESET_UNFINISHED_TEXT \
    "Only part of this display's setup was erased.\n\n" \
    "Unplug it and plug it back in, and it finishes by itself. Or hold BOOT for 10 seconds."

// The kept notes for a factory reset that was asked for and didn't happen (main.c), and the same
// in a few words for the foot of each page.
#define UI_RESET_NOT_STARTED_NOTE \
    "The reset couldn't start, and nothing was erased. Hold BOOT for 10 seconds to try again. " \
    UI_LAST_RESORT
#define UI_RESET_NO_STORAGE_NOTE \
    "The reset wasn't done: storage isn't working, so nothing could be erased. " UI_REINSTALL \
    " erases everything on this display."
#define UI_RESET_LINE "Factory reset didn't happen"

// Why a bundle sent over USB was refused for want of storage (storage.c, storage_usb_words): one
// fixed sentence or two, each at most UI_USB_WORDS_MAX bytes (dh_usb.h, storage_why). The app
// shows them, so they name its button without saying where it is.
#define UI_USB_WORDS_MAX 200
#define UI_USB_KEY_UNFINISHED \
    "This display's storage key was never finished, so it can't keep a setup safely and can't be " \
    "set up. Its screen shows code K6."
#define UI_USB_RESET_UNSURE \
    "This display's factory reset may not have happened. Unplug it and plug it back in, hold its " \
    "BOOT button for 10 seconds, then try again. If it keeps happening, use Reinstall firmware " \
    "over USB."
#define UI_USB_RESET_UNFINISHED \
    "This display's factory reset didn't finish. Hold its BOOT button for 10 seconds again, or " \
    "unplug it and plug it back in, then try again."
#define UI_USB_NOT_STARTED \
    "This display's storage isn't working just now. Unplug it and plug it back in, then try " \
    "again. If it keeps happening, use Reinstall firmware over USB."
#define UI_USB_KEY_NOT_MADE \
    "This display couldn't make its storage key just now, and nothing was changed. Try again; if " \
    "it keeps happening, unplug it and plug it back in first."

// The screens that cover everything while a firmware update is under way, new firmware's trial
// boot included: no pages, no swiping, and nothing that could send someone to unplug it.
typedef enum {
    UI_UPDATE_NONE,        // nothing to cover: the pages and the status screen as usual
    UI_UPDATE_DOWNLOADING, // being fetched, checked and written
    UI_UPDATE_RESTARTING,  // written: about to restart into it
    UI_UPDATE_SETTLING,    // it couldn't be set to start: about to restart to settle that
    UI_UPDATE_FINISHING,   // new firmware on trial, with its five minutes to reach the hub
} ui_update_stage;

typedef struct {
    const char *title;
    const char *keep; // amber, under the title: not to unplug it. NULL for UI_UPDATE_SETTLING,
                      // which is up for a second or two before a restart
    const char *body;
} ui_update_words;

#define UI_KEEP_ON "Don't unplug or turn off this display."
// All NULL for UI_UPDATE_NONE.
ui_update_words ui_update_stage_words(ui_update_stage stage);

// How the last firmware update ended, for the status screen. `version` is the firmware running
// now: after a rollback that is the one it went back to, and after a failure the one it kept.
// The version that didn't work isn't kept anywhere, so it isn't named. Returns `out` or fixed
// words, or NULL when there is nothing to say.
#define UI_UPDATE_ENDED_ROOM 128
const char *ui_update_ended_text(dh_fw_report_state result, dh_fw_reason reason,
                                 const char *version, char *out, size_t size);

// Whether the foot of each page still says "Update didn't work", `uptime_ms` after a start: for
// ten minutes after every start while that is how the last update ended.
#define UI_ROLLED_BACK_LINE    "Update didn't work"
#define UI_ROLLED_BACK_LINE_MS (10 * 60 * 1000)
bool ui_rolled_back_line_shows(dh_fw_report_state result, int64_t uptime_ms);

// The short line at the foot of each page, chosen from everything that could be said there.
typedef enum {
    UI_LINE_QUIET,   // what the display is doing, or what just happened
    UI_LINE_WARNING, // amber: something to put right
    UI_LINE_BAD,     // red
} ui_line_tone;

typedef struct {
    const char *problem;  // what is wrong with the hub or the connection, in a few words
    bool problem_is_bad;  // that problem is drawn red, not amber
    bool token_unsaved;   // the display's place with the hub isn't in flash
    const char *kept;     // a kept note in a few words (a factory reset that didn't happen)
    const char *update;   // what a firmware update is doing, or that one didn't work
    bool update_is_problem; // the second: drawn amber, as something to look into
    const char *doing;    // what the display is doing while it isn't yet talking to the hub
    const char *note;     // what just happened, or what didn't start at start-up
} ui_line_facts;          // each string is NULL for nothing to say

typedef struct {
    const char *text; // NULL for no line
    ui_line_tone tone;
    bool problem; // it is a problem: the status screen's dot takes its colour
} ui_line;

// One line, by what matters most. A problem with the hub comes first, then a token that
// couldn't be saved: those are about the display working at all, and nothing may hide them.
// Then the kept note, as a problem too: something the owner did that didn't happen. Then an
// update (a problem only if it didn't work), then what the display is doing, then the note.
#define UI_TOKEN_UNSAVED_LINE "Couldn't save its place with the hub"
ui_line ui_line_pick(const ui_line_facts *facts);

// The notes under the status screen's words, each a paragraph of its own: the kept note, then
// the token that couldn't be saved, then `note` (what just happened, or what didn't start).
// All that apply are shown, since none stands in for another. Returns `out`, or NULL when
// there is nothing to say. A note that doesn't fit whole is left out, never cut short.
#define UI_TOKEN_UNSAVED_NOTE \
    "This display couldn't save its place with the hub. If it restarts now, it will need " \
    "setting up again."
#define UI_NOTES_ROOM 640
const char *ui_notes_text(const char *kept, bool token_unsaved, const char *note, char *out,
                          size_t size);

// Burn-in care: the content's offset, in pixels, at step `step` of a slow cycle. Each offset is
// within +-UI_SHIFT_MAX in both directions, so content laid out UI_SHIFT_MAX in from the edges
// is never cut off.
#define UI_SHIFT_MAX 4
void ui_shift(unsigned step, int32_t *dx, int32_t *dy);

#ifdef __cplusplus
}
#endif
