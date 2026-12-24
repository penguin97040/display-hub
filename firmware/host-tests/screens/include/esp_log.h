// A stand-in for ESP-IDF's header of this name: errors and warnings are printed, the rest isn't.
#pragma once

#include <stdio.h>

#define DH_SCREENS_LOG(show, tag, ...)          \
    do {                                        \
        if (show) {                             \
            fprintf(stderr, "%s: ", (tag));     \
            fprintf(stderr, __VA_ARGS__);       \
            fprintf(stderr, "\n");              \
        }                                       \
    } while (0)

#define ESP_LOGE(tag, ...) DH_SCREENS_LOG(1, tag, __VA_ARGS__)
#define ESP_LOGW(tag, ...) DH_SCREENS_LOG(1, tag, __VA_ARGS__)
#define ESP_LOGI(tag, ...) DH_SCREENS_LOG(0, tag, __VA_ARGS__)
