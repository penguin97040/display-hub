// The screens of this build. See ui.h.

#include "ui.h"

#include <stdio.h>
#include <string.h>

#include "dh_poll.h"
#include "esp_timer.h"
#include "lvgl.h"
#include "ui_font.h"
#include "ui_page.h"
#include "ui_text.h"

// How far in from the screen's edges everything is laid out, with the burn-in shift at rest.
#define PAD_SIDE   16
#define PAD_TOP    22
#define PAD_BOTTOM 14

// Ages and countdowns are brought up to date this often, and the picture moves one step of its
// burn-in cycle every SHIFT_TICKS of these: every 3 minutes, round the cycle in under half an hour.
#define TICK_MS     30000
#define SHIFT_TICKS 6

// How far a finger must move before LVGL starts to scroll a long page up or down (its default is
// 10 px). LVGL takes whichever way the finger has moved further when this is reached, and a
// scroll that has started stops the swipe that turns the page. A sideways swipe often starts
// with a few pixels' wobble up or down, so a little more room keeps it a swipe.
#define SCROLL_START_PX 20

// How much narrower text is made when it scrolls, so the scroll bar never covers it.
#define SCROLL_BAR_ROOM 10

_Static_assert(UI_CODE_BUILD == STORAGE_KEY_CODE_BUILD, "ui_text.h and storage_key.h must agree");

static lv_obj_t *s_root;   // everything; moved a few pixels now and then (ui_shift)
static lv_obj_t *s_status; // the status screen: a column of text, as it always was
static lv_obj_t *s_title;
static lv_obj_t *s_keep; // "Don't unplug", in amber, on the update's own screens only
static lv_obj_t *s_number;
static lv_obj_t *s_body;
static lv_obj_t *s_extra;
static lv_obj_t *s_note;
static lv_obj_t *s_footer;
static lv_obj_t *s_page; // one page, drawn afresh each time it changes
static lv_obj_t *s_dots; // where in the swipe row this is

static const hub_pages_t *s_pages; // the pages to draw, or NULL
static bool s_with_pages;          // set up and holding pages: the swipe row shows
static bool s_counting;            // the factory reset countdown covers everything
static bool s_updating;            // so does a firmware update, or new firmware's trial boot
static size_t s_view;              // which view of the row: a page, or the status screen last
// The pages in the row, as last drawn: a new snapshot with the same pages (the same content_seq,
// setup and saved flag) only brings the ages up to date, so a swipe or a scroll in progress isn't
// lost.
static uint32_t s_drawn_content;
static uint32_t s_drawn_generation;
static bool s_drawn_saved;
static ui_page_ids s_ids;          // the ids of the pages in the row, to keep the view by
static char s_drawn_id[DH_MAX_ID_BYTES + 1]; // the page drawn last, to keep its scroll position

// The labels on the page shown that change with time, and the page they belong to.
static ui_page_live_t s_live;
static const dh_page *s_live_page;

// The short line on each page saying what is wrong, if anything, and whether it is a problem
// (which also colours the status screen's dot).
typedef struct {
    char text[DH_UTF8_ROOM(80)];
    lv_color_t colour;
    bool problem;
} page_line_t;
static page_line_t s_line;
// The same without "Update didn't work", which gives way to it once its time is up (on_tick).
static page_line_t s_line_after;
static bool s_line_ends;

static const char *s_version; // the firmware running now

static unsigned s_ticks;
static unsigned s_shift_step;

// A label as wide as its parent, with wrapped text.
static lv_obj_t *add_label(lv_obj_t *parent, const lv_font_t *font, lv_color_t colour)
{
    lv_obj_t *label = lv_label_create(parent);
    lv_obj_set_width(label, LV_PCT(100));
    lv_label_set_long_mode(label, LV_LABEL_LONG_MODE_WRAP);
    lv_obj_set_style_text_font(label, font, 0);
    lv_obj_set_style_text_color(label, colour, 0);
    lv_label_set_text(label, "");
    return label;
}

static lv_obj_t *add_column(lv_obj_t *parent)
{
    lv_obj_t *column = lv_obj_create(parent);
    lv_obj_remove_style_all(column);
    lv_obj_set_width(column, LV_PCT(100));
    lv_obj_set_flex_grow(column, 1);
    lv_obj_set_flex_flow(column, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_scrollable(column, false);
    return column;
}

static void place_root(void)
{
    int32_t dx, dy;
    ui_shift(s_shift_step, &dx, &dy);
    lv_obj_set_pos(s_root, UI_SHIFT_MAX + dx, UI_SHIFT_MAX + dy);
}

static int64_t uptime_ms(void)
{
    return esp_timer_get_time() / 1000;
}

static int64_t held_seconds(void)
{
    if (s_pages == NULL) {
        return 0;
    }
    const int64_t held_ms = uptime_ms() - s_pages->received_ms;
    return held_ms > 0 ? held_ms / 1000 : 0;
}

static size_t page_count(void)
{
    return s_pages != NULL && s_pages->snapshot.page_count <= DH_MAX_PAGES
               ? s_pages->snapshot.page_count
               : 0;
}

static void draw_dots(size_t views)
{
    lv_obj_clean(s_dots);
    for (size_t i = 0; i < views; i++) {
        lv_obj_t *dot = lv_obj_create(s_dots);
        lv_obj_remove_style_all(dot);
        const bool here = i == s_view;
        const bool status = i == views - 1;
        lv_obj_set_size(dot, here ? 8 : 6, here ? 8 : 6);
        lv_obj_set_style_radius(dot, LV_RADIUS_CIRCLE, 0);
        lv_obj_set_style_bg_opa(dot, LV_OPA_COVER, 0);
        lv_obj_set_style_bg_color(dot, status && s_line.problem ? s_line.colour
                                       : here                   ? UI_COLOUR_TEXT
                                                                : UI_COLOUR_DIM,
                                  0);
        lv_obj_set_clickable(dot, false);
    }
}

// Whether something covers the pages and the swipe row.
static bool covered(void)
{
    return s_counting || s_updating;
}

// Room for the scroll bar when the figures don't all fit, so it never covers them. After every
// change to the page's text: an age that grows onto a second line can make the figures overflow.
static void make_room_for_scroll_bar(void)
{
    if (s_live.figures == NULL) {
        return;
    }
    lv_obj_update_layout(s_page);
    if (lv_obj_get_scroll_bottom(s_live.figures) > 0 &&
        lv_obj_get_style_pad_right(s_live.figures, 0) < SCROLL_BAR_ROOM) {
        lv_obj_set_style_pad_right(s_live.figures, SCROLL_BAR_ROOM, 0);
        lv_obj_update_layout(s_page);
    }
}

// The same for the status screen, whose words change in place: the room is given back when the
// new words fit without it. After every change to them, and whenever the screen comes into view
// (nothing hidden is laid out). It stays scrolled to where it was, as far as the new words go.
static void make_room_on_status(void)
{
    if (lv_obj_is_hidden(s_status)) {
        return;
    }
    const int32_t scroll_y = lv_obj_get_scroll_y(s_status);
    lv_obj_scroll_to_y(s_status, 0, LV_ANIM_OFF);
    lv_obj_set_style_pad_right(s_status, 0, 0);
    lv_obj_update_layout(s_status);
    if (lv_obj_get_scroll_bottom(s_status) > 0) {
        lv_obj_set_style_pad_right(s_status, SCROLL_BAR_ROOM, 0);
        lv_obj_update_layout(s_status);
        lv_obj_scroll_to_y(s_status, scroll_y, LV_ANIM_OFF);
    }
}

// Shows what the state says: the status screen alone, or the view s_view of the swipe row.
static void render(void)
{
    // The page drawn last, before it is cleared: to keep its place if it is drawn again.
    int32_t scroll_y = 0;
    if (s_live.figures != NULL) {
        scroll_y = lv_obj_get_scroll_y(s_live.figures);
    }
    memset(&s_live, 0, sizeof(s_live));
    s_live_page = NULL;

    if (covered() || !s_with_pages) {
        s_drawn_id[0] = '\0';
        lv_obj_clean(s_page);
        lv_obj_set_hidden(s_page, true);
        lv_obj_set_hidden(s_dots, true);
        lv_obj_set_hidden(s_status, false);
        make_room_on_status();
        return;
    }

    const size_t count = page_count();
    const size_t views = ui_view_count(count);
    if (s_view >= views) {
        s_view = views - 1;
    }
    lv_obj_set_hidden(s_dots, false);
    draw_dots(views);
    lv_obj_clean(s_page);
    if (s_view == views - 1) {
        s_drawn_id[0] = '\0';
        lv_obj_set_hidden(s_page, true);
        lv_obj_set_hidden(s_status, false);
        lv_obj_scroll_to_y(s_status, 0, LV_ANIM_OFF);
        make_room_on_status();
        return;
    }
    lv_obj_set_hidden(s_status, true);
    lv_obj_set_hidden(s_page, false);

    if (count == 0) {
        ui_no_pages_draw(s_page);
    } else {
        const dh_page *page = &s_pages->snapshot.pages[s_view];
        ui_page_draw(s_page, &s_pages->snapshot, page, s_pages->saved, held_seconds(), &s_live);
        s_live_page = page;
    }
    if (s_line.text[0] != '\0') {
        add_label(s_page, ui_fonts()->small_bold, s_line.colour);
        lv_label_set_text(lv_obj_get_child(s_page, -1), s_line.text);
    }
    if (s_live.figures != NULL) {
        make_room_for_scroll_bar();
        // The same page again: where it was scrolled to.
        if (s_live_page != NULL && strcmp(s_drawn_id, s_live_page->id) == 0 && scroll_y > 0) {
            lv_obj_scroll_to_y(s_live.figures, scroll_y, LV_ANIM_OFF);
        }
    }
    snprintf(s_drawn_id, sizeof(s_drawn_id), "%s", s_live_page != NULL ? s_live_page->id : "");
}

static void render_later(void *arg)
{
    (void)arg;
    render();
}

// A swipe left shows the next view, a swipe right the one before. The row doesn't wrap round.
static void on_gesture(lv_event_t *e)
{
    (void)e;
    lv_indev_t *indev = lv_indev_active();
    if (indev == NULL || covered() || !s_with_pages) {
        return;
    }
    const size_t views = ui_view_count(page_count());
    const lv_dir_t dir = lv_indev_get_gesture_dir(indev);
    size_t next = s_view;
    if (dir == LV_DIR_LEFT && s_view + 1 < views) {
        next = s_view + 1;
    } else if (dir == LV_DIR_RIGHT && s_view > 0) {
        next = s_view - 1;
    }
    if (next == s_view) {
        return;
    }
    s_view = next;
    lv_indev_wait_release(indev);
    // Not from inside the touch's own event: the object touched is about to be deleted.
    lv_async_call(render_later, NULL);
}

// Runs in LVGL's task, which holds the LVGL lock while it does.
static void on_tick(lv_timer_t *timer)
{
    (void)timer;
    if (++s_ticks % SHIFT_TICKS == 0) {
        s_shift_step++;
        place_root();
    }
    // "Update didn't work" has been at the foot of the pages for long enough. (The status screen
    // goes on saying how the update ended.)
    if (s_line_ends && !ui_rolled_back_line_shows(DH_FW_REPORT_ROLLED_BACK, uptime_ms())) {
        s_line_ends = false;
        s_line = s_line_after;
        if (s_with_pages && !covered()) {
            const size_t views = ui_view_count(page_count());
            if (s_view + 1 < views) {
                render();
            } else {
                draw_dots(views); // on the status screen only its dot changes
            }
        }
    }
    if (s_live_page != NULL && s_pages != NULL && !covered()) {
        ui_page_tick(&s_live, &s_pages->snapshot, s_live_page, s_pages->saved, held_seconds());
        make_room_for_scroll_bar();
    }
}

void ui_start(const char *version, const char *board_note)
{
    s_version = version;
    ui_fonts_start();
    const ui_fonts_t *f = ui_fonts();

    lv_obj_t *screen = lv_screen_active();
    lv_obj_set_style_bg_color(screen, lv_color_black(), 0);
    lv_obj_set_style_bg_opa(screen, LV_OPA_COVER, 0);
    lv_obj_set_style_text_color(screen, UI_COLOUR_TEXT, 0);
    lv_obj_set_style_text_font(screen, f->body, 0);
    lv_obj_set_scrollable(screen, false);
    lv_obj_add_event_cb(screen, on_gesture, LV_EVENT_GESTURE, NULL);
    for (lv_indev_t *indev = lv_indev_get_next(NULL); indev != NULL;
         indev = lv_indev_get_next(indev)) {
        if (lv_indev_get_type(indev) == LV_INDEV_TYPE_POINTER) {
            lv_indev_set_scroll_limit(indev, SCROLL_START_PX);
        }
    }

    // Everything is laid out UI_SHIFT_MAX in from each edge, so the burn-in shift never pushes
    // anything off the screen.
    lv_display_t *display = lv_obj_get_display(screen);
    s_root = lv_obj_create(screen);
    lv_obj_remove_style_all(s_root);
    lv_obj_set_size(s_root, lv_display_get_horizontal_resolution(display) - 2 * UI_SHIFT_MAX,
                    lv_display_get_vertical_resolution(display) - 2 * UI_SHIFT_MAX);
    lv_obj_set_flex_flow(s_root, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_style_pad_hor(s_root, PAD_SIDE - UI_SHIFT_MAX, 0);
    lv_obj_set_style_pad_top(s_root, PAD_TOP - UI_SHIFT_MAX, 0);
    lv_obj_set_style_pad_bottom(s_root, PAD_BOTTOM - UI_SHIFT_MAX, 0);
    lv_obj_set_style_pad_row(s_root, 8, 0);
    lv_obj_set_scrollable(s_root, false);
    place_root();

    // The status screen: one plain column, which scrolls up and down if a message is longer
    // than the screen.
    s_status = add_column(s_root);
    lv_obj_set_style_pad_row(s_status, 14, 0);
    lv_obj_set_scrollable(s_status, true);
    lv_obj_set_scroll_dir(s_status, LV_DIR_VER);
    // The scroll bar is the pages' (ui_page.c, figures_area): thin, dim, and only when needed.
    lv_obj_set_scrollbar_mode(s_status, LV_SCROLLBAR_MODE_AUTO);
    lv_obj_set_style_bg_color(s_status, UI_COLOUR_DIM, LV_PART_SCROLLBAR);
    lv_obj_set_style_bg_opa(s_status, LV_OPA_COVER, LV_PART_SCROLLBAR);
    lv_obj_set_style_width(s_status, 3, LV_PART_SCROLLBAR);
    s_title = add_label(s_status, f->title, UI_COLOUR_TEXT);
    s_keep = add_label(s_status, f->body_bold, UI_COLOUR_WARNING);
    lv_label_set_text(s_keep, UI_KEEP_ON);
    s_number = add_label(s_status, f->big[0], UI_COLOUR_WARNING);
    s_body = add_label(s_status, f->body, UI_COLOUR_TEXT);
    s_extra = add_label(s_status, f->small, UI_COLOUR_QUIET);
    s_note = add_label(s_status, f->body, UI_COLOUR_WARNING);
    s_footer = add_label(s_status, f->small, UI_COLOUR_QUIET);

    // A page.
    s_page = add_column(s_root);
    lv_obj_set_style_pad_row(s_page, 8, 0);
    lv_obj_set_clickable(s_page, false);
    lv_obj_set_hidden(s_page, true);

    // The dots along the bottom, one for each view of the row.
    s_dots = lv_obj_create(s_root);
    lv_obj_remove_style_all(s_dots);
    lv_obj_set_size(s_dots, LV_PCT(100), 8);
    lv_obj_set_flex_flow(s_dots, LV_FLEX_FLOW_ROW);
    lv_obj_set_flex_align(s_dots, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER,
                          LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_column(s_dots, 8, 0);
    lv_obj_set_scrollable(s_dots, false);
    lv_obj_set_clickable(s_dots, false);
    lv_obj_set_hidden(s_dots, true);

    if (board_note != NULL) {
        lv_label_set_text_fmt(s_footer, "Display firmware %s\n%s", version, board_note);
    } else {
        lv_label_set_text_fmt(s_footer, "Display firmware %s", version);
    }

    lv_timer_create(on_tick, TICK_MS, NULL);
}

// The status screen's words. `extra` is NULL or a line in smaller text under the body.
static void show(const char *title, lv_color_t title_colour, const char *number, const char *body,
                 const char *extra, const char *note)
{
    // Another screen starts at its top, wherever the one before had been scrolled to.
    if (strcmp(lv_label_get_text(s_title), title) != 0) {
        lv_obj_scroll_to_y(s_status, 0, LV_ANIM_OFF);
    }
    lv_label_set_text(s_title, title);
    lv_obj_set_hidden(s_keep, true); // show_updating() puts it back
    lv_obj_set_style_text_color(s_title, title_colour, 0);
    lv_label_set_text(s_number, number != NULL ? number : "");
    lv_obj_set_hidden(s_number, number == NULL);
    lv_label_set_text(s_body, body);
    lv_label_set_text(s_extra, extra != NULL ? extra : "");
    lv_obj_set_hidden(s_extra, extra == NULL);
    lv_label_set_text(s_note, note != NULL ? note : "");
    lv_obj_set_hidden(s_note, note == NULL);
    make_room_on_status();
}

#define RESET_HOW "hold the BOOT button for 10 seconds to erase its setup, then choose Add a " \
                  "display in Display Hub on your computer."
#define RETRYING  "It keeps trying by itself."

// The headline for a problem: dh_problem_headline()'s, except when the trouble is Wi-Fi, which
// is kept apart from what the hub last said.
static const char *headline(const hub_status_t *hub)
{
    switch (hub->detail) {
    case HUB_DETAIL_WIFI:
        return "Can't join Wi-Fi";
    case HUB_DETAIL_WIFI_START:
        return "Wi-Fi didn't start";
    case HUB_DETAIL_NO_WIFI_DETAILS:
        // Not something to look for at the router: the setup itself has to be done again.
        return "No Wi-Fi details in its setup";
    default:
        return dh_problem_headline(hub->problem);
    }
}

// What to do about a problem, in plain words, under headline()'s headline.
static const char *advice(const hub_status_t *hub)
{
    switch (hub->detail) {
    case HUB_DETAIL_WIFI:
        return "This display can't join the Wi-Fi network. It uses 2.4 GHz Wi-Fi only, so check "
               "the network offers 2.4 GHz and is in range. " RETRYING "\n\n"
               "If the network's name or password has changed, " RESET_HOW;
    case HUB_DETAIL_WIFI_START:
        return "This display's Wi-Fi didn't start. " RETRYING "\n\n"
               "If this doesn't clear, unplug the display and plug it back in.";
    case HUB_DETAIL_NO_WIFI_DETAILS:
        return "It was set up without Wi-Fi details, so it can't join a network.\n\n"
               "To set it up again, " RESET_HOW;
    case HUB_DETAIL_NO_ANCHOR:
        return "The hub's certificate in its setup can't be read.\n\n"
               "To set it up again, " RESET_HOW;
    case HUB_DETAIL_ENROL_REFUSED:
        return "The hub didn't accept this display's setup code: it was more than 10 minutes "
               "old, or had been used already.\n\n"
               "To start again, " RESET_HOW;
    case HUB_DETAIL_NO_TOKEN:
        return "Its setup is incomplete.\n\nTo start again, " RESET_HOW;
    case HUB_DETAIL_REVOKED:
        return "The hub no longer accepts this display. It may have been removed in Display "
               "Hub.\n\n"
               "To add it again, " RESET_HOW;
    default:
        break;
    }
    switch (hub->problem) {
    case DH_PROBLEM_UNREACHABLE:
        return "Check the hub (the Raspberry Pi) is switched on and on the same network as this "
               "display. " RETRYING;
    case DH_PROBLEM_WRONG_HUB:
        return "Its security key doesn't match, so nothing was sent to it. " RETRYING "\n\n"
               "If you have reinstalled the hub, " RESET_HOW " Otherwise, look for a device "
               "you don't know on your network.";
    case DH_PROBLEM_UNREADABLE:
    case DH_PROBLEM_BUSY:
        return RETRYING;
    case DH_PROBLEM_INCOMPATIBLE:
        return "The hub and this display's firmware are different versions that can't work "
               "together. Update the one that is older.";
    case DH_PROBLEM_NEEDS_SETUP:
        return "To set it up again, " RESET_HOW;
    case DH_PROBLEM_SETTINGS:
        // With no detail, this is only a request to the hub that couldn't be made (storage
        // trouble, say), not a bad setup: an hourly retry may clear it, so don't send the
        // owner to erase a setup that is probably fine.
        return "It couldn't prepare its request to the hub. " RETRYING "\n\n"
               "If this doesn't clear, unplug the display and plug it back in.";
    default:
        return "";
    }
}

// Which of the update's own screens covers everything, if any. A trial boot past its five minutes
// with nothing to go back to no longer has one: the pages show, and the status screen says how
// it stands.
static ui_update_stage update_stage(const hub_status_t *hub, const storage_fw_facts_t *fw)
{
    switch (hub->update) {
    case HUB_UPDATE_DOWNLOADING:
        return UI_UPDATE_DOWNLOADING;
    case HUB_UPDATE_RESTARTING:
        return UI_UPDATE_RESTARTING;
    case HUB_UPDATE_RESTARTING_TO_SETTLE:
        return UI_UPDATE_SETTLING;
    default:
        return fw->on_trial && !fw->no_way_back ? UI_UPDATE_FINISHING : UI_UPDATE_NONE;
    }
}

// How firmware updates stand, for the status screen: a trial boot with nothing to go back to, no
// more updates until a restart, or how the last one ended. NULL for nothing to say.
static const char *update_words(const storage_fw_facts_t *fw)
{
    static char ended[UI_UPDATE_ENDED_ROOM];
    if (fw->no_way_back) {
        return "This is new firmware, on trial. It didn't reach the hub in its first 5 minutes, "
               "and there is no earlier version to go back to, so it carries on and keeps "
               "trying. The update counts as installed once it reaches the hub.";
    }
    if (fw->stopped) {
        return "This display couldn't save to its storage, so it takes no firmware updates, "
               "and can't be set up again, until it restarts. Unplug it and plug it back in.";
    }
    return ui_update_ended_text(fw->last_result, fw->last_reason, s_version, ended,
                                sizeof(ended));
}

// What is wrong with the hub or the connection, in a few words. NULL for nothing.
static const char *problem_words(const hub_status_t *hub)
{
    switch (hub->state) {
    case HUB_TROUBLE:
    case HUB_NEEDS_SETUP:
        return headline(hub);
    case HUB_FAILED:
        return "Can't connect";
    default:
        return NULL;
    }
}

// One of the update's own screens. Under its words, in amber, comes a problem with the hub on a
// trial boot, or a factory reset that didn't happen: in a few words, never the advice that goes
// with it, some of which says to unplug the display. The rest is said once this screen has gone.
static void show_updating(ui_update_stage stage, const hub_status_t *hub, const char *kept_line)
{
    const ui_update_words words = ui_update_stage_words(stage);
    const char *problem = stage == UI_UPDATE_FINISHING ? problem_words(hub) : NULL;
    show(words.title, UI_COLOUR_TEXT, NULL, words.body, NULL,
         problem != NULL ? problem : kept_line);
    lv_obj_set_hidden(s_keep, words.keep == NULL);
    make_room_on_status();
}

static page_line_t page_line(const ui_line_facts *facts)
{
    const ui_line line = ui_line_pick(facts);
    page_line_t out = {
        .colour = line.tone == UI_LINE_BAD       ? UI_COLOUR_BAD
                  : line.tone == UI_LINE_WARNING ? UI_COLOUR_WARNING
                                                 : UI_COLOUR_QUIET,
        .problem = line.problem,
    };
    snprintf(out.text, sizeof(out.text), "%s", line.text != NULL ? line.text : "");
    return out;
}

// The short line each page shows about the hub: a problem in its colour, what the display is
// doing while it isn't yet talking to the hub, or the note about what just happened. Which
// one is ui_line_pick()'s choice (ui_text.h): a problem with the hub, or a token that couldn't
// be saved, comes ahead of a kept note's line (`kept_line`), and that ahead of the rest. The
// status screen says every one of them (ui_show_state).
static void set_line(const hub_status_t *hub, const storage_fw_facts_t *fw, const char *note,
                     const char *kept_line)
{
    ui_line_facts facts = {
        .token_unsaved = hub->token_unsaved,
        .kept = kept_line,
        .update = fw->no_way_back ? "Checking the new firmware" : NULL,
        .note = note,
        .problem = problem_words(hub),
        .problem_is_bad = hub->state == HUB_FAILED || hub->problem == DH_PROBLEM_WRONG_HUB,
    };
    switch (hub->state) {
    case HUB_JOINING_WIFI:
        facts.doing = "Joining Wi-Fi";
        break;
    case HUB_ENROLLING:
    case HUB_WAITING:
        facts.doing = "Joining the hub";
        break;
    default:
        break;
    }
    s_line_after = page_line(&facts);
    s_line = s_line_after;
    s_line_ends = !fw->no_way_back && ui_rolled_back_line_shows(fw->last_result, uptime_ms());
    if (s_line_ends) {
        facts.update = UI_ROLLED_BACK_LINE;
        facts.update_is_problem = true;
        s_line = page_line(&facts);
    }
}

// A display that is set up: how things stand with the hub. With pages, this is the screen at
// the end of the swipe row. `drawn` is NULL or the pages in the row; `no_memory` says there
// was no memory for the screen's copy of them, so none can be shown.
static void show_hub(const hub_status_t *hub, const storage_fw_facts_t *fw,
                     const hub_pages_t *drawn, bool no_memory, const char *note)
{
    static char body[640];
    static char extra_text[480];
    // What is said about the pages is about the ones on the screen.
    const size_t pages = drawn != NULL ? page_count() : 0;
    const char *extra = NULL;
    if (no_memory) {
        extra = "This display hasn't the memory to show its pages. Unplug it and plug it back "
                "in.";
    } else if (drawn != NULL && drawn->saved) {
        extra = "The pages shown were saved before the last restart, so their age isn't known "
                "until the hub answers.";
    }
    // Then how things stand with firmware updates, in the same small text.
    const char *update = update_words(fw);
    if (update != NULL) {
        snprintf(extra_text, sizeof(extra_text), "%s%s%s", extra != NULL ? extra : "",
                 extra != NULL ? "\n\n" : "", update);
        extra = extra_text;
    }
    switch (hub->state) {
    case HUB_ONLINE:
        if (drawn == NULL && no_memory) {
            snprintf(body, sizeof(body), "This display is talking to the hub.");
        } else if (drawn == NULL) {
            snprintf(body, sizeof(body), "Asking the hub for this display's pages.");
        } else if (pages == 0) {
            snprintf(body, sizeof(body), "The hub hasn't given this display any pages yet.");
        } else {
            snprintf(body, sizeof(body), "Showing the %u %s the hub sent. Swipe right to see %s.",
                     (unsigned)pages, pages == 1 ? "page" : "pages", pages == 1 ? "it" : "them");
        }
        show("Connected to the hub", UI_COLOUR_GOOD, NULL, body, extra, note);
        return;
    case HUB_ENROLLING:
        show("Joining the hub", UI_COLOUR_TEXT, NULL,
             "On Wi-Fi. Asking the hub to add this display.", extra, note);
        return;
    case HUB_WAITING:
        show("Joined the hub", UI_COLOUR_TEXT, NULL, "Asking the hub for this display's pages.",
             extra, note);
        return;
    case HUB_TROUBLE:
    case HUB_NEEDS_SETUP:
        snprintf(body, sizeof(body), "%s%s", advice(hub),
                 pages > 0 && hub->state == HUB_TROUBLE
                     ? "\n\nShowing the last pages it was sent."
                     : "");
        show(headline(hub),
             hub->problem == DH_PROBLEM_WRONG_HUB ? UI_COLOUR_BAD : UI_COLOUR_WARNING, NULL, body,
             extra, note);
        return;
    case HUB_FAILED:
        show("Can't connect", UI_COLOUR_BAD, NULL,
             "This display couldn't start its connection to the hub.\n\n"
             "Unplug it and plug it back in.",
             extra, note);
        return;
    default:
        // HUB_JOINING_WIFI, and the moment before the hub task has looked at a new setup.
        show("Joining Wi-Fi", UI_COLOUR_TEXT, NULL,
             "This display has its setup and is joining your Wi-Fi network.", extra, note);
        return;
    }
}

// The status screen alone, for a display that isn't set up and running: the storage problem,
// an unreadable setup, or waiting for setup. Returns false for a display that is set up.
static bool show_not_running(const storage_facts_t *facts, const storage_key_status_t *key,
                             const storage_fw_facts_t *fw, const char *note)
{
    static char codes[UI_CODES_ROOM];

    if (facts->state == STORAGE_NO_KEY) {
        // What to do, and small codes for the reasons. The log has the reasons in words.
        const size_t count = key->blocker_count > 0 ? (size_t)key->blocker_count : 0;
        show("Storage problem", UI_COLOUR_BAD, NULL, ui_storage_key_text(key->codes, count),
             ui_codes_text(key->codes, count, codes, sizeof(codes)), note);
        return true;
    }
    if (facts->state == STORAGE_NOT_STARTED) {
        // A fault that may pass: a restart first, never a reinstall. The words say what was
        // erased, if anything (ui_text.h).
        ui_storage_stop why = UI_STORAGE_NOT_STARTED;
        switch (facts->stop) {
        case STORAGE_STOP_ERASE_UNFINISHED:
            why = UI_STORAGE_ERASE_UNFINISHED;
            break;
        case STORAGE_STOP_ERASE_UNSURE:
            why = UI_STORAGE_ERASE_UNSURE;
            break;
        case STORAGE_STOP_ERASED:
            why = UI_STORAGE_ERASED;
            break;
        case STORAGE_STOP_WRITE:
            why = UI_STORAGE_WRITE_FAILED;
            break;
        default:
            break;
        }
        show("Storage problem", UI_COLOUR_WARNING, NULL, ui_storage_stopped_text(why), NULL,
             note);
        return true;
    }
    if (facts->state != STORAGE_WORKING) {
        show("Storage problem", UI_COLOUR_BAD, NULL, UI_STORAGE_UNUSABLE_TEXT, NULL, note);
        return true;
    }
    if (facts->reset_unfinished && facts->reset_unsure) {
        // Nothing was erased, and whether the reset's mark is in flash can't be told
        // (storage.h): the next start may erase the setup, or may go back to using it. So
        // this doesn't say that a restart finishes the job. It says to restart and then reset
        // again, which erases the setup whichever it was.
        show("Reset may have failed", UI_COLOUR_WARNING, NULL, UI_RESET_UNSURE_TEXT, NULL, note);
        return true;
    }
    if (facts->reset_unfinished) {
        // The erase failed part-way, with its mark known to be in flash (storage.h), so the
        // next start does finish it. Nothing is taken as a setup until it has been done.
        show("Reset not finished", UI_COLOUR_WARNING, NULL, UI_RESET_UNFINISHED_TEXT, NULL, note);
        return true;
    }
    if (facts->setup_unreadable) {
        show("Setup can't be read", UI_COLOUR_WARNING, NULL,
             "This display holds a setup that this firmware can't read.\n\n"
             "Hold the BOOT button for 10 seconds to erase it, then set the display up again.",
             NULL, note);
        return true;
    }
    if (!facts->set_up && fw->stopped) {
        // A write to its storage failed, so it takes no setup until it has started afresh.
        show("Restart this display", UI_COLOUR_WARNING, NULL,
             "This display couldn't save to its storage, so it can't be set up just now.\n\n"
             "Unplug it and plug it back in, then choose Add a display in Display Hub on your "
             "computer.",
             NULL, note);
        return true;
    }
    if (!facts->set_up) {
        show("Waiting for setup", UI_COLOUR_TEXT, NULL,
             "Open Display Hub on your computer and choose Add a display.\n\n"
             "Keep this display plugged in to the computer with its USB cable.",
             NULL, note);
        return true;
    }
    return false;
}

void ui_show_state(const storage_facts_t *facts, const storage_key_status_t *key,
                   const hub_status_t *hub, const storage_fw_facts_t *fw,
                   const hub_pages_t *pages, const char *note, const char *kept_note,
                   const char *kept_line)
{
    static char notes[UI_NOTES_ROOM];
    // Whatever was on the screen is drawn afresh unless only the ages have moved on.
    bool redraw = covered() || !s_with_pages;
    s_counting = false;
    s_updating = false;
    s_pages = pages;

    // The status screen says the kept note and the note, both, whatever else it is saying.
    const bool running = !show_not_running(
        facts, key, fw, ui_notes_text(kept_note, false, note, notes, sizeof(notes)));
    const bool with_pages = running && pages != NULL && pages->has_snapshot;
    if (with_pages) {
        const bool fresh = !s_with_pages || pages->content_seq != s_drawn_content ||
                           pages->generation != s_drawn_generation ||
                           pages->saved != s_drawn_saved;
        if (!s_with_pages) {
            s_view = 0; // the first page, whenever the row appears
        } else if (fresh) {
            s_view = ui_keep_view(&s_ids, s_view, &pages->snapshot);
        }
        if (fresh) {
            ui_page_ids_of(&pages->snapshot, &s_ids);
            s_drawn_content = pages->content_seq;
            s_drawn_generation = pages->generation;
            s_drawn_saved = pages->saved;
            redraw = true;
        }
    } else {
        redraw = true;
    }
    s_with_pages = with_pages;

    // The line about the hub is part of the page: a new one means drawing the page again.
    const page_line_t before = s_line;
    const ui_update_stage stage = running ? update_stage(hub, fw) : UI_UPDATE_NONE;
    if (stage != UI_UPDATE_NONE) {
        // It covers the pages, which are drawn afresh when it goes. (A display whose setup or
        // storage has gone meanwhile says that instead, above: the update stops with either.)
        s_updating = true;
        redraw = true;
        show_updating(stage, hub, kept_line);
        set_line(hub, fw, note, kept_line);
    } else if (running) {
        // And, for a display that is set up, a token that isn't in flash as well: on a page
        // only one of them has the line, so this is where each can be read.
        show_hub(hub, fw, with_pages ? pages : NULL, pages == NULL,
                 ui_notes_text(kept_note, hub->token_unsaved, note, notes, sizeof(notes)));
        set_line(hub, fw, note, kept_line);
    } else {
        memset(&s_line, 0, sizeof(s_line));
        s_line_ends = false;
    }
    if (strcmp(before.text, s_line.text) != 0 || !lv_color_eq(before.colour, s_line.colour) ||
        before.problem != s_line.problem) {
        redraw = true;
    }

    if (redraw) {
        render();
    } else if (s_live_page != NULL) {
        // The same pages from a later snapshot: its generated_at and time of arrival.
        ui_page_tick(&s_live, &pages->snapshot, s_live_page, pages->saved, held_seconds());
        make_room_for_scroll_bar();
    }
}

void ui_show_reset_countdown(int seconds_left)
{
    char number[16];
    snprintf(number, sizeof(number), "%d", seconds_left);
    show("Factory reset", UI_COLOUR_WARNING, number,
         "Keep holding BOOT to erase this display's setup.\n\nLet go now to cancel.", NULL, NULL);
    s_counting = true;
    render();
}

void ui_show_reset_erasing(void)
{
    show("Factory reset", UI_COLOUR_WARNING, NULL,
         "Erasing this display's setup. This takes a few seconds.\n\n"
         "You can let go of BOOT. Keep the display plugged in.",
         NULL, NULL);
    s_counting = true;
    render();
}
