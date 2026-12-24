// A stand-in for ESP-IDF's header of this name, with what storage_key.c names. Only
// nvs_flash_get_default_security_scheme() is ever called here (by storage_key_assess()).
#pragma once

#include "esp_err.h"

typedef struct {
    unsigned char eky[32];
    unsigned char tky[32];
} nvs_sec_cfg_t;

typedef struct {
    int scheme_id;
    void *scheme_data;
    esp_err_t (*nvs_flash_key_gen)(const void *scheme_data, nvs_sec_cfg_t *cfg);
    esp_err_t (*nvs_flash_read_cfg)(const void *scheme_data, nvs_sec_cfg_t *cfg);
} nvs_sec_scheme_t;

nvs_sec_scheme_t *nvs_flash_get_default_security_scheme(void);
esp_err_t nvs_flash_generate_keys_v2(nvs_sec_scheme_t *scheme, nvs_sec_cfg_t *cfg);
esp_err_t nvs_flash_read_security_cfg_v2(nvs_sec_scheme_t *scheme, nvs_sec_cfg_t *cfg);
esp_err_t nvs_flash_secure_init_partition(const char *partition, nvs_sec_cfg_t *cfg);
