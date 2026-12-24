// LVGL's settings for the pictures: the firmware's own (firmware/sdkconfig.defaults, the CONFIG_LV_
// lines), written the way LVGL reads them outside ESP-IDF. Everything not named here is LVGL's
// default, as it is on the display.

#ifndef LV_CONF_H
#define LV_CONF_H

// ui_font.c gives LVGL its memory, as on the display.
#define LV_USE_STDLIB_MALLOC LV_STDLIB_CUSTOM

// 16-bit colour, as the board's screen has.
#define LV_COLOR_FORMAT_DEFAULT LV_COLOR_FORMAT_RGB565

#define LV_USE_TINY_TTF        1
#define LV_USE_FONT_PLACEHOLDER 1
#define LV_FONT_MONTSERRAT_20  1
#define LV_FONT_DEFAULT        &lv_font_montserrat_20
#define LV_USE_THEME_DEFAULT   1
#define LV_THEME_DEFAULT_DARK  1

// Not in the firmware: LVGL's copy of LodePNG, to write the pictures.
#define LV_USE_LODEPNG 1

#endif
