/*
 * Fuzzes a Custom layout page: the reader, then where the parts go and how their lines break. The
 * first two bytes choose the page's size and the font's letters, and the rest is the page's `data`.
 *
 * Whatever is accepted must be within every limit, be placed inside the space it was given with
 * nothing negative, take little work, and have its lines broken exactly as breaking them word by word
 * would, which is how crates/hub-protocol/src/layout.rs does it.
 */
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "dh_layout.h"
#include "dh_limits.h"

#define CHECK(c) \
    do { \
        if (!(c)) { \
            abort(); \
        } \
    } while (0)

static dh_layout layout;
static dh_placed placed[DH_LAYOUT_MAX_PARTS];
static dh_text_scratch scratch;

typedef struct {
    bool even; /* every letter as wide as the next */
    uint64_t letters;
} font;

/* More letters are never narrower than fewer. */
static int measure(void *ctx, const char *s, size_t n, uint8_t size, bool strong)
{
    font *f = ctx;
    if (s == NULL) {
        return size + size / 4;
    }
    CHECK(n > 0 && ((unsigned char)s[0] & 0xC0u) != 0x80u);
    int width = 0;
    for (size_t i = 0; i < n; i++) {
        if (((unsigned char)s[i] & 0xC0u) != 0x80u) {
            width += f->even ? size / 2 : (int)((unsigned char)s[i] % 7u) * size / 7 + strong;
            f->letters++;
        }
    }
    return width;
}

static size_t trimmed(const char *s, size_t n)
{
    while (n > 0 && s[n - 1] == ' ') {
        n--;
    }
    return n;
}

static bool fits(const char *s, size_t n, const dh_placed *at, font *f)
{
    n = trimmed(s, n);
    return n == 0 || measure(f, s, n, at->size, at->strong) <= at->w;
}

/* Where the first line of s[0..n) ends, found one word at a time. */
static size_t line_end(const char *s, size_t n, const dh_placed *at, font *f)
{
    size_t end = 0;
    while (end < n) {
        size_t next = end + 1;
        while (next < n && !strchr(" ,.;:-_)]}", s[next - 1])) {
            next++;
        }
        bool space = next == end + 1 && s[end] == ' ';
        if (!space && !fits(s, next, at, f)) {
            if (end > 0) {
                return end;
            }
            for (size_t i = 1; i < next; i++) {
                size_t to = i + 1;
                if (((unsigned char)s[i] & 0xC0u) == 0x80u || s[i] == ' ') {
                    continue;
                }
                while (to < next && ((unsigned char)s[to] & 0xC0u) == 0x80u) {
                    to++;
                }
                if (!fits(s, to, at, f)) {
                    return i;
                }
            }
        }
        end = next;
    }
    return n;
}

static void check_words(const dh_layout_part *p, const dh_placed *at, font *f)
{
    const char *s = layout.words + p->words_at;
    CHECK(p->words_len > 0 && (size_t)p->words_at + p->words_len < sizeof layout.words);
    CHECK(s[p->words_len] == '\0' && strlen(s) == p->words_len);
    CHECK(p->known || (strcmp(s, "\xe2\x80\x93") == 0 && p->colour == DH_COLOUR_QUIET));
    CHECK(p->align <= DH_ALIGN_END && p->size >= 16 && p->size <= 88);
    if (p->type == DH_PART_TEXT) {
        CHECK(dh_text_check((const uint8_t *)s, p->words_len, DH_MAX_TEXT_CHARS, &scratch) ==
              DH_TEXT_OK);
    } else {
        CHECK(p->words_len <= 1 + 16 + 20 + 1 + 32);
    }
    CHECK(at->size >= 16 && at->size <= p->size && at->strong == p->strong);

    int32_t lines = 0;
    size_t left = p->words_len;
    while (left > 0) {
        size_t next = 0;
        size_t n = dh_layout_line(s, left, at->w, at->size, at->strong, measure, f, &next);
        CHECK(next > 0 && next <= left && n == trimmed(s, next));
        CHECK(next == line_end(s, left, at, f));
        s += next;
        left -= next;
        lines++;
    }
    CHECK(at->h == lines * measure(f, NULL, 0, at->size, at->strong));
}

/* A container's parts are inside it, and it has as many as it may. */
static void check_children(size_t i)
{
    const dh_layout_part *p = &layout.parts[i];
    const dh_placed *at = &placed[i];
    size_t children = 0;
    for (size_t c = i + 1; c < p->end; c = layout.parts[c].end) {
        const dh_placed *in = &placed[c];
        CHECK(in->x >= at->x && in->x + in->w <= at->x + at->w);
        CHECK(in->y >= at->y && in->y + in->h <= at->y + at->h);
        CHECK(layout.parts[c].end > c && layout.parts[c].end <= p->end);
        CHECK(p->type != DH_PART_ROW || layout.parts[c].type != DH_PART_ROW);
        children++;
    }
    CHECK(children >= 1 && (p->type != DH_PART_ROW || children <= DH_LAYOUT_MAX_ROW_PARTS));
    CHECK(p->gap <= DH_LAYOUT_MAX_GAP && p->align <= DH_ALIGN_END);
}

int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size)
{
    if (size < 2) {
        return 0;
    }
    const int width = (data[0] >> 1) * 4, height = data[1] * 2;
    font f = {(data[0] & 1u) == 0, 0};
    data += 2;
    size -= 2;

    dh_json_doc doc;
    dh_json_value root;
    if (dh_json_parse(&doc, data, size, NULL, &root) != DH_JSON_OK ||
        dh_layout_read(&doc, root, &layout, &scratch) != DH_LAYOUT_OK) {
        return 0;
    }
    CHECK(layout.count >= 1 && layout.count <= DH_LAYOUT_MAX_PARTS);
    CHECK(layout.gap <= DH_LAYOUT_MAX_GAP);

    bool scrolls = false;
    int high = dh_layout_place(&layout, width, height, measure, &f, placed, &scrolls);
    CHECK(high > 0);
    /* The work grows with the words and their fonts, not with their square. */
    CHECK(f.letters <= 200u * (uint64_t)sizeof layout.words);
    int room = scrolls ? width - DH_LAYOUT_SCROLL_BAR_ROOM : width;
    room = room < 0 ? 0 : room;

    size_t open[DH_LAYOUT_MAX_DEPTH], depth = 0;
    for (size_t i = 0; i < layout.count; i++) {
        const dh_layout_part *p = &layout.parts[i];
        const dh_placed *at = &placed[i];
        while (depth > 0 && i >= layout.parts[open[depth - 1]].end) {
            depth--;
        }
        CHECK(at->x >= 0 && at->w >= 0 && at->x + at->w <= room);
        CHECK(at->y >= 0 && at->h > 0 && at->y + at->h <= high);
        CHECK(p->share <= DH_LAYOUT_MAX_SHARE && p->colour <= DH_COLOUR_BAD);
        CHECK((depth > 0 && layout.parts[open[depth - 1]].type == DH_PART_ROW) || p->share == 1);
        CHECK(p->type <= DH_PART_COLUMN);
        switch ((dh_part_type)p->type) {
        case DH_PART_TEXT:
        case DH_PART_NUMBER:
            CHECK(p->end == i + 1);
            check_words(p, at, &f);
            break;
        case DH_PART_BAR:
            CHECK(p->end == i + 1 && p->thousandths <= 1000 && (p->known || p->thousandths == 0));
            CHECK(at->h == (p->thin ? DH_LAYOUT_THIN_BAR_HEIGHT : DH_LAYOUT_BAR_HEIGHT));
            break;
        case DH_PART_BOX:
        case DH_PART_ROW:
        case DH_PART_COLUMN:
            CHECK(depth < DH_LAYOUT_MAX_DEPTH);
            check_children(i);
            for (size_t k = 0; k < depth; k++) {
                CHECK(p->type == DH_PART_COLUMN || layout.parts[open[k]].type != p->type);
            }
            open[depth++] = i;
            break;
        }
    }
    return 0;
}
