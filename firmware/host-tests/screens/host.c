// The board's stand-in. See host.h.

#include "host.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "bootloader_random.h"
#include "dh_crypto.h"
#include "efuse_report.h"
#include "esp_heap_caps.h"
#include "esp_random.h"
#include "esp_timer.h"
#include "lvgl.h"
#include "nvs_sec_provider.h"
#include "src/libs/lodepng/lodepng.h"

// ---- The clock: it moves only in host_run() ----

static uint32_t s_ms = 1000;

int64_t esp_timer_get_time(void)
{
    return (int64_t)s_ms * 1000;
}

static uint32_t tick(void)
{
    return s_ms;
}

void host_run(uint32_t ms)
{
    for (uint32_t gone = 0; gone < ms; gone += 5) {
        s_ms += 5;
        lv_timer_handler();
    }
}

// ---- Memory ----

void *heap_caps_malloc(size_t size, uint32_t caps)
{
    (void)caps;
    return malloc(size);
}

void *heap_caps_calloc(size_t n, size_t size, uint32_t caps)
{
    (void)caps;
    return calloc(n, size);
}

void *heap_caps_realloc(void *p, size_t size, uint32_t caps)
{
    (void)caps;
    return realloc(p, size);
}

void heap_caps_free(void *p)
{
    free(p);
}

// The board's 8 MB of PSRAM: nothing here depends on it.
size_t heap_caps_get_total_size(uint32_t caps)
{
    (void)caps;
    return 8u * 1024 * 1024;
}

size_t heap_caps_get_free_size(uint32_t caps)
{
    return heap_caps_get_total_size(caps);
}

size_t heap_caps_get_minimum_free_size(uint32_t caps)
{
    return heap_caps_get_total_size(caps);
}

size_t heap_caps_get_largest_free_block(uint32_t caps)
{
    return heap_caps_get_total_size(caps);
}

bool heap_caps_check_integrity_all(bool print_errors)
{
    (void)print_errors;
    return true;
}

// ---- What storage_key.c asks of ESP-IDF ----
//
// Only the scheme is ever asked for. Everything that would make or read a key stops the program.

static void never(const char *what)
{
    fprintf(stderr, "%s was called, and it has no stand-in here\n", what);
    abort();
}

static esp_err_t no_key(const void *scheme_data, nvs_sec_cfg_t *cfg)
{
    (void)scheme_data;
    (void)cfg;
    never("a key function");
    return ESP_FAIL;
}

static bool s_hmac_scheme = true;

void host_set_hmac_scheme(bool there)
{
    s_hmac_scheme = there;
}

nvs_sec_scheme_t *nvs_flash_get_default_security_scheme(void)
{
    static nvs_sec_config_hmac_t config = {.hmac_key_id = STORAGE_KEY_BLOCK};
    static nvs_sec_scheme_t scheme = {
        .scheme_id = NVS_SEC_SCHEME_HMAC,
        .scheme_data = &config,
        .nvs_flash_key_gen = no_key,
        .nvs_flash_read_cfg = no_key,
    };
    return s_hmac_scheme ? &scheme : NULL;
}

esp_err_t nvs_flash_generate_keys_v2(nvs_sec_scheme_t *scheme, nvs_sec_cfg_t *cfg)
{
    return no_key(scheme, cfg);
}

esp_err_t nvs_flash_read_security_cfg_v2(nvs_sec_scheme_t *scheme, nvs_sec_cfg_t *cfg)
{
    return no_key(scheme, cfg);
}

esp_err_t nvs_flash_secure_init_partition(const char *partition, nvs_sec_cfg_t *cfg)
{
    return no_key(partition, cfg);
}

void esp_fill_random(void *out, size_t size)
{
    (void)out;
    (void)size;
    never("esp_fill_random");
}

void bootloader_random_enable(void)
{
    never("bootloader_random_enable");
}

void bootloader_random_disable(void)
{
    never("bootloader_random_disable");
}

void efuse_report_read(efuse_report_t *report)
{
    (void)report;
    never("efuse_report_read");
}

void efuse_report_log(const efuse_report_t *report, const char *when)
{
    (void)report;
    (void)when;
}

bool efuse_report_same_but_key(const efuse_report_t *before, const efuse_report_t *after, int key)
{
    (void)before;
    (void)after;
    (void)key;
    return true;
}

const char *esp_err_to_name(esp_err_t err)
{
    return err == ESP_OK ? "ESP_OK" : "an error";
}

// ---- The screen and the finger ----

static uint16_t s_pixels[SCREEN_HEIGHT][SCREEN_WIDTH];
static lv_point_t s_finger;
static bool s_touching;

static void flushed(lv_display_t *display, const lv_area_t *area, uint8_t *pixels)
{
    (void)area;
    (void)pixels;
    lv_display_flush_ready(display);
}

static void read_finger(lv_indev_t *indev, lv_indev_data_t *data)
{
    (void)indev;
    data->point = s_finger;
    data->state = s_touching ? LV_INDEV_STATE_PRESSED : LV_INDEV_STATE_RELEASED;
}

void host_start(void)
{
    lv_init();
    lv_tick_set_cb(tick);
    lv_display_t *display = lv_display_create(SCREEN_WIDTH, SCREEN_HEIGHT);
    lv_display_set_color_format(display, LV_COLOR_FORMAT_RGB565);
    lv_display_set_flush_cb(display, flushed);
    lv_display_set_buffers(display, s_pixels, NULL, sizeof(s_pixels),
                           LV_DISPLAY_RENDER_MODE_DIRECT);
    lv_indev_t *finger = lv_indev_create();
    lv_indev_set_type(finger, LV_INDEV_TYPE_POINTER);
    lv_indev_set_read_cb(finger, read_finger);
}

// Longer than LVGL's time between two looks at the finger (33 ms).
#define FINGER_STEP_MS 40

static void drag(int dx, int dy, int steps)
{
    const lv_point_t from = s_finger;
    s_touching = true;
    host_run(FINGER_STEP_MS);
    for (int i = 1; i <= steps; i++) {
        s_finger.x = from.x + dx * i / steps;
        s_finger.y = from.y + dy * i / steps;
        host_run(FINGER_STEP_MS);
    }
}

static void let_go(void)
{
    s_touching = false;
    host_run(1000);
}

void host_swipe_left(void)
{
    s_finger = (lv_point_t){SCREEN_WIDTH - 60, SCREEN_HEIGHT / 2};
    drag(-240, 0, 6);
    let_go();
}

void host_drag_up(int pixels)
{
    s_finger = (lv_point_t){SCREEN_WIDTH / 2, SCREEN_HEIGHT - 60};
    drag(0, -pixels, 20);
    // Still for a moment, so the page isn't thrown on when the finger lifts.
    host_run(500);
    let_go();
}

bool host_save_png(const char *path)
{
    static uint8_t rgb[SCREEN_HEIGHT * SCREEN_WIDTH * 3];
    lv_refr_now(NULL);
    uint8_t *to = rgb;
    for (int y = 0; y < SCREEN_HEIGHT; y++) {
        for (int x = 0; x < SCREEN_WIDTH; x++) {
            const unsigned p = s_pixels[y][x];
            const unsigned r = p >> 11, g = (p >> 5) & 63u, b = p & 31u;
            *to++ = (uint8_t)(r << 3 | r >> 2);
            *to++ = (uint8_t)(g << 2 | g >> 4);
            *to++ = (uint8_t)(b << 3 | b >> 2);
        }
    }
    unsigned char *png = NULL;
    size_t size = 0;
    if (lodepng_encode24(&png, &size, rgb, SCREEN_WIDTH, SCREEN_HEIGHT) != 0) {
        return false;
    }
    FILE *file = fopen(path, "wb");
    bool ok = file != NULL && fwrite(png, 1, size, file) == size;
    if (file != NULL && fclose(file) != 0) {
        ok = false;
    }
    lv_free(png);
    return ok;
}

// ---- What dh_core asks of dh_crypto.c, which is left out: no screen checks a signature ----

void dh_sha256_begin(dh_sha256 *s)
{
    (void)s;
    never("dh_sha256_begin");
}

void dh_sha256_update(dh_sha256 *s, const uint8_t *data, size_t len)
{
    (void)s;
    (void)data;
    (void)len;
    never("dh_sha256_update");
}

bool dh_sha256_finish(dh_sha256 *s, uint8_t digest[DH_SHA256_LEN])
{
    (void)s;
    (void)digest;
    never("dh_sha256_finish");
    return false;
}

void dh_sha256_abandon(dh_sha256 *s)
{
    (void)s;
    never("dh_sha256_abandon");
}

bool dh_p256_key_valid(const uint8_t key[DH_P256_KEY_LEN])
{
    (void)key;
    never("dh_p256_key_valid");
    return false;
}

bool dh_p256_verify(const uint8_t key[DH_P256_KEY_LEN], const uint8_t digest[DH_SHA256_LEN],
                    const uint8_t signature[DH_P256_SIGNATURE_LEN])
{
    (void)key;
    (void)digest;
    (void)signature;
    never("dh_p256_verify");
    return false;
}
