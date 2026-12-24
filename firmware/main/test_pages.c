// TEST ONLY. See test_pages.h.

#include "test_pages.h"

#ifdef DH_TEST_PAGES

#include <stdlib.h>
#include <string.h>

#include "board/board.h"
#include "driver/gpio.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_lvgl_port.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "freertos/task.h"
#include "ui.h"

static const char *TAG = "test-pages";

// The pages, as a hub sends them, with ' in place of " to be readable here. In order: today's
// meter, to compare with; the three examples of a Custom layout; 32 parts that all fit on the
// screen; 32 parts nested as deep as they may be, with every size of number, a long word and a
// long text; four long texts side by side, one with room for only one letter a line, so breaking
// lines and a very tall page are timed; and a part this firmware doesn't know, which must be a
// card and nothing worse.
static const char PAGES[] =
    "{'protocol_version':1,'message_type':'dashboard.snapshot',"
    "'generated_at':'2026-11-10T20:00:00Z','refresh_after_seconds':300,'pages':[{'id':'meter',"
    "'title':'Usage meters','kind':'meter','data_quality':'demo',"
    "'updated_at':'2026-11-10T19:55:00Z','stale_after_seconds':1800,'data':{'items':[{'id':'a',"
    "'label':'Five-hour limit','percent':42.0,'resets_at':'2026-11-10T21:30:00Z'},{'id':'b',"
    "'label':'Weekly limit','percent':93.5,'resets_at':'2026-11-13T00:00:00Z'},{'id':'c',"
    "'label':'Extra usage','percent':null}]}},"
    "{'id':'weather','title':'Weather','kind':'layout','data_quality':'demo',"
    "'updated_at':'2026-11-10T19:55:00Z','stale_after_seconds':1800,"
    "'data':{'parts':[{'type':'row','parts':[{'type':'number','value':14,'unit':'°','size':72,"
    "'width':'fit'},{'type':'column','parts':[{'type':'text','text':'Showers','size':'title'},"
    "{'type':'text','text':'Feels like 11°','colour':'quiet'}],'width':1}],'gap':16},"
    "{'type':'row','parts':[{'type':'box','parts':[{'type':'text','text':'Thu','size':'small',"
    "'colour':'quiet','align':'centre'},{'type':'number','value':16,'unit':'°','size':30,"
    "'align':'centre'},{'type':'text','text':'Cloud','size':'small','colour':'quiet',"
    "'align':'centre'}]},{'type':'box','parts':[{'type':'text','text':'Fri','size':'small',"
    "'colour':'quiet','align':'centre'},{'type':'number','value':18,'unit':'°','size':30,"
    "'align':'centre'},{'type':'text','text':'Sunny','size':'small','colour':'quiet',"
    "'align':'centre'}]},{'type':'box','parts':[{'type':'text','text':'Sat','size':'small',"
    "'colour':'quiet','align':'centre'},{'type':'number','value':12,'unit':'°','size':30,"
    "'align':'centre'},{'type':'text','text':'Rain','size':'small','colour':'quiet',"
    "'align':'centre'}]}],'gap':8,'align':'top'},{'type':'row','parts':[{'type':'text',"
    "'text':'Rain today','width':1},{'type':'number','value':70,'unit':'%','size':'body-bold',"
    "'width':'fit'}]},{'type':'bar','percent':70}]}},"
    "{'id':'power','title':'Home power','kind':'layout','data_quality':'demo',"
    "'updated_at':'2026-11-10T19:55:00Z','stale_after_seconds':1800,'data':{'gap':16,"
    "'parts':[{'type':'row','parts':[{'type':'column','parts':[{'type':'text','text':'Solar now',"
    "'colour':'quiet'},{'type':'number','value':3.2,'decimals':1,'unit':'kW','size':48,"
    "'colour':'good'}]},{'type':'column','parts':[{'type':'text','text':'House now',"
    "'colour':'quiet'},{'type':'number','value':1.4,'decimals':1,'unit':'kW','size':48}]}],"
    "'align':'top'},{'type':'box','parts':[{'type':'row','parts':[{'type':'text',"
    "'text':'Battery','width':1},{'type':'number','value':82,'unit':'%','size':'title',"
    "'width':'fit'}]},{'type':'bar','percent':82,'colour':'good'},{'type':'text',"
    "'text':'Full in about 50 minutes','size':'small','colour':'quiet'}],'gap':10},{'type':'row',"
    "'parts':[{'type':'text','text':'Power bill so far','colour':'quiet','width':1},"
    "{'type':'number','value':64.1,'prefix':'$','decimals':2,'size':'title','width':'fit'}]}]}},"
    "{'id':'server','title':'Home server','kind':'layout','data_quality':'demo',"
    "'updated_at':'2026-11-10T19:55:00Z','stale_after_seconds':1800,'data':{'gap':16,"
    "'parts':[{'type':'text','text':'Backup drive is nearly full','size':'body-bold',"
    "'colour':'warning'},{'type':'column','parts':[{'type':'row','parts':[{'type':'text',"
    "'text':'Photo storage','width':1},{'type':'number','value':61,'unit':'%','size':'body-bold',"
    "'width':'fit'}]},{'type':'bar','percent':61,'thin':true}],'gap':6},{'type':'column',"
    "'parts':[{'type':'row','parts':[{'type':'text','text':'Backup drive','width':1},"
    "{'type':'number','value':93,'unit':'%','size':'body-bold','width':'fit'}]},{'type':'bar',"
    "'percent':93,'thin':true,'colour':'warning'}],'gap':6},{'type':'column',"
    "'parts':[{'type':'row','parts':[{'type':'text','text':'Memory','width':1},{'type':'number',"
    "'value':48,'unit':'%','size':'body-bold','width':'fit'}]},{'type':'bar','percent':48,"
    "'thin':true}],'gap':6},{'type':'column','parts':[{'type':'row','parts':[{'type':'text',"
    "'text':'Processor','width':1},{'type':'number','value':12,'unit':'%','size':'body-bold',"
    "'width':'fit'}]},{'type':'bar','percent':12,'thin':true}],'gap':6}]}},"
    "{'id':'32-on-screen','title':'Every room','kind':'layout','data_quality':'demo',"
    "'updated_at':'2026-11-10T19:55:00Z','stale_after_seconds':1800,'data':{'gap':8,"
    "'parts':[{'type':'row','parts':[{'type':'text','text':'Kitchen','size':'small'},"
    "{'type':'bar','percent':12,'thin':true},{'type':'number','value':18.5,'decimals':1,"
    "'unit':'°','size':'body-bold','width':'fit'}]},{'type':'row','parts':[{'type':'text',"
    "'text':'Lounge','size':'small'},{'type':'bar','percent':34,'thin':true},{'type':'number',"
    "'value':20.1,'decimals':1,'unit':'°','size':'body-bold','width':'fit'}]},{'type':'row',"
    "'parts':[{'type':'text','text':'Bedroom','size':'small'},{'type':'bar','percent':56,"
    "'thin':true},{'type':'number','value':17.9,'decimals':1,'unit':'°','size':'body-bold',"
    "'width':'fit'}]},{'type':'row','parts':[{'type':'text','text':'Study','size':'small'},"
    "{'type':'bar','percent':78,'thin':true},{'type':'number','value':19.4,'decimals':1,"
    "'unit':'°','size':'body-bold','width':'fit'}]},{'type':'row','parts':[{'type':'text',"
    "'text':'Garage','size':'small'},{'type':'bar','percent':90,'thin':true},{'type':'number',"
    "'value':11.2,'decimals':1,'unit':'°','size':'body-bold','width':'fit'}]},{'type':'row',"
    "'parts':[{'type':'text','text':'Laundry','size':'small'},{'type':'bar','percent':23,"
    "'thin':true},{'type':'number','value':16.3,'decimals':1,'unit':'°','size':'body-bold',"
    "'width':'fit'}]},{'type':'row','parts':[{'type':'text','text':'Hallway','size':'small'},"
    "{'type':'bar','percent':45,'thin':true},{'type':'number','value':18.8,'decimals':1,"
    "'unit':'°','size':'body-bold','width':'fit'}]},{'type':'row','parts':[{'type':'text',"
    "'text':'Shed','size':'small'},{'type':'bar','percent':67,'thin':true},{'type':'number',"
    "'value':9.7,'decimals':1,'unit':'°','size':'body-bold','width':'fit'}]}]}},"
    "{'id':'worst','title':'The worst case there is','kind':'layout','data_quality':'demo',"
    "'updated_at':'2026-11-10T19:55:00Z','stale_after_seconds':1800,'data':{'gap':8,"
    "'parts':[{'type':'row','parts':[{'type':'number','value':-1234.5,'decimals':1,'unit':'°',"
    "'size':88},{'type':'column','parts':[{'type':'text','text':'Wednesday','size':'title'},"
    "{'type':'text','text':'Mostly cloudy','size':'large'}]}]},{'type':'box',"
    "'parts':[{'type':'row','parts':[{'type':'column','parts':[{'type':'text','text':'Upstairs',"
    "'size':'small'},{'type':'number','value':123456,'size':48},{'type':'bar','percent':31,"
    "'thin':true}]},{'type':'column','parts':[{'type':'text','text':'Downstairs','size':'small'},"
    "{'type':'number','value':7890,'size':48},{'type':'bar','percent':62,'thin':true}]},"
    "{'type':'column','parts':[{'type':'text','text':'Outside','size':'small'},{'type':'number',"
    "'value':-5,'size':48},{'type':'bar','percent':93,'thin':true}]}]}]},{'type':'row',"
    "'parts':[{'type':'box','parts':[{'type':'number','value':36,'unit':'%','size':72},"
    "{'type':'text','text':'Humidity'}]},{'type':'box','parts':[{'type':'number','value':1013,"
    "'size':60},{'type':'text','text':'Pressure'}]}]},{'type':'text',"
    "'text':'Taumatawhakatangihangakoauauotamateaturipukakapikimaungahoronukupokaiwhenuakitanatah"
    "u','size':'large'},{'type':'row','parts':[{'type':'text',"
    "'text':'Taumatawhakatangihangakoauauotamateaturi'},{'type':'number',"
    "'value':1000000000000000.0,'size':'title','width':'fit'}]},{'type':'bar','percent':100,"
    "'colour':'bad'},{'type':'text','text':'The quick brown fox jumps over the lazy dog: 12345678"
    "90. Pack my box with five dozen liquor jugs; how vexingly quick daft zebras jump! Ngā mihi n"
    "ui ki a koutou katoa, ā, kia pai tō rā. Sphinx of black quartz,"
    " judge my vow (please). The quick brown fox jumps over the lazy dog: 12','size':'small',"
    "'colour':'quiet'}]}},"
    "{'id':'tall-narrow','title':'One letter a line','kind':'layout','data_quality':'demo','updat"
    "ed_at':'2026-11-10T19:55:00Z','stale_after_seconds':1800,'data':{'parts':[{'type':'row','gap"
    "':32,'align':'top','parts':[{'type':'box','width':5,'parts':[{'type':'text','size':'large','"
    "text':'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefghijklmnopqrstuvw"
    "xyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0"
    "123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefghijklmnopqrstu"
    "vwxyzABCDEF'}]},{'type':'box','width':12,'parts':[{'type':'text','size':'large','text':'The "
    "tide is high at ten past nine, and the wind turns to the south after lunch. Bring the washin"
    "g in before then, feed the hens, and leave the side gate shut. The tide is high at ten past "
    "nine, and the wind turns to the south after lunch. Bring the washing in before then, feed th"
    "'}]},{'type':'box','width':12,'parts':[{'type':'text','size':'large','text':'The tide is hig"
    "h at ten past nine, and the wind turns to the south after lunch. Bring the washing in before"
    " then, feed the hens, and leave the side gate shut. The tide is high at ten past nine, and t"
    "he wind turns to the south after lunch. Bring the washing in before then, feed th'}]},{'type"
    "':'box','width':12,'parts':[{'type':'text','size':'large','text':'The tide is high at ten pa"
    "st nine, and the wind turns to the south after lunch. Bring the washing in before then, feed"
    " the hens, and leave the side gate shut. The tide is high at ten past nine, and the wind tur"
    "ns to the south after lunch. Bring the washing in before then, feed th'}]}]}]}},"
    "{'id':'unknown-part','title':'A part from later','kind':'layout','data_quality':'demo',"
    "'updated_at':'2026-11-10T19:55:00Z','stale_after_seconds':1800,"
    "'data':{'parts':[{'type':'text','text':'Never shown'},{'type':'dial','value':3}]}}]}";

// ---- The status screens, one after another ----

typedef struct {
    const char *name;
    storage_facts_t storage;
    hub_status_t hub;
    storage_fw_facts_t fw;
    enum { KEY_GOOD, KEY_READABLE, KEY_MUCH_WRONG } key;
    enum { SHOW_STATE, SHOW_COUNTDOWN, SHOW_ERASING } show;
} status_screen_t;

#define SET_UP    .storage = {.set_up = true, .hub_hosts = 1, .wifi_set = true, .enrolled = true}
#define HUB(...)  SET_UP, .hub = {__VA_ARGS__}
#define ENDED(...) HUB(.state = HUB_ONLINE), .fw = {__VA_ARGS__}
#define STOPPED(why) .storage = {.state = STORAGE_NOT_STARTED, .stop = (why)}

static const status_screen_t SCREENS[] = {
    {"updating", HUB(.state = HUB_ONLINE, .update = HUB_UPDATE_DOWNLOADING)},
    {"updating-restart", HUB(.state = HUB_ONLINE, .update = HUB_UPDATE_RESTARTING)},
    {"updating-unsure", HUB(.state = HUB_ONLINE, .update = HUB_UPDATE_RESTARTING_TO_SETTLE)},
    {"finishing", HUB(.state = HUB_JOINING_WIFI), .fw = {.on_trial = true}},
    {"finishing-no-wifi",
     HUB(.state = HUB_TROUBLE, .problem = DH_PROBLEM_UNREACHABLE, .detail = HUB_DETAIL_WIFI),
     .fw = {.on_trial = true}},
    {"finishing-no-way-back", HUB(.state = HUB_TROUBLE, .problem = DH_PROBLEM_UNREACHABLE),
     .fw = {.on_trial = true, .no_way_back = true}},
    {"installed", ENDED(.last_result = DH_FW_REPORT_INSTALLED)},
    {"rolled-back", ENDED(.last_result = DH_FW_REPORT_ROLLED_BACK)},
    {"failed", ENDED(.last_result = DH_FW_REPORT_FAILED, .last_reason = DH_FW_REASON_DOWNLOAD)},
    {"refused-no-keys",
     ENDED(.last_result = DH_FW_REPORT_REFUSED, .last_reason = DH_FW_REASON_NO_TRUSTED_KEYS)},
    {"refused-too-big",
     ENDED(.last_result = DH_FW_REPORT_REFUSED, .last_reason = DH_FW_REASON_TOO_LARGE)},
    {"updates-stopped", ENDED(.stopped = true)},
    {"storage-one-code", .storage = {.state = STORAGE_NO_KEY}, .key = KEY_READABLE},
    {"storage-several-codes", .storage = {.state = STORAGE_NO_KEY}, .key = KEY_MUCH_WRONG},
    {"storage-not-started", STOPPED(STORAGE_STOP_NOT_STARTED)},
    {"storage-erase-unfinished", STOPPED(STORAGE_STOP_ERASE_UNFINISHED)},
    {"storage-erase-unsure", STOPPED(STORAGE_STOP_ERASE_UNSURE)},
    {"storage-erased", STOPPED(STORAGE_STOP_ERASED)},
    {"storage-write-failed", STOPPED(STORAGE_STOP_WRITE)},
    {"storage-unusable", .storage = {.state = STORAGE_FAILED}},
    {"restart-first", .fw = {.stopped = true}},
    {"reset-may-have-failed",
     .storage = {.set_up = true, .reset_unfinished = true, .reset_unsure = true}},
    {"reset-not-finished", .storage = {.set_up = true, .reset_unfinished = true}},
    {"setup-unreadable", .storage = {.set_up = true, .setup_unreadable = true}},
    {"reset-countdown", SET_UP, .show = SHOW_COUNTDOWN},
    {"reset-erasing", SET_UP, .show = SHOW_ERASING},
    {"waiting-for-setup", .show = SHOW_STATE},
    {"joining-wifi", HUB(.state = HUB_JOINING_WIFI)},
    {"no-hub", HUB(.state = HUB_TROUBLE, .problem = DH_PROBLEM_UNREACHABLE)},
    {"no-wifi",
     HUB(.state = HUB_TROUBLE, .problem = DH_PROBLEM_UNREACHABLE, .detail = HUB_DETAIL_WIFI)},
    {"wrong-hub", HUB(.state = HUB_TROUBLE, .problem = DH_PROBLEM_WRONG_HUB)},
    {"removed", HUB(.state = HUB_NEEDS_SETUP, .problem = DH_PROBLEM_NEEDS_SETUP,
                    .detail = HUB_DETAIL_REVOKED)},
};
#define SCREEN_COUNT (sizeof(SCREENS) / sizeof(SCREENS[0]))

// What the storage key's real check makes of a chip with this wrong. Made up, not read: nothing
// here touches the chip's own eFuses.
static void made_up_key(const status_screen_t *screen, storage_key_status_t *key)
{
    static efuse_report_t chip; // off the stack
    memset(&chip, 0, sizeof(chip));
    chip.block0_read = true;
    efuse_key_report_t *k = &chip.keys[STORAGE_KEY_BLOCK];
    k->purpose = ESP_EFUSE_KEY_PURPOSE_HMAC_UP;
    k->read_protected = screen->key == KEY_GOOD;
    k->write_protected = true;
    k->purpose_locked = true;
    k->reads_as_zeros = true;
    if (screen->key == KEY_MUCH_WRONG) {
        k->purpose = ESP_EFUSE_KEY_PURPOSE_SECURE_BOOT_DIGEST0;
        chip.keys[0].purpose = ESP_EFUSE_KEY_PURPOSE_HMAC_UP;
        chip.write_disable = 1;
        chip.usb_download_disabled = true;
        chip.secure_download_mode = true;
        chip.secure_boot_on = true;
        chip.flash_encryption_on = true;
    }
    memset(key, 0, sizeof(*key));
    storage_key_assess(&chip, key);
}

// ---- Timing a swipe ----
//
// From the moment LVGL calls the finger's movement a swipe, which is when ui.c starts to change
// the page, to the end of the refresh that draws the new one. (The last strip of pixels is then
// still on its way to the screen: a millisecond or two.)

typedef struct {
    uint8_t view; // the page's place in the row; the status screen comes after the last
    uint32_t built_ms, drawn_ms;
} timing_t;

static QueueHandle_t s_timings;
static size_t s_views;
// Only LVGL's task touches these once the pages are up.
static size_t s_view;
static int64_t s_swiped_us;
static int64_t s_drawing_us;

static void on_swipe(lv_event_t *e)
{
    (void)e;
    lv_indev_t *finger = lv_indev_active();
    if (finger == NULL || s_views == 0) {
        return;
    }
    // As ui.c moves along the row.
    const lv_dir_t dir = lv_indev_get_gesture_dir(finger);
    if (dir == LV_DIR_LEFT && s_view + 1 < s_views) {
        s_view++;
    } else if (dir == LV_DIR_RIGHT && s_view > 0) {
        s_view--;
    } else {
        return;
    }
    s_swiped_us = esp_timer_get_time();
    s_drawing_us = 0;
}

static void on_draw_start(lv_event_t *e)
{
    (void)e;
    if (s_swiped_us != 0 && s_drawing_us == 0) {
        s_drawing_us = esp_timer_get_time();
    }
}

static void on_draw_end(lv_event_t *e)
{
    (void)e;
    if (s_swiped_us == 0 || s_drawing_us == 0) {
        return; // a refresh with nothing in it, before the new page is there
    }
    const timing_t t = {
        .view = (uint8_t)s_view,
        .built_ms = (uint32_t)((s_drawing_us - s_swiped_us) / 1000),
        .drawn_ms = (uint32_t)((esp_timer_get_time() - s_swiped_us) / 1000),
    };
    s_swiped_us = 0;
    xQueueSend(s_timings, &t, 0);
}

// One line for each page drawn, always starting the same way.
static void log_timing(const timing_t *t, const hub_pages_t *pages)
{
    static bool seen[DH_MAX_PAGES + 1];
    const size_t count = pages->snapshot.page_count;
    const TaskHandle_t screen = xTaskGetHandle("taskLVGL");
    ESP_LOGI(TAG,
             "TEST-PAGE %s %s drawn_ms=%u built_ms=%u free_internal=%u least_internal=%u "
             "free_psram=%u screen_stack_unused=%u",
             t->view < count ? pages->snapshot.pages[t->view].id : "status",
             seen[t->view] ? "again" : "first", (unsigned)t->drawn_ms, (unsigned)t->built_ms,
             (unsigned)heap_caps_get_free_size(MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT),
             (unsigned)heap_caps_get_minimum_free_size(MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT),
             (unsigned)heap_caps_get_free_size(MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT),
             screen != NULL ? (unsigned)uxTaskGetStackHighWaterMark(screen) : 0u);
    seen[t->view] = true;
}

// ---- A finger that swipes by itself ----

static volatile int32_t s_finger_x;
static volatile bool s_touching;

static void read_finger(lv_indev_t *indev, lv_indev_data_t *data)
{
    (void)indev;
    data->point.x = s_finger_x;
    data->point.y = BOARD_SCREEN_HEIGHT / 2;
    data->state = s_touching ? LV_INDEV_STATE_PRESSED : LV_INDEV_STATE_RELEASED;
}

static void swipe(bool left)
{
    const int32_t from = left ? BOARD_SCREEN_WIDTH - 60 : 60;
    const int32_t step = left ? -40 : 40;
    for (int i = 0; i <= 6; i++) {
        s_finger_x = from + step * i;
        s_touching = true;
        vTaskDelay(pdMS_TO_TICKS(40)); // longer than LVGL's time between two looks at a finger
    }
    s_touching = false;
}

// Every page once from left to right, and back.
static void tour(const hub_pages_t *pages)
{
    lv_indev_t *finger = NULL;
    if (lvgl_port_lock(0)) {
        finger = lv_indev_create();
        if (finger != NULL) {
            lv_indev_set_type(finger, LV_INDEV_TYPE_POINTER);
            lv_indev_set_read_cb(finger, read_finger);
        }
        lvgl_port_unlock();
    }
    if (finger == NULL) {
        ESP_LOGE(TAG, "TEST-PAGE no memory to swipe by itself; swipe by hand");
        return;
    }
    const size_t steps = 2 * (s_views - 1);
    for (size_t i = 0; i < steps; i++) {
        swipe(i < steps / 2);
        timing_t t;
        if (xQueueReceive(s_timings, &t, pdMS_TO_TICKS(5000)) == pdTRUE) {
            log_timing(&t, pages);
        } else {
            ESP_LOGE(TAG, "TEST-PAGE swipe %u drew nothing in 5 seconds", (unsigned)i + 1);
        }
        vTaskDelay(pdMS_TO_TICKS(700));
    }
    if (lvgl_port_lock(0)) {
        lv_indev_delete(finger);
        lvgl_port_unlock();
    }
}

// ---- Putting them up ----

static bool read_pages(hub_pages_t *pages)
{
    char *body = heap_caps_malloc(sizeof(PAGES), MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    dh_text_scratch *scratch =
        heap_caps_malloc(sizeof(*scratch), MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    bool ok = false;
    if (body != NULL && scratch != NULL) {
        const size_t len = sizeof(PAGES) - 1;
        for (size_t i = 0; i < len; i++) {
            body[i] = PAGES[i] == '\'' ? '"' : PAGES[i];
        }
        const int64_t start_us = esp_timer_get_time();
        const dh_response r =
            dh_read_response(200, (const uint8_t *)body, len, NULL, &pages->snapshot, scratch);
        ok = r.outcome == DH_OUTCOME_SHOW;
        ESP_LOGI(TAG, "TEST-PAGES read %u pages in %u ms (%s), %u bytes held",
                 ok ? (unsigned)pages->snapshot.page_count : 0u,
                 (unsigned)((esp_timer_get_time() - start_us) / 1000), dh_outcome_name(r.outcome),
                 (unsigned)sizeof(*pages));
    }
    free(body);
    free(scratch);
    return ok;
}

// Every page as it is first shown: the first one, with the hub answering.
static void show_pages(const storage_key_status_t *key, const hub_pages_t *pages)
{
    static const status_screen_t online = {"pages", HUB(.state = HUB_ONLINE, .has_snapshot = true)};
    if (lvgl_port_lock(0)) {
        s_view = 0;
        s_views = pages->snapshot.page_count + 1;
        s_swiped_us = 0;
        ui_show_state(&online.storage, key, &online.hub, &online.fw, pages, NULL, NULL, NULL);
        lvgl_port_unlock();
    }
}

static void show_status(size_t n, const hub_pages_t *no_pages)
{
    const status_screen_t *screen = &SCREENS[n];
    static storage_key_status_t key;
    made_up_key(screen, &key);
    if (lvgl_port_lock(0)) {
        s_views = 0; // no row to swipe along
        ui_show_state(&screen->storage, &key, &screen->hub, &screen->fw, no_pages, NULL, NULL,
                      NULL);
        if (screen->show == SHOW_COUNTDOWN) {
            ui_show_reset_countdown(7);
        } else if (screen->show == SHOW_ERASING) {
            ui_show_reset_erasing();
        }
        lvgl_port_unlock();
    }
    ESP_LOGI(TAG, "TEST-SCREEN %u of %u: %s", (unsigned)n + 1, (unsigned)SCREEN_COUNT,
             screen->name);
}

// Logged as the least this task has had left so far. It draws nothing itself after the first
// screen, but it builds and places a page whenever the hub's pages change (main.c, show_state).
static void log_main_stack(const char *after)
{
    ESP_LOGI(TAG, "TEST-STACK after %s main_stack_unused=%u", after,
             (unsigned)uxTaskGetStackHighWaterMark(NULL));
}

// Has this task place the two hardest layouts, each as the only page, and then puts all the pages
// back. After the tour, so that the letters it meets don't make the timings there look better.
// `spare` is empty before and after.
static void place_on_this_task(const storage_key_status_t *key, const hub_pages_t *pages,
                               hub_pages_t *spare)
{
    static const char *const hardest[] = {"worst", "tall-narrow"};
    for (size_t n = 0; n < sizeof(hardest) / sizeof(hardest[0]); n++) {
        for (size_t i = 0; i < pages->snapshot.page_count; i++) {
            if (strcmp(pages->snapshot.pages[i].id, hardest[n]) != 0 || !lvgl_port_lock(0)) {
                continue;
            }
            spare->snapshot.generated_at = pages->snapshot.generated_at;
            spare->snapshot.refresh_after_seconds = pages->snapshot.refresh_after_seconds;
            spare->snapshot.page_count = 1;
            spare->snapshot.pages[0] = pages->snapshot.pages[i];
            spare->received_ms = pages->received_ms;
            spare->content_seq = pages->content_seq + 1 + (uint32_t)n;
            spare->has_snapshot = true;
            show_pages(key, spare);
            lvgl_port_unlock();
            log_main_stack(hardest[n]);
            vTaskDelay(pdMS_TO_TICKS(1000));
        }
    }
    // By way of a screen without pages, so the row starts again at its first page.
    if (lvgl_port_lock(0)) {
        memset(spare, 0, sizeof(*spare));
        static const status_screen_t none = {.name = "none"};
        ui_show_state(&none.storage, key, &none.hub, &none.fw, spare, NULL, NULL, NULL);
        show_pages(key, pages);
        lvgl_port_unlock();
    }
}

static void stop(const char *why)
{
    ESP_LOGE(TAG, "TEST-PAGES stopped: %s", why);
    while (true) {
        vTaskDelay(pdMS_TO_TICKS(1000));
    }
}

void test_pages_run(const storage_facts_t *facts, const storage_key_status_t *key,
                    const hub_status_t *hub, const storage_fw_facts_t *fw, hub_pages_t *pages)
{
    // Every screen here is drawn from made-up facts, whatever this board holds.
    (void)facts;
    (void)hub;
    (void)fw;
    ESP_LOGW(TAG, "TEST BUILD: built-in pages. No setup, no Wi-Fi and no hub");
    if (pages == NULL) {
        stop("the screen didn't start, or there was no memory for its pages");
    }
    hub_pages_t *no_pages =
        heap_caps_calloc(1, sizeof(*no_pages), MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    s_timings = xQueueCreate(8, sizeof(timing_t));
    if (no_pages == NULL || s_timings == NULL) {
        stop("out of memory");
    }
    bool ready = false;
    if (lvgl_port_lock(0)) {
        ready = read_pages(pages);
        pages->has_snapshot = ready;
        pages->content_seq = 1;
        pages->received_ms = esp_timer_get_time() / 1000;
        // After ui.c's own, so a swipe has already been acted on when it is timed.
        lv_obj_t *screen = lv_screen_active();
        lv_obj_add_event_cb(screen, on_swipe, LV_EVENT_GESTURE, NULL);
        lv_display_t *display = lv_obj_get_display(screen);
        lv_display_add_event_cb(display, on_draw_start, LV_EVENT_RENDER_START, NULL);
        lv_display_add_event_cb(display, on_draw_end, LV_EVENT_REFR_READY, NULL);
        lvgl_port_unlock();
    }
    if (!ready) {
        stop("the built-in pages can't be read");
    }
    log_main_stack("reading");
    show_pages(key, pages);
    log_main_stack("the first page");
    vTaskDelay(pdMS_TO_TICKS(1000));
    tour(pages);
    place_on_this_task(key, pages, no_pages);
    ESP_LOGI(TAG, "TEST-PAGES done: swipe by hand, or press BOOT for the status screens");

    // The BOOT button's own task isn't running, so it is read here.
    const gpio_config_t button = {
        .pin_bit_mask = 1ULL << BOARD_BOOT_BUTTON_GPIO,
        .mode = GPIO_MODE_INPUT,
        .pull_up_en = GPIO_PULLUP_ENABLE,
    };
    if (gpio_config(&button) != ESP_OK) {
        ESP_LOGE(TAG, "the BOOT button can't be read: pages only");
    }
    size_t next = 0;
    bool was_down = false;
    while (true) {
        timing_t t;
        if (xQueueReceive(s_timings, &t, pdMS_TO_TICKS(50)) == pdTRUE) {
            log_timing(&t, pages);
        }
        const bool down = gpio_get_level(BOARD_BOOT_BUTTON_GPIO) == 0;
        if (down && !was_down) {
            if (next < SCREEN_COUNT) {
                show_status(next++, no_pages);
            } else {
                next = 0;
                show_pages(key, pages);
                ESP_LOGI(TAG, "TEST-PAGES back to the pages");
            }
        }
        was_down = down;
    }
}

#endif
