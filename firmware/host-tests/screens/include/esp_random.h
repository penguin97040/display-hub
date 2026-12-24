// A stand-in for ESP-IDF's header of this name: storage_key.c includes it, and nothing here
// calls it.
#pragma once

#include <stddef.h>

void esp_fill_random(void *out, size_t size);
