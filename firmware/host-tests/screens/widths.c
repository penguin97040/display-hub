// The width LVGL gives some words in the firmware's fonts, as JSON, so another way of measuring
// them (the app's preview) can be compared:
//   dh_widths <file>
//
// {"fonts": [{"size": 16, "strong": false, "line": <px>}, ...],
//  "strings": [{"text": "...", "regular": {"16": <px>, ...}, "strong": {"16": <px>, ...}}, ...]}
//
// Every size a page can use, in both weights: also the pairs ui_font.c has no font for.

#include <stdio.h>

#include "host.h"
#include "lvgl.h"

extern const uint8_t _binary_Geist_Regular_ttf_start[];
extern const uint8_t _binary_Geist_Regular_ttf_end[];
extern const uint8_t _binary_Geist_SemiBold_ttf_start[];
extern const uint8_t _binary_Geist_SemiBold_ttf_end[];

static const int s_sizes[] = {16, 20, 24, 26, 30, 38, 48, 60, 72, 88};
#define SIZES (sizeof(s_sizes) / sizeof(s_sizes[0]))

// No quote, backslash or control character, so each goes into the JSON as it is.
static const char *const s_strings[] = {
    // Single letters, figures and signs.
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "a", "e", "g", "i", "j", "l", "m", "o", "r",
    "s", "t", "w", "A", "B", "I", "J", "M", "O", "T", "V", "W", "Y", ".", ",", ":", "-", "–", "+",
    "%", "°", "$", "€", "£", "/", "(", ")", "'", "!", "?", "&", "#", " ",
    // Pairs that are drawn closer together.
    "AV", "AW", "AY", "Av", "Ta", "Te", "To", "Tr", "VA", "Va", "WA", "We", "Yo", "LT", "LY", "P.",
    "r.", "11", "17", "71", "74", "7.", "fi", "fl", "ff", "ffi",
    // Figures with their units.
    "0%", "7%", "42%", "42.5%", "93%", "100%", "14°", "-3°", "21.5 °C", "-12.5 °C", "3.2 kW",
    "1.4 kW", "0.0 kW", "11.1 kW", "245 W", "1,234", "1234.5 k", "12345", "123456789",
    "1000000000000000", "-1000000000000000", "0.001", "3.142", "$64.10", "$1234.56", "NZ$12.00",
    "€9.99", "£120", "12 km/h", "110 km/h", "1013 hPa", "65 dB", "230 V", "8.5 A", "50 Hz",
    "512 MB", "1.5 TB", "940 Mbps", "23 ms", "72 bpm", "9,850 steps", "2.5 L", "350 g", "18 °",
    "10:30", "14:05", "2:30 pm", "24/12/2026", "3 h 20 min", "2 d 4 h", "45 s", "12 min",
    // Words from the display and its pages.
    "Weather", "Showers", "Cloud", "Sunny", "Rain", "Thu", "Fri", "Sat", "Mon", "Wednesday",
    "Home power", "Solar now", "House now", "Battery", "Home server", "Photo storage",
    "Backup drive", "Memory", "Processor", "Rain today", "Power bill so far", "Feels like 11°",
    "Full in about 50 minutes", "Backup drive is nearly full", "Updated 10 min ago",
    "Updated just now", "Stale. Updated 2 d ago", "Never updated", "Resets in 3 h 20 min",
    "Reset due", "No data available", "Nothing listed", "Update didn't work", "REPORTED",
    "ESTIMATE", "MANUAL", "UNAVAILABLE", "DEMO", "Five-hour allowance used", "Since midnight",
    "This display can't show this page.", "It may need a firmware update.", "Storage problem",
    "Waiting for setup", "Don't unplug or turn off this display.",
    "The quick brown fox jumps over the lazy dog", "SPHINX OF BLACK QUARTZ, JUDGE MY VOW",
    // Long words.
    "Taumatawhakatangihangakoauauotamatea", "Whangamōmona", "Paraparaumu", "Ōtorohanga",
    "Internationalisation", "Uncharacteristically", "Counterrevolutionaries", "Donaudampfschiff",
    "Rindfleischetikettierung", "incomprehensibilities", "wwwwwwwwww", "iiiiiiiiii", "llllllllll",
    "MMMMMMMMMM", "display-hub", "firmware/main", "a_long_file_name.json",
    // Accents and other letters the fonts have, and one they don't (a box is drawn).
    "Māori", "Kōwhai", "tūī", "ĀĒĪŌŪ", "āēīōū", "café", "naïve", "Zürich", "Ångström", "façade",
    "São Paulo", "Łódź", "Москва", "Привет", "½", "²", "×", "…", "“quoted”", "日本",
};
#define STRINGS (sizeof(s_strings) / sizeof(s_strings[0]))

// As ui_font.c makes them.
static lv_font_t *make(bool strong, int size)
{
    const uint8_t *start =
        strong ? _binary_Geist_SemiBold_ttf_start : _binary_Geist_Regular_ttf_start;
    const uint8_t *end = strong ? _binary_Geist_SemiBold_ttf_end : _binary_Geist_Regular_ttf_end;
    return lv_tiny_ttf_create_data_ex(start, (size_t)(end - start), size, LV_FONT_KERNING_NORMAL,
                                      96);
}

int main(int argc, char **argv)
{
    if (argc != 2) {
        fprintf(stderr, "usage: dh_widths <file>\n");
        return 2;
    }
    host_start();
    lv_font_t *fonts[2][SIZES];
    for (int strong = 0; strong < 2; strong++) {
        for (size_t i = 0; i < SIZES; i++) {
            fonts[strong][i] = make(strong, s_sizes[i]);
            if (fonts[strong][i] == NULL) {
                fprintf(stderr, "a font couldn't be made\n");
                return 1;
            }
        }
    }
    FILE *out = fopen(argv[1], "wb");
    if (out == NULL) {
        fprintf(stderr, "can't write %s\n", argv[1]);
        return 1;
    }
    fprintf(out, "{\n\"fonts\": [");
    for (int strong = 0; strong < 2; strong++) {
        for (size_t i = 0; i < SIZES; i++) {
            fprintf(out, "%s\n{\"size\": %d, \"strong\": %s, \"line\": %d}",
                    strong || i ? "," : "", s_sizes[i], strong ? "true" : "false",
                    (int)lv_font_get_line_height(fonts[strong][i]));
        }
    }
    fprintf(out, "\n],\n\"strings\": [");
    for (size_t n = 0; n < STRINGS; n++) {
        fprintf(out, "%s\n{\"text\": \"%s\"", n ? "," : "", s_strings[n]);
        for (int strong = 0; strong < 2; strong++) {
            fprintf(out, ", \"%s\": {", strong ? "strong" : "regular");
            for (size_t i = 0; i < SIZES; i++) {
                // As ui_page.c measures.
                lv_point_t extent;
                lv_text_get_size(&extent, s_strings[n], fonts[strong][i], 0, 0, LV_COORD_MAX,
                                 LV_TEXT_FLAG_EXPAND);
                fprintf(out, "%s\"%d\": %d", i ? ", " : "", s_sizes[i], (int)extent.x);
            }
            fprintf(out, "}");
        }
        fprintf(out, "}");
    }
    fprintf(out, "\n]\n}\n");
    if (fclose(out) != 0) {
        fprintf(stderr, "can't write %s\n", argv[1]);
        return 1;
    }
    printf("%zu strings\n", STRINGS);
    return 0;
}
