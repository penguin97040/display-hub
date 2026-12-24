// A Custom layout page's parts, drawn with LVGL. See ui_layout.h.
//
// Each part that shows anything is one object, straight in the figures area, at the place
// dh_layout_place() gives it. A row or a column shows nothing of its own, so it has none. LVGL
// arranges nothing here, breaks no lines and works out no heights: all of that is dh_core's, which
// the app's preview matches.

#include "ui_layout.h"

#include <string.h>

#include "dh_snapshot.h"
#include "dh_text.h"
#include "ui_font.h"
#include "ui_page.h"

#define BOX_RADIUS 12

// Finding where 32 parts go can ask for thousands of letters' widths, mostly the same few again,
// and LVGL looks up three things for each. So each width found is kept, in the one place that its
// letter, the next letter and the font give, until another needs that place.
#define KEPT_WIDTHS 256 // a power of two

typedef struct {
    uint64_t key; // 0 for none yet: no letter is 0
    uint16_t width;
} kept_width_t;

typedef struct {
    // The page's own copy. The screen's snapshot can be cleared or replaced under a page that is
    // still up, and the parts are placed again whenever the area changes size.
    dh_layout layout;
    dh_placed placed[DH_LAYOUT_MAX_PARTS];
    lv_obj_t *part[DH_LAYOUT_MAX_PARTS]; // NULL for a row or a column
    // Each part's words with a new line after each of its lines, at twice their place in
    // `layout.words`: a line has at least one byte, so that is always room enough.
    char lines[2 * DH_LAYOUT_WORDS_BYTES];
    kept_width_t widths[KEPT_WIDTHS];
} drawn_t;

// (A dash is already grey, whatever colour was asked for: dh_layout.h.)
static lv_color_t colour_of(const dh_layout_part *p)
{
    switch (p->colour) {
    case DH_COLOUR_QUIET:
        return UI_COLOUR_QUIET;
    case DH_COLOUR_GOOD:
        return UI_COLOUR_GOOD;
    case DH_COLOUR_WARNING:
        return UI_COLOUR_WARNING;
    case DH_COLOUR_BAD:
        return UI_COLOUR_BAD;
    default:
        return UI_COLOUR_TEXT;
    }
}

static lv_text_align_t align_of(const dh_layout_part *p)
{
    return p->align == DH_ALIGN_MIDDLE ? LV_TEXT_ALIGN_CENTER
           : p->align == DH_ALIGN_END  ? LV_TEXT_ALIGN_RIGHT
                                       : LV_TEXT_ALIGN_LEFT;
}

static int letter_width(kept_width_t *widths, const lv_font_t *font, uint8_t size, bool strong,
                        uint32_t letter, uint32_t next)
{
    const uint64_t key =
        (uint64_t)letter << 32 | (uint64_t)next << 8 | (uint64_t)strong << 7 | (size & 0x7Fu);
    const uint32_t mix = (letter * 31u + next) * 31u + size + strong;
    kept_width_t *kept = &widths[(mix ^ mix >> 8) % KEPT_WIDTHS];
    if (kept->key != key) {
        kept->key = key;
        kept->width = lv_font_get_glyph_width(font, letter, next);
    }
    return kept->width;
}

// A dh_measure, in the fonts the words are drawn in. A letter's width depends on the one after it,
// and the last one here has none, as at the end of a line on the screen.
static int measure(void *ctx, const char *s, size_t n, uint8_t size, bool strong)
{
    drawn_t *d = ctx;
    const lv_font_t *font = ui_font_at(size, strong);
    if (s == NULL) {
        return (int)lv_font_get_line_height(font);
    }
    const uint8_t *at = (const uint8_t *)s;
    const uint8_t *end = at + n;
    int width = 0;
    uint32_t letter = 0;
    size_t took = n > 0 ? dh_utf8_decode(at, n, &letter) : 0;
    while (took > 0) {
        at += took;
        uint32_t next = 0;
        took = at < end ? dh_utf8_decode(at, (size_t)(end - at), &next) : 0;
        width += letter_width(d->widths, font, size, strong, letter, next);
        letter = next;
    }
    return width;
}

static const char *lines_of(const drawn_t *d, size_t i)
{
    return &d->lines[2u * d->layout.parts[i].words_at];
}

// Breaks part i's words into the lines dh_layout_place() counted.
static void break_lines(drawn_t *d, size_t i)
{
    const dh_layout_part *p = &d->layout.parts[i];
    const dh_placed *at = &d->placed[i];
    const char *words = &d->layout.words[p->words_at];
    size_t left = p->words_len;
    char *out = &d->lines[2u * p->words_at];
    while (left > 0) {
        size_t next = left;
        const size_t len =
            dh_layout_line(words, left, at->w, at->size, at->strong, measure, d, &next);
        memcpy(out, words, len);
        out += len;
        if (next == 0 || next >= left) {
            break;
        }
        *out++ = '\n';
        words += next;
        left -= next;
    }
    *out = '\0';
}

// Draws one part's words. A plain object and not a label: a label would break the lines again by
// its own rules.
static void on_draw_words(lv_event_t *e)
{
    lv_obj_t *obj = lv_event_get_current_target(e);
    lv_draw_label_dsc_t words;
    lv_draw_label_dsc_init(&words);
    words.base.layer = lv_event_get_layer(e);
    lv_obj_init_draw_label_dsc(obj, LV_PART_MAIN, &words);
    words.text = lv_event_get_user_data(e);
    words.text_static = 1;
    words.flag = LV_TEXT_FLAG_EXPAND; // new lines only where the text has them
    lv_area_t coords;
    lv_obj_get_coords(obj, &coords);
    lv_draw_label(words.base.layer, &words, &coords);
}

// Some letters reach a little past their own width: as much room round the words as LVGL gives a
// label's.
static void on_words_room(lv_event_t *e)
{
    const lv_font_t *font =
        lv_obj_get_style_text_font(lv_event_get_current_target(e), LV_PART_MAIN);
    lv_event_set_ext_draw_size(e, lv_font_get_line_height(font) / 4);
}

static void place(lv_obj_t *area, drawn_t *d)
{
    // Its height is known last, after everything under it. Nothing can show until then.
    const int width = (int)lv_obj_get_width(area);
    const int height = (int)lv_obj_get_height(area);
    if (height <= 0) {
        return;
    }
    // The whole width, whatever room the screen has kept on the right for the scroll bar (ui.c):
    // dh_layout_place() leaves that room itself.
    bool scrolls = false;
    dh_layout_place(&d->layout, width, height, measure, d, d->placed, &scrolls);
    for (size_t i = 0; i < d->layout.count; i++) {
        const dh_layout_part *p = &d->layout.parts[i];
        const dh_placed *at = &d->placed[i];
        lv_obj_t *obj = d->part[i];
        if (obj == NULL) {
            continue;
        }
        if (p->type == DH_PART_TEXT || p->type == DH_PART_NUMBER) {
            break_lines(d, i);
            lv_obj_set_style_text_font(obj, ui_font_at(at->size, at->strong), 0);
            lv_obj_refresh_ext_draw_size(obj);
            lv_obj_invalidate(obj);
        }
        lv_obj_set_pos(obj, at->x, at->y);
        lv_obj_set_size(obj, at->w, at->h);
    }
}

// The area gets its size when the page is first laid out, and another whenever the lines under it
// take more or less room.
static void on_area_size(lv_event_t *e)
{
    place(lv_event_get_current_target(e), lv_event_get_user_data(e));
}

static void on_area_delete(lv_event_t *e)
{
    lv_free(lv_event_get_user_data(e));
}

static lv_obj_t *add_part(lv_obj_t *area, const drawn_t *d, size_t i)
{
    const dh_layout_part *p = &d->layout.parts[i];
    if (p->type == DH_PART_ROW || p->type == DH_PART_COLUMN) {
        return NULL;
    }
    lv_obj_t *obj = p->type == DH_PART_BAR ? lv_bar_create(area) : lv_obj_create(area);
    lv_obj_remove_style_all(obj);
    lv_obj_set_ignore_layout(obj, true);
    // A touch passes through to the area, which scrolls, and a swipe on to the screen.
    lv_obj_set_clickable(obj, false);
    lv_obj_set_scrollable(obj, false);
    const lv_color_t colour = colour_of(p);
    switch (p->type) {
    case DH_PART_BAR:
        lv_obj_set_style_radius(obj, LV_RADIUS_CIRCLE, 0);
        lv_obj_set_style_bg_color(obj, UI_COLOUR_DIM, 0);
        lv_obj_set_style_bg_opa(obj, LV_OPA_COVER, 0);
        lv_obj_set_style_radius(obj, LV_RADIUS_CIRCLE, LV_PART_INDICATOR);
        lv_obj_set_style_bg_color(obj, colour, LV_PART_INDICATOR);
        // An unknown share draws an empty bar.
        lv_obj_set_style_bg_opa(obj, p->known ? LV_OPA_COVER : LV_OPA_TRANSP, LV_PART_INDICATOR);
        lv_bar_set_range(obj, 0, 1000);
        lv_bar_set_value(obj, p->known ? p->thousandths : 0, LV_ANIM_OFF);
        break;
    case DH_PART_BOX:
        lv_obj_set_style_radius(obj, BOX_RADIUS, 0);
        lv_obj_set_style_border_color(obj, UI_COLOUR_DIM, 0);
        lv_obj_set_style_border_width(obj, 1, 0);
        break;
    default:
        lv_obj_set_style_text_color(obj, colour, 0);
        lv_obj_set_style_text_align(obj, align_of(p), 0);
        lv_obj_add_event_cb(obj, on_draw_words, LV_EVENT_DRAW_MAIN, (void *)lines_of(d, i));
        lv_obj_add_event_cb(obj, on_words_room, LV_EVENT_REFR_EXT_DRAW_SIZE, NULL);
        break;
    }
    return obj;
}

void ui_layout_draw(lv_obj_t *area, const dh_layout *l)
{
    // In PSRAM, with the rest of LVGL's memory (ui_font.c).
    drawn_t *d = l->count <= DH_LAYOUT_MAX_PARTS ? lv_malloc_zeroed(sizeof(*d)) : NULL;
    if (d == NULL) {
        lv_obj_t *label = lv_label_create(area);
        lv_obj_set_width(label, LV_PCT(100));
        lv_label_set_text_static(label, DH_CANT_SHOW_TEXT);
        return;
    }
    d->layout = *l;
    for (size_t i = 0; i < d->layout.count; i++) {
        d->part[i] = add_part(area, d, i);
    }
    lv_obj_add_event_cb(area, on_area_size, LV_EVENT_SIZE_CHANGED, d);
    lv_obj_add_event_cb(area, on_area_delete, LV_EVENT_DELETE, d);
}
