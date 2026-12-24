#include "test_pages.h"

#ifdef DH_TEST_PAGES

#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

static const char *TAG = "test-pages";

void test_pages_run(const storage_facts_t *facts, const storage_key_status_t *key,
                    const hub_status_t *hub, const storage_fw_facts_t *fw, hub_pages_t *pages)
{
    (void)facts;
    (void)key;
    (void)hub;
    (void)fw;
    (void)pages;
    ESP_LOGW(TAG, "TEST BUILD: no built-in pages yet");
    while (true) {
        vTaskDelay(pdMS_TO_TICKS(1000));
    }
}

#endif
