// Pictures of the display's own screens, one PNG a scene:
//   dh_screens <folder> [scene ...]     every scene, or the ones named
//   dh_screens --list
//
// The screen code keeps its state in static variables, as firmware may, so each scene is drawn by
// a new run of this program.

#include <process.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "efuse_report.h"
#include "host.h"
#include "lvgl.h"
#include "scenes.h"

static hub_pages_t s_pages;

// Puts a sizing file's layout into a snapshot of one page, in place. False if it isn't as
// expected: its layout comes after "height" and before "scrolls", as protocol/v1/layout/ has it.
static bool page_of_sizing_file(char *body, size_t room)
{
    static char layout[DH_MAX_SNAPSHOT_BYTES + 1];
    const char *start = strstr(body, "\n  \"layout\": ");
    const char *end = strstr(body, ",\n  \"scrolls\"");
    if (start == NULL || end == NULL || end < start) {
        return false;
    }
    start += strlen("\n  \"layout\": ");
    snprintf(layout, sizeof(layout), "%.*s", (int)(end - start), start);
    const int len = snprintf(
        body, room,
        "{\"protocol_version\": 1, \"message_type\": \"dashboard.snapshot\","
        " \"generated_at\": \"2026-11-10T20:00:00Z\", \"refresh_after_seconds\": 300, \"pages\": ["
        "{\"id\": \"sizing\", \"title\": \"Sizing file\", \"kind\": \"layout\","
        " \"data_quality\": \"demo\", \"updated_at\": \"2026-11-10T19:55:00Z\","
        " \"stale_after_seconds\": 1800, \"note\": null, \"data\": %s}]}",
        layout);
    return len > 0 && (size_t)len < room;
}

static bool read_snapshot(const char *name)
{
    static char body[DH_MAX_SNAPSHOT_BYTES + 1];
    static dh_text_scratch scratch;
    char path[1024];
    if (strncmp(name, "v1/", 3) == 0) {
        snprintf(path, sizeof(path), "%s/%s", DH_PROTOCOL_DIR, name + 3);
    } else {
        snprintf(path, sizeof(path), "%s/%s", DH_SNAPSHOT_DIR, name);
    }
    FILE *file = fopen(path, "rb");
    if (file == NULL) {
        fprintf(stderr, "can't open %s\n", path);
        return false;
    }
    body[fread(body, 1, sizeof(body) - 1, file)] = '\0';
    fclose(file);
    if (strncmp(name, "v1/layout/", 10) == 0 && !page_of_sizing_file(body, sizeof(body))) {
        fprintf(stderr, "%s: not a sizing file\n", name);
        return false;
    }
    const dh_response r = dh_read_response(200, (const uint8_t *)body, strlen(body), NULL,
                                           &s_pages.snapshot, &scratch);
    if (r.outcome != DH_OUTCOME_SHOW) {
        fprintf(stderr, "%s: the firmware can't read it (%s)\n", name, dh_outcome_name(r.outcome));
        return false;
    }
    s_pages.has_snapshot = true;
    return true;
}

// The chip's readings, for the storage key's real check. K1 to K4 are about a key that is there,
// the rest about a chip that should have none yet. False if the check gives another code.
static bool read_chip(int chip, storage_key_status_t *key)
{
    static efuse_report_t efuse;
    efuse.block0_read = true;
    efuse_key_report_t *key5 = &efuse.keys[STORAGE_KEY_BLOCK];
    if (chip <= 4) {
        *key5 = (efuse_key_report_t){
            .purpose = ESP_EFUSE_KEY_PURPOSE_HMAC_UP,
            .read_protected = true,
            .write_protected = true,
            .purpose_locked = true,
            .reads_as_zeros = true,
        };
    } else {
        *key5 = (efuse_key_report_t){.purpose = ESP_EFUSE_KEY_PURPOSE_USER, .reads_as_zeros = true};
    }
    switch (chip) {
    case CHIP_GOOD:
        break;
    case STORAGE_KEY_CODE_BUILD:
        host_set_hmac_scheme(false);
        break;
    case STORAGE_KEY_CODE_KEY_DAMAGED:
        efuse.damaged_blocks = 1u << (4 + STORAGE_KEY_BLOCK);
        break;
    case STORAGE_KEY_CODE_KEY_READABLE:
        key5->read_protected = false;
        break;
    case STORAGE_KEY_CODE_KEY_NOT_LOCKED:
        key5->purpose_locked = false;
        break;
    case STORAGE_KEY_CODE_OTHER_PURPOSE:
        key5->purpose = ESP_EFUSE_KEY_PURPOSE_SECURE_BOOT_DIGEST0;
        break;
    case STORAGE_KEY_CODE_KEY_UNFINISHED:
        key5->reads_as_zeros = false;
        break;
    case STORAGE_KEY_CODE_NOT_EMPTY: // always with K8
        key5->reads_as_zeros = false;
        key5->read_protected = true;
        break;
    case STORAGE_KEY_CODE_ALREADY_LOCKED:
        key5->write_protected = true;
        break;
    case STORAGE_KEY_CODE_ANOTHER_KEY:
        efuse.keys[0].purpose = ESP_EFUSE_KEY_PURPOSE_HMAC_UP;
        break;
    case STORAGE_KEY_CODE_READ_PROTECT_LOCKED:
        efuse.write_disable = 1;
        break;
    case STORAGE_KEY_CODE_USB_OFF:
        efuse.usb_download_disabled = true;
        break;
    case STORAGE_KEY_CODE_SECURE_DOWNLOAD:
        efuse.secure_download_mode = true;
        break;
    case STORAGE_KEY_CODE_SECURE_BOOT:
        efuse.secure_boot_on = true;
        break;
    case STORAGE_KEY_CODE_FLASH_ENCRYPTION:
        efuse.flash_encryption_on = true;
        break;
    case STORAGE_KEY_CODE_EFUSE_DAMAGED:
        efuse.damaged_blocks = 1;
        break;
    case STORAGE_KEY_CODE_EFUSE_UNREADABLE:
        efuse.block0_read = false;
        break;
    default: // CHIP_MUCH_WRONG
        key5->purpose = ESP_EFUSE_KEY_PURPOSE_SECURE_BOOT_DIGEST0;
        key5->write_protected = true;
        efuse.keys[0].purpose = ESP_EFUSE_KEY_PURPOSE_HMAC_UP;
        efuse.write_disable = 1;
        efuse.usb_download_disabled = true;
        efuse.secure_download_mode = true;
        efuse.secure_boot_on = true;
        efuse.flash_encryption_on = true;
        break;
    }
    storage_key_assess(&efuse, key);
    if (chip == CHIP_GOOD || chip == CHIP_MUCH_WRONG) {
        return true;
    }
    if (key->blocker_count == 0 || key->codes[0] != chip) {
        fprintf(stderr, "K%d: the storage key's check says something else\n", chip);
        return false;
    }
    return true;
}

static bool draw(const scene_t *scene, const char *folder)
{
    storage_key_status_t key;
    host_start();
    if (!read_chip(scene->chip, &key)) {
        return false;
    }
    if (scene->snapshot != NULL && !read_snapshot(scene->snapshot)) {
        return false;
    }
    s_pages.saved = scene->saved;
    // Everything arrives a second after the start, and the picture is taken held_s later.
    s_pages.received_ms = 1000;

    ui_start(DH_VERSION, NULL);
    ui_show_state(&scene->storage, &key, &scene->hub, &scene->fw, &s_pages, scene->note,
                  scene->kept_note, scene->kept_line);
    host_run(100);

    int swipes = scene->swipes;
    if (swipes == TO_STATUS) {
        swipes = (int)s_pages.snapshot.page_count;
    }
    for (int i = 0; i < swipes; i++) {
        host_swipe_left();
    }
    if (scene->drag_up > 0) {
        host_drag_up(scene->drag_up);
    }
    // Ages are brought up to date every 30 seconds.
    host_run((uint32_t)scene->held_s * 1000);
    if (scene->call == CALL_RESET_COUNTDOWN) {
        ui_show_reset_countdown(7);
    } else if (scene->call == CALL_RESET_ERASING) {
        ui_show_reset_erasing();
    }
    host_run(100);

    char path[1024];
    snprintf(path, sizeof(path), "%s/%s.png", folder, scene->name);
    if (!host_save_png(path)) {
        fprintf(stderr, "can't write %s\n", path);
        return false;
    }
    printf("%s\n", scene->name);
    return true;
}

static const scene_t *find(const char *name)
{
    for (size_t i = 0; i < scene_count; i++) {
        if (strcmp(scenes[i].name, name) == 0) {
            return &scenes[i];
        }
    }
    return NULL;
}

int main(int argc, char **argv)
{
    if (argc == 2 && strcmp(argv[1], "--list") == 0) {
        for (size_t i = 0; i < scene_count; i++) {
            printf("%s\n", scenes[i].name);
        }
        return 0;
    }
    if (argc < 2) {
        fprintf(stderr, "usage: dh_screens <folder> [scene ...] | --list\n");
        return 2;
    }
    if (argc == 3) {
        const scene_t *scene = find(argv[2]);
        if (scene == NULL) {
            fprintf(stderr, "no scene is called %s\n", argv[2]);
            return 2;
        }
        return draw(scene, argv[1]) ? 0 : 1;
    }

    // _spawnv joins the arguments with spaces, so the folder goes in quotes.
    char folder[1024];
    snprintf(folder, sizeof(folder), "\"%s\"", argv[1]);
    int failed = 0;
    const size_t count = argc > 2 ? (size_t)argc - 2 : scene_count;
    for (size_t i = 0; i < count; i++) {
        const char *name = argc > 2 ? argv[i + 2] : scenes[i].name;
        const char *args[] = {"dh_screens", folder, name, NULL};
        const intptr_t result = _spawnv(_P_WAIT, _pgmptr, args);
        if (result != 0) {
            fprintf(stderr, "%s FAILED (%lld)\n", name, (long long)result);
            failed++;
        }
    }
    printf("%zu scenes, %d failed\n", count, failed);
    return failed == 0 ? 0 : 1;
}
