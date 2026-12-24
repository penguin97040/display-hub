/* See dh_layout.h. */
#include "dh_layout.h"

#include <string.h>

/* Not written yet: every part gets an empty rectangle at the top left. */
int dh_layout_place(const dh_layout *l, int width, int height, dh_measure m, void *ctx,
                    dh_placed out[], bool *scrolls)
{
    (void)width;
    (void)height;
    (void)m;
    (void)ctx;
    memset(out, 0, l->count * sizeof out[0]);
    for (size_t i = 0; i < l->count; i++) {
        out[i].size = l->parts[i].size;
        out[i].strong = l->parts[i].strong;
    }
    *scrolls = false;
    return 0;
}

/* Not written yet: everything on one line. */
size_t dh_layout_line(const char *s, size_t n, int width, uint8_t size, bool strong, dh_measure m,
                      void *ctx, size_t *next)
{
    (void)s;
    (void)width;
    (void)size;
    (void)strong;
    (void)m;
    (void)ctx;
    *next = n;
    return n;
}
