// The scenes, one row each. A row says only what differs from a new display that has no setup.

#include "scenes.h"

#include "ui_text.h"

// A display that is set up and has joined its hub.
#define SET_UP .storage = {.set_up = true, .hub_hosts = 1, .wifi_set = true, .enrolled = true}
#define ONLINE SET_UP, .hub = {.state = HUB_ONLINE, .has_snapshot = true}
#define TROUBLE(what, more) \
    SET_UP, .hub = {.state = HUB_TROUBLE, .problem = (what), .detail = (more), .has_snapshot = true}
#define UPDATE(doing) SET_UP, .hub = {.state = HUB_ONLINE, .has_snapshot = true, .update = (doing)}
// The status screen, past one page.
#define STATUS .snapshot = "one-page.json", .swipes = TO_STATUS
#define PAGE   .snapshot = "one-page.json"
#define EXAMPLES "v1/examples/valid/layout.json"
#define SIZING(file) {"sizing-" file, "v1/layout/" file ".json", ONLINE}
#define NO_KEY(code) .chip = (code), .storage = {.state = STORAGE_NO_KEY}
#define STOPPED(why) .storage = {.state = STORAGE_NOT_STARTED, .stop = (why), .set_up = true}
#define ENDED(result, reason) .fw = {.last_result = (result), .last_reason = (reason)}

const scene_t scenes[] = {
    // The ready-made pages.
    {"page-meter", "pages.json", 0, ONLINE},
    {"page-big-number", "pages.json", 1, ONLINE},
    {"page-text", "pages.json", 2, ONLINE},
    {"page-list", "pages.json", 3, ONLINE},
    {"page-card", "pages.json", 4, ONLINE},
    {"page-stale", "pages.json", 0, .held_s = 2 * 3600, TROUBLE(DH_PROBLEM_UNREACHABLE, 0)},
    {"no-pages", "no-pages.json", ONLINE},

    // Custom layout pages.
    {"layout-weather", EXAMPLES, 0, ONLINE},
    {"layout-power", EXAMPLES, 1, ONLINE},
    {"layout-server", EXAMPLES, 2, ONLINE},
    {"layout-no-hub", EXAMPLES, 0, TROUBLE(DH_PROBLEM_UNREACHABLE, 0)},
    {"layout-dashes", "v1/examples/valid/layout-dashes.json", ONLINE},
    {"layout-unknown-part", "v1/examples/invalid/layout-unknown-part.json", ONLINE},
    {"layout-scrolls", "layout-scrolls.json", ONLINE},
    {"layout-scrolls-end", "layout-scrolls.json", .drag_up = 300, ONLINE},
    {"layout-long-word", "layout-long-word.json", ONLINE},
    {"layout-32-parts", "layout-32-parts.json", ONLINE},
    {"layout-deepest", "layout-deepest.json", ONLINE},
    {"layout-note-two-line-title", "layout-note-two-line-title.json", ONLINE},

    // The shared sizing files made for a page of this size, in the display's own font.
    SIZING("32-parts"),
    SIZING("bars"),
    SIZING("dashes"),
    SIZING("deepest"),
    SIZING("fit-after-shares"),
    SIZING("fit-beside-shares"),
    SIZING("fit-leaves-48"),
    SIZING("fit-only"),
    SIZING("home-power"),
    SIZING("home-server"),
    SIZING("last-share-takes-the-rest"),
    SIZING("longest-word"),
    SIZING("number-steps"),
    SIZING("number-words"),
    SIZING("number-wraps"),
    SIZING("row-align"),
    SIZING("scrolls"),
    SIZING("split-word"),
    SIZING("weather"),
    SIZING("wrapping-never-shrinks"),

    // A firmware update.
    {"updating", PAGE, UPDATE(HUB_UPDATE_DOWNLOADING)},
    {"updating-status", STATUS, UPDATE(HUB_UPDATE_DOWNLOADING)},
    {"updating-restart", STATUS, UPDATE(HUB_UPDATE_RESTARTING)},
    {"updating-unsure", STATUS, UPDATE(HUB_UPDATE_RESTARTING_TO_SETTLE)},
    {"finishing", STATUS, .saved = true, SET_UP, .fw = {.on_trial = true},
     .hub = {.state = HUB_JOINING_WIFI, .has_snapshot = true, .saved_pages = true}},
    {"finishing-no-wifi", STATUS, .saved = true, .fw = {.on_trial = true},
     TROUBLE(DH_PROBLEM_UNREACHABLE, HUB_DETAIL_WIFI)},
    {"finishing-no-way-back", STATUS, .saved = true,
     .fw = {.on_trial = true, .no_way_back = true}, TROUBLE(DH_PROBLEM_UNREACHABLE, 0)},

    // How an update ended.
    {"installed", STATUS, ONLINE, ENDED(DH_FW_REPORT_INSTALLED, 0)},
    {"rolled-back", STATUS, ONLINE, ENDED(DH_FW_REPORT_ROLLED_BACK, 0)},
    {"rolled-back-page", PAGE, ONLINE, ENDED(DH_FW_REPORT_ROLLED_BACK, 0)},
    {"rolled-back-page-later", PAGE, .held_s = 11 * 60, ONLINE,
     ENDED(DH_FW_REPORT_ROLLED_BACK, 0)},
    {"failed", STATUS, ONLINE, ENDED(DH_FW_REPORT_FAILED, DH_FW_REASON_DOWNLOAD)},
    {"refused-no-keys", STATUS, ONLINE,
     ENDED(DH_FW_REPORT_REFUSED, DH_FW_REASON_NO_TRUSTED_KEYS)},
    {"refused-too-big", STATUS, ONLINE, ENDED(DH_FW_REPORT_REFUSED, DH_FW_REASON_TOO_LARGE)},
    {"refused-other", STATUS, ONLINE, ENDED(DH_FW_REPORT_REFUSED, DH_FW_REASON_DOWNGRADE)},
    {"updates-stopped", STATUS, ONLINE, .fw = {.stopped = true}},

    // Storage.
    {"storage-k1", NO_KEY(1)},
    {"storage-k2", NO_KEY(2)},
    {"storage-k3", NO_KEY(3)},
    {"storage-k4", NO_KEY(4)},
    {"storage-k5", NO_KEY(5)},
    {"storage-k6", NO_KEY(6)},
    {"storage-k7", NO_KEY(7)},
    {"storage-k8", NO_KEY(8)},
    {"storage-k9", NO_KEY(9)},
    {"storage-k10", NO_KEY(10)},
    {"storage-k11", NO_KEY(11)},
    {"storage-k12", NO_KEY(12)},
    {"storage-k13", NO_KEY(13)},
    {"storage-k14", NO_KEY(14)},
    {"storage-k15", NO_KEY(15)},
    {"storage-k16", NO_KEY(16)},
    {"storage-several-codes", NO_KEY(CHIP_MUCH_WRONG)},
    {"storage-stopped-1", STOPPED(STORAGE_STOP_NOT_STARTED)},
    {"storage-stopped-2", STOPPED(STORAGE_STOP_ERASE_UNFINISHED)},
    {"storage-stopped-3", STOPPED(STORAGE_STOP_ERASE_UNSURE)},
    {"storage-stopped-4", STOPPED(STORAGE_STOP_ERASED)},
    {"storage-stopped-5", STOPPED(STORAGE_STOP_WRITE)},
    // With a reset that couldn't be done said under it, it is longer than the screen.
    {"storage-scrolls", STOPPED(STORAGE_STOP_NOT_STARTED), .kept_note = UI_RESET_NO_STORAGE_NOTE},
    {"storage-scrolls-end", .drag_up = 300, STOPPED(STORAGE_STOP_NOT_STARTED),
     .kept_note = UI_RESET_NO_STORAGE_NOTE},
    {"storage-unusable", .storage = {.state = STORAGE_FAILED}},
    {"storage-restart-first", .fw = {.stopped = true}},

    // The factory reset, and setting up.
    {"reset-may-have-failed",
     .storage = {.set_up = true, .reset_unfinished = true, .reset_unsure = true}},
    {"reset-not-finished", .storage = {.set_up = true, .reset_unfinished = true}},
    {"reset-countdown", PAGE, .call = CALL_RESET_COUNTDOWN, ONLINE},
    {"reset-erasing", PAGE, .call = CALL_RESET_ERASING, ONLINE},
    {"setup-unreadable", .storage = {.set_up = true, .setup_unreadable = true}},
    {"waiting-for-setup", .call = CALL_SHOW_STATE},

    // How things stand with the hub.
    {"status-connected", "pages.json", TO_STATUS, ONLINE},
    {"status-joining-wifi", SET_UP, .hub = {.state = HUB_JOINING_WIFI}},
    {"status-no-hub", STATUS, TROUBLE(DH_PROBLEM_UNREACHABLE, 0)},
    {"status-no-wifi", STATUS, .saved = true, TROUBLE(DH_PROBLEM_UNREACHABLE, HUB_DETAIL_WIFI)},
    {"status-wrong-hub", STATUS, TROUBLE(DH_PROBLEM_WRONG_HUB, 0)},
    {"status-removed", SET_UP,
     .hub = {.state = HUB_NEEDS_SETUP, .problem = DH_PROBLEM_NEEDS_SETUP,
             .detail = HUB_DETAIL_REVOKED}},
};

const size_t scene_count = sizeof(scenes) / sizeof(scenes[0]);
