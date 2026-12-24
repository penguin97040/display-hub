/*
 * Tests for dh_layout: how the parts of a Custom layout page are placed.
 */
#include <stdio.h>
#include <string.h>

#include "dh_layout.h"

static int checks, failures;

#define CHECK(c) \
    do { \
        checks++; \
        if (!(c)) { \
            failures++; \
            fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #c); \
        } \
    } while (0)

/* The pretend font of protocol/v1/layout: every letter is half its size wide. */
static int pretend(void *ctx, const char *s, size_t n, uint8_t size, bool strong)
{
    (void)ctx;
    (void)strong;
    if (s == NULL) {
        return size;
    }
    int letters = 0;
    for (size_t i = 0; i < n; i++) {
        letters += ((unsigned char)s[i] & 0xC0) != 0x80;
    }
    return letters * size / 2;
}

static void test_no_parts(void)
{
    static dh_layout l;
    dh_placed placed[DH_LAYOUT_MAX_PARTS];
    bool scrolls = true;
    memset(&l, 0, sizeof l);
    CHECK(dh_layout_place(&l, 336, 293, pretend, NULL, placed, &scrolls) == 0);
    CHECK(!scrolls);
}

int main(void)
{
    test_no_parts();
    printf("%d checks, %d failures\n", checks, failures);
    return failures ? 1 : 0;
}
