/*
 * See dh_layout.h. The rules are in protocol/v1/layout/README.md, and in Rust in
 * crates/hub-protocol/src/layout.rs.
 *
 * The parts are kept flat, each container just before what it holds, so nothing here recurses: a
 * pass from first to last sees every container before its parts, and a pass from last to first sees
 * every part before its container.
 */
#include "dh_layout.h"

#include <math.h>
#include <stdio.h>
#include <string.h>

#include "dh_limits.h"

#define LIT(s) s, (sizeof s - 1u)
#define COUNT(a) (sizeof(a) / sizeof(a)[0])

/* The space between parts when a layout doesn't say: at the root and in a row; in a box or column. */
#define DEFAULT_GAP 12
#define DEFAULT_INNER_GAP 4
#define DEFAULT_NUMBER_SIZE 48
/* The width a row keeps for each part it hasn't placed yet, and a bar's own width when it is "fit". */
#define LEAST_WIDTH 48
#define DASH "\xe2\x80\x93"

/* ----- reading ----- */

/* A field that is there and isn't null. */
static bool present(const dh_json_doc *doc, dh_json_value obj, const char *name, dh_json_value *v)
{
    return dh_json_object_find(doc, obj, name, strlen(name), v) > 0 &&
           dh_json_type_of(doc, *v) != DH_JSON_NULL;
}

/* A whole number, which may be written as 2.0. */
static bool whole_from(const dh_json_doc *doc, dh_json_value v, unsigned least, unsigned most,
                       uint8_t *out)
{
    if (dh_json_type_of(doc, v) != DH_JSON_NUMBER) {
        return false;
    }
    double x = dh_json_number_double(doc, v);
    if (!(x >= (double)least && x <= (double)most) || x != floor(x)) {
        return false;
    }
    *out = (uint8_t)x;
    return true;
}

/* An optional whole number: *out is left alone if it is absent. False if it is there and wrong. */
static bool whole(const dh_json_doc *doc, dh_json_value obj, const char *name, unsigned least,
                  unsigned most, uint8_t *out)
{
    dh_json_value v;
    return !present(doc, obj, name, &v) || whole_from(doc, v, least, most, out);
}

/* An optional number, with the same meaning of false. */
static bool number(const dh_json_doc *doc, dh_json_value obj, const char *name, double least,
                   double most, bool *has, double *out)
{
    dh_json_value v;
    *has = present(doc, obj, name, &v);
    if (!*has) {
        return true;
    }
    if (dh_json_type_of(doc, v) != DH_JSON_NUMBER) {
        return false;
    }
    *out = dh_json_number_double(doc, v);
    return *out >= least && *out <= most;
}

/* An optional name out of a list: *out is its place there. */
static bool named_from(const dh_json_doc *doc, dh_json_value v, const char *const names[],
                       size_t count, uint8_t *out)
{
    if (dh_json_type_of(doc, v) != DH_JSON_STRING) {
        return false;
    }
    for (size_t i = 0; i < count; i++) {
        if (dh_json_string_equals(doc, v, names[i], strlen(names[i]))) {
            *out = (uint8_t)i;
            return true;
        }
    }
    return false;
}

static bool named(const dh_json_doc *doc, dh_json_value obj, const char *name,
                  const char *const names[], size_t count, uint8_t *out)
{
    dh_json_value v;
    return !present(doc, obj, name, &v) || named_from(doc, v, names, count, out);
}

/* Optional words, which follow the text rules. */
static bool words(const dh_json_doc *doc, dh_json_value obj, const char *name, size_t max_chars,
                  char *buf, size_t cap, bool *has, size_t *len, dh_text_scratch *scratch)
{
    dh_json_value v;
    *len = 0;
    *has = present(doc, obj, name, &v);
    if (!*has) {
        return true;
    }
    return dh_json_type_of(doc, v) == DH_JSON_STRING && dh_json_string_length(doc, v) < cap &&
           dh_json_string_copy(doc, v, buf, cap, len) &&
           dh_text_check((const uint8_t *)buf, *len, max_chars, scratch) == DH_TEXT_OK;
}

/* In the order of dh_part_type, dh_layout_colour and dh_layout_align. */
static const char *const part_names[] = {"text", "number", "bar", "box", "row", "column"};
static const char *const colour_names[] = {"text", "quiet", "good", "warning", "bad"};
static const char *const align_names[] = {"left", "centre", "right"};
static const char *const row_align_names[] = {"top", "middle", "bottom"};

/* The named sizes, and the sizes in pixels that only a number can have. */
static const char *const size_names[] = {"small", "small-bold", "body",
                                         "body-bold", "large", "title"};
static const struct {
    uint8_t size;
    bool strong;
} named_sizes[] = {{16, false}, {16, true}, {20, false}, {20, true}, {24, false}, {26, true}};
#define SIZE_BODY 2
static const uint8_t number_pixels[] = {30, 38, 48, 60, 72, 88};

static bool read_size(const dh_json_doc *doc, dh_json_value obj, dh_layout_part *p)
{
    dh_json_value v;
    uint8_t which = SIZE_BODY;
    if (!present(doc, obj, "size", &v)) {
        if (p->type == DH_PART_NUMBER) {
            p->size = DEFAULT_NUMBER_SIZE;
            p->strong = true;
            return true;
        }
    } else if (p->type == DH_PART_NUMBER && dh_json_type_of(doc, v) == DH_JSON_NUMBER) {
        uint8_t pixels;
        if (!whole_from(doc, v, 0, UINT8_MAX, &pixels) ||
            !memchr(number_pixels, pixels, sizeof number_pixels)) {
            return false;
        }
        p->size = pixels;
        p->strong = true;
        return true;
    } else if (!named_from(doc, v, size_names, COUNT(size_names), &which)) {
        return false;
    }
    p->size = named_sizes[which].size;
    p->strong = named_sizes[which].strong;
    return true;
}

/* Adds to the words of the layout, and keeps a NUL after them. */
typedef struct {
    char *buf;
    size_t used;
} word_store;

static bool add_words(word_store *w, const char *s, size_t n)
{
    if (n >= DH_LAYOUT_WORDS_BYTES - w->used) {
        return false;
    }
    memcpy(w->buf + w->used, s, n);
    w->used += n;
    w->buf[w->used] = '\0';
    return true;
}

static bool read_text(const dh_json_doc *doc, dh_json_value v, dh_layout_part *p, word_store *w,
                      dh_text_scratch *scratch)
{
    size_t len;
    if (!words(doc, v, "text", DH_MAX_TEXT_CHARS, w->buf + w->used,
               DH_LAYOUT_WORDS_BYTES - w->used, &p->known, &len, scratch)) {
        return false;
    }
    w->used += len;
    return p->known || add_words(w, LIT(DASH));
}

/* A number's words: the sign, the prefix, the digits and the unit. */
static bool read_number(const dh_json_doc *doc, dh_json_value v, dh_layout_part *p, word_store *w,
                        dh_text_scratch *scratch)
{
    double value = 0.0;
    uint8_t decimals = 0;
    char prefix[DH_LAYOUT_MAX_PREFIX_CHARS * 4 + 1], unit[DH_MAX_UNIT_CHARS * 4 + 1], digits[32];
    bool has_prefix, has_unit;
    size_t prefix_len, unit_len;
    if (!number(doc, v, "value", -DH_MAX_BIG_NUMBER_ABS, DH_MAX_BIG_NUMBER_ABS, &p->known,
                &value) ||
        !whole(doc, v, "decimals", 0, DH_MAX_DECIMALS, &decimals) ||
        !words(doc, v, "prefix", DH_LAYOUT_MAX_PREFIX_CHARS, prefix, sizeof prefix, &has_prefix,
               &prefix_len, scratch) ||
        !words(doc, v, "unit", DH_MAX_UNIT_CHARS, unit, sizeof unit, &has_unit, &unit_len,
               scratch)) {
        return false;
    }
    if (!p->known) {
        return add_words(w, LIT(DASH));
    }
    int n = snprintf(digits, sizeof digits, "%.*f", (int)decimals, fabs(value));
    if (n <= 0 || (size_t)n >= sizeof digits) {
        return false;
    }
    /* A small negative figure that rounds to nothing has no sign. */
    if (value < 0.0 && strpbrk(digits, "123456789") && !add_words(w, LIT("-"))) {
        return false;
    }
    if ((has_prefix && !add_words(w, prefix, prefix_len)) || !add_words(w, digits, (size_t)n)) {
        return false;
    }
    if (!has_unit) {
        return true;
    }
    bool tight = strcmp(unit, "%") == 0 || strcmp(unit, "\xc2\xb0") == 0;
    return (tight || add_words(w, LIT(" "))) && add_words(w, unit, unit_len);
}

static bool read_bar(const dh_json_doc *doc, dh_json_value v, dh_layout_part *p)
{
    double percent = 0.0;
    dh_json_value thin;
    if (!number(doc, v, "percent", 0.0, 100.0, &p->known, &percent)) {
        return false;
    }
    if (present(doc, v, "thin", &thin)) {
        dh_json_type t = dh_json_type_of(doc, thin);
        if (t != DH_JSON_TRUE && t != DH_JSON_FALSE) {
            return false;
        }
        p->thin = t == DH_JSON_TRUE;
    }
    /* Times ten as a double, then to the nearest, as the reference does: 8.35 gives 84. */
    double tenths = percent * 10.0;
    p->thousandths = (uint16_t)round(tenths);
    return true;
}

/* A list of parts being read, and what it is inside of. */
typedef struct {
    dh_json_iter it;
    uint8_t container; /* the part whose list it is; not used for the page's own */
    bool is_row;
    bool in_row, in_box; /* at any depth */
} open_list;

/* Opens the `parts` of the page or of a container: at least one, and at most `most`. */
static bool open_parts(const dh_json_doc *doc, dh_json_value obj, size_t most, open_list *list)
{
    dh_json_value v;
    if (!present(doc, obj, "parts", &v) || dh_json_type_of(doc, v) != DH_JSON_ARRAY) {
        return false;
    }
    size_t n = dh_json_array_length(doc, v);
    return n >= 1 && n <= most && dh_json_array_begin(doc, v, &list->it);
}

/* A part's own fields, apart from the list inside it. */
static bool read_fields(const dh_json_doc *doc, dh_json_value v, dh_layout_part *p, bool row_part,
                        word_store *w, dh_text_scratch *scratch)
{
    dh_json_value width;
    p->share = 1;
    /* A row has no width: it can't be in a row. */
    if (p->type != DH_PART_ROW && present(doc, v, "width", &width)) {
        uint8_t share = DH_SHARE_FIT;
        bool fit = dh_json_type_of(doc, width) == DH_JSON_STRING &&
                   dh_json_string_equals(doc, width, LIT("fit"));
        if (!fit && !whole_from(doc, width, 1, DH_LAYOUT_MAX_SHARE, &share)) {
            return false;
        }
        if (row_part) {
            p->share = share;
        }
    }
    switch ((dh_part_type)p->type) {
    case DH_PART_TEXT:
    case DH_PART_NUMBER: {
        p->align = DH_ALIGN_START;
        p->words_at = (uint16_t)w->used;
        bool ok = p->type == DH_PART_TEXT ? read_text(doc, v, p, w, scratch)
                                          : read_number(doc, v, p, w, scratch);
        if (!ok || !read_size(doc, v, p) ||
            !named(doc, v, "colour", colour_names, COUNT(colour_names), &p->colour) ||
            !named(doc, v, "align", align_names, COUNT(align_names), &p->align)) {
            return false;
        }
        p->words_len = (uint16_t)(w->used - p->words_at);
        w->used++; /* the NUL */
        if (!p->known) {
            p->colour = DH_COLOUR_QUIET;
        }
        return w->used < DH_LAYOUT_WORDS_BYTES;
    }
    case DH_PART_BAR:
        return read_bar(doc, v, p) &&
               named(doc, v, "colour", colour_names, COUNT(colour_names), &p->colour);
    case DH_PART_ROW:
        p->gap = DEFAULT_GAP;
        p->align = DH_ALIGN_MIDDLE;
        return whole(doc, v, "gap", 0, DH_LAYOUT_MAX_GAP, &p->gap) &&
               named(doc, v, "align", row_align_names, COUNT(row_align_names), &p->align);
    case DH_PART_BOX:
    case DH_PART_COLUMN:
        p->gap = DEFAULT_INNER_GAP;
        return whole(doc, v, "gap", 0, DH_LAYOUT_MAX_GAP, &p->gap);
    }
    return false;
}

dh_layout_status dh_layout_read(const dh_json_doc *doc, dh_json_value data, dh_layout *out,
                                dh_text_scratch *scratch)
{
    open_list open[DH_LAYOUT_MAX_DEPTH + 1];
    size_t depth = 0; /* of open[]: the containers round the list being read */
    word_store store = {out->words, 0};

    memset(out, 0, sizeof *out);
    memset(open, 0, sizeof open);
    out->gap = DEFAULT_GAP;
    if (dh_json_type_of(doc, data) != DH_JSON_OBJECT ||
        !whole(doc, data, "gap", 0, DH_LAYOUT_MAX_GAP, &out->gap) ||
        !open_parts(doc, data, SIZE_MAX, &open[0])) {
        return DH_LAYOUT_BAD;
    }
    for (;;) {
        open_list *list = &open[depth];
        dh_json_value v, type;
        if (!dh_json_array_next(doc, &list->it, &v)) {
            if (depth == 0) {
                return DH_LAYOUT_OK;
            }
            out->parts[list->container].end = out->count;
            depth--;
            continue;
        }
        if (dh_json_type_of(doc, v) != DH_JSON_OBJECT || !present(doc, v, "type", &type) ||
            dh_json_type_of(doc, type) != DH_JSON_STRING) {
            return DH_LAYOUT_BAD;
        }
        uint8_t kind;
        if (!named_from(doc, type, part_names, COUNT(part_names), &kind)) {
            return DH_LAYOUT_UNKNOWN_PART;
        }
        if (out->count >= DH_LAYOUT_MAX_PARTS) {
            return DH_LAYOUT_BAD;
        }
        bool holds = kind == DH_PART_BOX || kind == DH_PART_ROW || kind == DH_PART_COLUMN;
        if (holds && (depth >= DH_LAYOUT_MAX_DEPTH || (kind == DH_PART_ROW && list->in_row) ||
                      (kind == DH_PART_BOX && list->in_box))) {
            return DH_LAYOUT_BAD;
        }
        uint8_t here = out->count++;
        dh_layout_part *p = &out->parts[here];
        p->type = kind;
        p->end = out->count;
        if (!read_fields(doc, v, p, list->is_row, &store, scratch)) {
            return DH_LAYOUT_BAD;
        }
        if (holds) {
            open_list *inner = &open[depth + 1];
            inner->container = here;
            inner->is_row = kind == DH_PART_ROW;
            inner->in_row = list->in_row || kind == DH_PART_ROW;
            inner->in_box = list->in_box || kind == DH_PART_BOX;
            if (!open_parts(doc, v, inner->is_row ? DH_LAYOUT_MAX_ROW_PARTS : SIZE_MAX, inner)) {
                return DH_LAYOUT_BAD;
            }
            depth++;
        }
    }
}

/* ----- words ----- */

/* How to measure, and in what space. */
typedef struct {
    dh_measure measure;
    void *ctx;
} ruler;

/* No font is near these: they only keep a sum of heights or widths inside an int32_t. */
#define MOST_LINE 1000
#define MOST_WIDTH 1000000

static int32_t between(int32_t x, int32_t least, int32_t most)
{
    return x < least ? least : x > most ? most : x;
}

static int32_t line_height(const ruler *r, uint8_t size, bool strong)
{
    return between(r->measure(r->ctx, NULL, 0, size, strong), 0, MOST_LINE);
}

/* The bytes of s[0..n) without the spaces at its end. */
static size_t without_spaces(const char *s, size_t n)
{
    while (n > 0 && s[n - 1] == ' ') {
        n--;
    }
    return n;
}

/* How wide s[0..n) is. Spaces at its end never count. */
static int32_t words_width(const ruler *r, const char *s, size_t n, uint8_t size, bool strong)
{
    n = without_spaces(s, n);
    return n == 0 ? 0 : between(r->measure(r->ctx, s, n, size, strong), 0, MOST_WIDTH);
}

/* A line can break after any of these, as everywhere else on the display. */
static bool breaks_after(char c)
{
    return c != '\0' && strchr(" ,.;:-_)]}", c) != NULL;
}

/* The first place at or after `at` where a letter starts, or n. */
static size_t letter_at(const char *s, size_t n, size_t at)
{
    while (at < n && ((unsigned char)s[at] & 0xC0u) == 0x80u) {
        at++;
    }
    return at < n ? at : n;
}

/* The next line, given that more letters are never narrower than fewer. Rather than measure word by
 * word, it finds how many letters fit by trying lengths that double and then halving the step, so a
 * line costs a few measurements about its own length however long the rest is. */
static size_t next_line(const ruler *r, const char *s, size_t n, int32_t width, uint8_t size,
                        bool strong, size_t *next)
{
    if (n == 0) {
        *next = 0;
        return 0;
    }
    /* s[0..fits) fits, or is one letter; s[0..over) doesn't fit. */
    size_t fits = letter_at(s, n, 1), over = 0, step = 8;
    while (fits < n) {
        size_t to = letter_at(s, n, step < n - fits ? fits + step : n);
        if (words_width(r, s, to, size, strong) > width) {
            over = to;
            break;
        }
        fits = to;
        step *= 2;
    }
    while (over > 0) {
        size_t to = letter_at(s, n, fits + (over - fits) / 2);
        if (to == fits || to >= over) {
            to = letter_at(s, n, fits + 1);
        }
        if (to >= over) {
            break;
        }
        if (words_width(r, s, to, size, strong) > width) {
            over = to;
        } else {
            fits = to;
        }
    }
    /* A space never starts a line. */
    while (fits < n && s[fits] == ' ') {
        fits++;
    }
    size_t end = fits;
    if (fits < n) {
        size_t word = fits;
        while (word > 0 && !breaks_after(s[word - 1])) {
            word--;
        }
        if (word > 0) {
            end = word; /* otherwise one word is wider than the line, and is split */
        }
    }
    *next = end;
    return without_spaces(s, end);
}

size_t dh_layout_line(const char *s, size_t n, int width, uint8_t size, bool strong, dh_measure m,
                      void *ctx, size_t *next)
{
    ruler r = {m, ctx};
    return next_line(&r, s, n, width, size, strong, next);
}

/* The display's own fonts, largest first. A step down never changes one kind to the other. */
static const uint8_t regular_sizes[] = {24, 20, 16};
static const uint8_t strong_sizes[] = {88, 72, 60, 48, 38, 30, 26, 20, 16};

/* Whether words need no smaller font: a number fits on one line, or a text's longest word does. */
static bool font_fits(const ruler *r, const dh_layout_part *p, const char *s, int32_t width,
                      uint8_t size)
{
    if (p->type == DH_PART_NUMBER) {
        return words_width(r, s, p->words_len, size, p->strong) <= width;
    }
    size_t from = 0;
    for (size_t i = 0; i < p->words_len; i++) {
        if (i + 1 == p->words_len || breaks_after(s[i])) {
            if (words_width(r, s + from, i + 1 - from, size, p->strong) > width) {
                return false;
            }
            from = i + 1;
        }
    }
    return true;
}

/* The size asked for, or the first smaller one that fits, or the smallest there is. */
static uint8_t step_down(const ruler *r, const dh_layout_part *p, const char *s, int32_t width)
{
    const uint8_t *sizes = p->strong ? strong_sizes : regular_sizes;
    size_t count = p->strong ? COUNT(strong_sizes) : COUNT(regular_sizes);
    for (size_t i = 0; i < count; i++) {
        if (sizes[i] <= p->size && font_fits(r, p, s, width, sizes[i])) {
            return sizes[i];
        }
    }
    return sizes[count - 1];
}

/* ----- placing ----- */

static bool has_words(const dh_layout_part *p)
{
    return p->type == DH_PART_TEXT || p->type == DH_PART_NUMBER;
}

/* The part after part i and everything in it. Always more than i, and at most the count. */
static size_t after(const dh_layout *l, size_t i)
{
    size_t end = l->parts[i].end;
    return end > i && end <= l->count ? end : i + 1;
}

/* How wide part `which` is, if it has all the room it wants. */
static int32_t natural_width(const dh_layout *l, size_t which, const ruler *r)
{
    int32_t wants[DH_LAYOUT_MAX_PARTS];
    for (size_t i = after(l, which); i-- > which;) {
        const dh_layout_part *p = &l->parts[i];
        int32_t all = 0, widest = 0;
        if (has_words(p)) {
            wants[i] = words_width(r, l->words + p->words_at, p->words_len, p->size, p->strong);
            continue;
        }
        if (p->type == DH_PART_BAR) {
            wants[i] = LEAST_WIDTH;
            continue;
        }
        for (size_t c = i + 1; c < after(l, i); c = after(l, c)) {
            all += wants[c] + (c > i + 1 ? p->gap : 0);
            widest = wants[c] > widest ? wants[c] : widest;
        }
        wants[i] = p->type == DH_PART_ROW   ? all
                   : p->type == DH_PART_BOX ? widest + 2 * DH_LAYOUT_BOX_INSET
                                            : widest;
    }
    return wants[which];
}

/* Gives each part of row `row` its place across. */
static void place_across(const dh_layout *l, size_t row, const ruler *r, dh_placed out[])
{
    const int32_t gap = l->parts[row].gap;
    const size_t end = after(l, row);
    int32_t unplaced = 0, shares = 0;
    size_t last_share = 0;
    for (size_t c = row + 1; c < end; c = after(l, c)) {
        unplaced++;
        shares += l->parts[c].share;
        if (l->parts[c].share != DH_SHARE_FIT) {
            last_share = c;
        }
    }
    int32_t left = between(out[row].w - gap * (unplaced - 1), 0, INT16_MAX);
    for (size_t c = row + 1; c < end; c = after(l, c)) {
        if (l->parts[c].share == DH_SHARE_FIT) {
            unplaced--;
            int32_t w = between(natural_width(l, c, r), 0,
                                between(left - LEAST_WIDTH * unplaced, 0, INT16_MAX));
            out[c].w = (int16_t)w;
            left -= w;
        }
    }
    int32_t rest = left, x = out[row].x;
    const int32_t right = x + out[row].w;
    for (size_t c = row + 1; c < end; c = after(l, c)) {
        if (l->parts[c].share != DH_SHARE_FIT) {
            int32_t w = c == last_share ? rest : left * l->parts[c].share / shares;
            out[c].w = (int16_t)w;
            rest -= w;
        }
        out[c].x = (int16_t)(x < right ? x : right);
        x += out[c].w + gap;
    }
}

/* How high a text or number is, and the font it is drawn in. */
static int32_t place_words(const dh_layout *l, const dh_layout_part *p, const ruler *r, dh_placed *at)
{
    const char *s = l->words + p->words_at;
    int32_t lines = 0;
    at->size = step_down(r, p, s, at->w);
    at->strong = p->strong;
    for (size_t from = 0, next; from < p->words_len; from += next) {
        (void)next_line(r, s + from, p->words_len - from, at->w, at->size, at->strong, &next);
        lines++;
    }
    return lines * line_height(r, at->size, at->strong);
}

/* Places every part in a space `width` wide, and returns how high they all are. */
static int32_t place_once(const dh_layout *l, int32_t width, const ruler *r, dh_placed out[])
{
    /* Across, from the outside in. */
    memset(out, 0, l->count * sizeof out[0]);
    for (size_t i = 0; i < l->count; i = after(l, i)) {
        out[i].w = (int16_t)width;
    }
    for (size_t i = 0; i < l->count; i++) {
        const uint8_t type = l->parts[i].type;
        if (type == DH_PART_ROW) {
            place_across(l, i, r, out);
        } else if (type == DH_PART_BOX || type == DH_PART_COLUMN) {
            int32_t x = out[i].x, w = out[i].w;
            if (type == DH_PART_BOX) {
                x += between(w / 2, 0, DH_LAYOUT_BOX_INSET);
                w = between(w - 2 * DH_LAYOUT_BOX_INSET, 0, INT16_MAX);
            }
            for (size_t c = i + 1; c < after(l, i); c = after(l, c)) {
                out[c].x = (int16_t)x;
                out[c].w = (int16_t)w;
            }
        }
    }
    /* Heights, from the inside out. */
    for (size_t i = l->count; i-- > 0;) {
        const dh_layout_part *p = &l->parts[i];
        if (has_words(p)) {
            out[i].h = place_words(l, p, r, &out[i]);
        } else if (p->type == DH_PART_BAR) {
            out[i].h = p->thin ? DH_LAYOUT_THIN_BAR_HEIGHT : DH_LAYOUT_BAR_HEIGHT;
        } else {
            int32_t all = 0, tallest = 0;
            for (size_t c = i + 1; c < after(l, i); c = after(l, c)) {
                all += out[c].h + (c > i + 1 ? p->gap : 0);
                tallest = out[c].h > tallest ? out[c].h : tallest;
            }
            out[i].h = p->type == DH_PART_ROW   ? tallest
                       : p->type == DH_PART_BOX ? all + 2 * DH_LAYOUT_BOX_INSET
                                                : all;
        }
    }
    /* Down, from the outside in. */
    int32_t high = 0;
    for (size_t i = 0; i < l->count; i = after(l, i)) {
        high += i > 0 ? l->gap : 0;
        out[i].y = high;
        high += out[i].h;
    }
    for (size_t i = 0; i < l->count; i++) {
        const dh_layout_part *p = &l->parts[i];
        int32_t y = out[i].y + (p->type == DH_PART_BOX ? DH_LAYOUT_BOX_INSET : 0);
        for (size_t c = i + 1; c < after(l, i); c = after(l, c)) {
            if (p->type == DH_PART_ROW) {
                int32_t spare = out[i].h - out[c].h;
                out[c].y = y + (p->align == DH_ALIGN_START    ? 0
                                : p->align == DH_ALIGN_MIDDLE ? spare / 2
                                                              : spare);
            } else {
                out[c].y = y;
                y += out[c].h + p->gap;
            }
        }
    }
    return high;
}

int dh_layout_place(const dh_layout *l, int width, int height, dh_measure m, void *ctx,
                    dh_placed out[], bool *scrolls)
{
    ruler r = {m, ctx};
    int32_t w = between(width, 0, INT16_MAX);
    int32_t high = place_once(l, w, &r, out);
    *scrolls = high > height;
    if (*scrolls) {
        /* Once only, even if it would now fit. */
        high = place_once(l, between(w - DH_LAYOUT_SCROLL_BAR_ROOM, 0, INT16_MAX), &r, out);
    }
    return high;
}
