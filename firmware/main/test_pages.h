// TEST ONLY: built-in pages, for timing how long a page takes to draw and seeing how it looks on
// a real board. It is in the build only with -DDH_TEST_PAGES=ON, which the top-level
// CMakeLists.txt refuses without DH_TEST_VERSION, so it can never be built as a release.

#pragma once

#ifdef DH_TEST_PAGES

#include "hub.h"
#include "storage.h"

// Shows the built-in pages and never returns. Called from the main task without the LVGL lock,
// once the screen has started, and in place of USB setup, the BOOT button and the hub task. The
// facts are the ones the first screen was drawn from. `pages` is the screen's own copy, as for
// ui_show_state(), and is NULL if the screen didn't start or there was no memory for it.
void test_pages_run(const storage_facts_t *facts, const storage_key_status_t *key,
                    const hub_status_t *hub, const storage_fw_facts_t *fw, hub_pages_t *pages)
    __attribute__((noreturn));

#endif
