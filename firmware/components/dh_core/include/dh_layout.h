/*
 * A Custom layout page (kind `layout`): its parts as a display holds them, and where each goes.
 *
 * The hub has already joined the figures to the design, so everything here is plain words and
 * numbers. The sizing rules are the ones in crates/hub-protocol/src/layout.rs, and the files in
 * protocol/v1/layout check that the two agree.
 *
 * Pure C: no heap and no recursion.
 */
#ifndef DH_LAYOUT_H
#define DH_LAYOUT_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "dh_json.h"
#include "dh_text.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Parts in one layout, counting rows, columns and boxes. */
#define DH_LAYOUT_MAX_PARTS 32
/* Containers inside one another, below the page itself. */
#define DH_LAYOUT_MAX_DEPTH 3
#define DH_LAYOUT_MAX_ROW_PARTS 4
#define DH_LAYOUT_MAX_GAP 32
#define DH_LAYOUT_MAX_SHARE 12
#define DH_LAYOUT_MAX_PREFIX_CHARS 4
/* Room for every word of a page, each run with a NUL after it. */
#define DH_LAYOUT_WORDS_BYTES 3072

/* Pixels: a bar's height, a thin bar's, and from a box's outside to its parts on every side (a 1-pixel
 * outline and 12 pixels of space). */
#define DH_LAYOUT_BAR_HEIGHT 12
#define DH_LAYOUT_THIN_BAR_HEIGHT 8
#define DH_LAYOUT_BOX_INSET 13
/* What a page that scrolls gives up on its right, for the scroll bar. */
#define DH_LAYOUT_SCROLL_BAR_ROOM 10

typedef enum {
    DH_PART_TEXT,
    DH_PART_NUMBER,
    DH_PART_BAR,
    DH_PART_BOX,
    DH_PART_ROW,
    DH_PART_COLUMN,
} dh_part_type;

/* Colours by name: the display decides what each looks like. */
typedef enum {
    DH_COLOUR_TEXT,
    DH_COLOUR_QUIET,
    DH_COLOUR_GOOD,
    DH_COLOUR_WARNING,
    DH_COLOUR_BAD,
} dh_layout_colour;

/* Across, for words. Down, for the parts of a row: top, middle, bottom. */
typedef enum {
    DH_ALIGN_START,  /* left; top */
    DH_ALIGN_MIDDLE, /* centre; middle */
    DH_ALIGN_END,    /* right; bottom */
} dh_layout_align;

/* A `share` that isn't one: the part is as wide as its words on one line ("fit"). */
#define DH_SHARE_FIT 0

/* One part. The parts are in the order they are written, each container just before what it
 * holds, so part i's descendants are parts i + 1 up to, but not including, `end`. */
typedef struct {
    uint8_t type;         /* a dh_part_type */
    uint8_t end;          /* one past its last descendant */
    uint8_t share;        /* of its row, 1 to 12, or DH_SHARE_FIT; 1 when it isn't in a row */
    uint8_t gap;          /* box, row, column: pixels between its parts */
    uint8_t align;        /* a dh_layout_align: text and number across, row down */
    uint8_t colour;       /* text, number, bar: a dh_layout_colour. Already DH_COLOUR_QUIET for words
                           * that aren't known, whatever the layout asks for */
    uint8_t size;         /* text, number: the size asked for, in pixels */
    bool strong;          /* text, number: semibold */
    bool known;           /* text, number, bar: false for null. `words` then holds a dash; a bar is
                           * drawn empty. Never draw 0. */
    bool thin;            /* bar */
    uint16_t thousandths; /* bar: how full, 0 to 1000 */
    /* text, number: what to draw, at `words_at` in the layout's `words`, with a NUL after it. A
     * number is already written out, its prefix and unit included. */
    uint16_t words_at, words_len;
} dh_layout_part;

typedef struct {
    uint8_t count; /* of parts */
    uint8_t gap;   /* pixels between the parts of the page itself */
    dh_layout_part parts[DH_LAYOUT_MAX_PARTS];
    char words[DH_LAYOUT_WORDS_BYTES];
} dh_layout;

typedef enum {
    DH_LAYOUT_OK,
    DH_LAYOUT_UNKNOWN_PART, /* a type of part this display doesn't know: an update may help */
    DH_LAYOUT_BAD,          /* anything else that breaks the rules */
} dh_layout_status;

/* Reads a layout page's `data`, a value of a document that has parsed, and checks every rule of it
 * (protocol/v1/layout/README.md, "Reading a layout"). The first problem in reading order decides
 * the answer. *out is only to be used with DH_LAYOUT_OK. */
dh_layout_status dh_layout_read(const dh_json_doc *doc, dh_json_value data, dh_layout *out,
                                dh_text_scratch *scratch);

/* How wide `n` bytes of UTF-8 are on one line, in pixels; or, with `s` NULL, how high a line of
 * that font is. dh_core holds no line heights of its own: the font's own is the only one used. */
typedef int (*dh_measure)(void *ctx, const char *s, size_t n, uint8_t size, bool strong);

/* Where one part goes, from the top left of the page's middle. `size` and `strong` are the font
 * to draw text or a number in, which may be smaller than the part asked for. */
typedef struct {
    int32_t y, h; /* a page's worth of words in a very narrow part is about 60,000 pixels high */
    int16_t x, w;
    uint8_t size;
    bool strong;
} dh_placed;

/* Places every part in a space `width` by `height`: out[i] is where l->parts[i] goes, so `out`
 * needs room for l->count. Returns the height of it all. *scrolls says whether that is more than
 * `height`; if so, everything was placed DH_LAYOUT_SCROLL_BAR_ROOM narrower. */
int dh_layout_place(const dh_layout *l, int width, int height, dh_measure m, void *ctx,
                    dh_placed out[], bool *scrolls);

/* The next line of `n` bytes of words in a space `width` wide, broken as dh_layout_place counted
 * it: with a part's words and its placed `w`, `size` and `strong`, the lines come to exactly its
 * `h`. Returns how many bytes to draw, and *next is where the line after it starts (`n` when this
 * is the last). For n > 0, *next is always more than 0. */
size_t dh_layout_line(const char *s, size_t n, int width, uint8_t size, bool strong, dh_measure m,
                      void *ctx, size_t *next);

#ifdef __cplusplus
}
#endif

#endif
