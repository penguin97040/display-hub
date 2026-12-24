// A stand-in for ESP-IDF's header of this name: the HMAC scheme's settings.
#pragma once

#include "nvs_flash.h"

#define NVS_SEC_SCHEME_HMAC 1

typedef struct {
    int hmac_key_id;
} nvs_sec_config_hmac_t;
