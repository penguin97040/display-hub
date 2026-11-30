// The read-only facts about the firmware and the board. See report.h.

#include "report.h"

#include <inttypes.h>
#include <stdio.h>
#include <string.h>

#include "esp_app_desc.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_ota_ops.h"
#include "esp_partition.h"

static const char *TAG = "report";

static const char *yes_no(bool value)
{
    return value ? "yes" : "no";
}

// What the OTA data says about `running` now. Read again for each log, because the firmware
// marks itself good (or the trial ends) after start-up.
static const char *boot_record_of(const esp_partition_t *running)
{
    // After a first install the OTA data is blank, so it has no entry for the running slot.
    esp_ota_img_states_t state;
    const esp_err_t err = esp_ota_get_state_partition(running, &state);
    if (err == ESP_ERR_NOT_FOUND) {
        return "blank (first install)";
    }
    if (err != ESP_OK) {
        return "unreadable";
    }
    switch (state) {
    case ESP_OTA_IMG_NEW:
        return "new";
    case ESP_OTA_IMG_PENDING_VERIFY:
        return "on trial";
    case ESP_OTA_IMG_VALID:
        return "marked good";
    case ESP_OTA_IMG_INVALID:
        return "marked bad";
    case ESP_OTA_IMG_ABORTED:
        return "aborted";
    default:
        return "not set";
    }
}

void system_report_read(system_report_t *report)
{
    *report = (system_report_t){0};
    const esp_app_desc_t *app = esp_app_get_description();
    report->version = app->version;
    for (size_t i = 0; i < (sizeof(report->build_id) - 1) / 2; i++) {
        snprintf(&report->build_id[2 * i], 3, "%02x", app->app_elf_sha256[i]);
    }
    report->boot_record = "unknown";

    const esp_partition_t *running = esp_ota_get_running_partition();
    if (running == NULL) {
        return;
    }
    report->running_known = true;
    strlcpy(report->running_label, running->label, sizeof(report->running_label));
    report->running_address = running->address;
    report->running_size = running->size;

    report->boot_record = boot_record_of(running);
}

void memory_report_read(memory_report_t *report)
{
    report->psram_free = heap_caps_get_free_size(MALLOC_CAP_SPIRAM);
    report->psram_total = heap_caps_get_total_size(MALLOC_CAP_SPIRAM);
    report->internal_free = heap_caps_get_free_size(MALLOC_CAP_INTERNAL);
    report->internal_smallest = heap_caps_get_minimum_free_size(MALLOC_CAP_INTERNAL);
}

void report_log(const board_t *board, const system_report_t *system, const efuse_report_t *efuse)
{
    ESP_LOGI(TAG, "--- Display Hub firmware %s (build %s) ---", system->version,
             system->build_id);
    if (system->running_known) {
        const esp_partition_t *running = esp_ota_get_running_partition();
        ESP_LOGI(TAG, "running from %s at 0x%08" PRIx32 " (%" PRIu32 " bytes); boot record: %s",
                 system->running_label, system->running_address, system->running_size,
                 running != NULL ? boot_record_of(running) : system->boot_record);
    } else {
        ESP_LOGW(TAG, "couldn't tell which partition is running");
    }

    ESP_LOGI(TAG, "board: %s; I/O expander: %s; screen: %s; touch: %s",
             board_revision_name(board->revision), board->expander_found ? "found" : "not found",
             board->display != NULL ? "running" : "failed", board->touch_ready ? "running" : "off");
    if (board->revision == BOARD_REVISION_V1) {
        ESP_LOGW(TAG, "V1 board: this firmware doesn't support it");
    }

    board_power_t power;
    board_read_power(&power);
    if (power.found) {
        ESP_LOGI(TAG,
                 "power chip AXP2101: USB power good %s; battery %s; charging %s; "
                 "DC-DC on 0x%02x; LDO on 0x%02x",
                 yes_no(power.usb_power_good), power.battery_present ? "present" : "none",
                 yes_no(power.charging), power.dcdc_on, power.ldo_on);
    } else {
        ESP_LOGW(TAG, "power chip AXP2101: not found (chip ID read 0x%02x)", power.chip_id);
    }

    memory_report_t mem;
    memory_report_read(&mem);
    ESP_LOGI(TAG,
             "memory: PSRAM free %" PRIu32 " of %" PRIu32 " KB; internal free %" PRIu32
             " KB (lowest %" PRIu32 " KB)",
             mem.psram_free / 1024, mem.psram_total / 1024, mem.internal_free / 1024,
             mem.internal_smallest / 1024);

    efuse_report_log(efuse, "as last read");
}
