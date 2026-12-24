// A Custom layout page's parts, drawn with LVGL where dh_layout_place() puts them.
//
// Every function here must be called while holding the LVGL lock.

#pragma once

#include "dh_layout.h"
#include "lvgl.h"

#ifdef __cplusplus
extern "C" {
#endif

// Draws `l` into `area`, the page's empty figures area (ui_page.c), which scrolls if it must.
void ui_layout_draw(lv_obj_t *area, const dh_layout *l);

#ifdef __cplusplus
}
#endif
