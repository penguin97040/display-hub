/*
 * Tests for dh_layout: which Custom layout pages a display takes, and where their parts go.
 *
 *   dh_layout_tests <protocol/v1/layout/...json>...
 *
 * The files are the shared sizing and limit files; crates/hub-protocol reads the same ones
 * (protocol/v1/layout/README.md).
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "dh_layout.h"

#define LEN(a) (sizeof(a) / sizeof(a)[0])

static int checks, failures;
/* What is being checked, for the message. */
static const char *where = "";

#define CHECK(c) \
    do { \
        checks++; \
        if (!(c)) { \
            failures++; \
            fprintf(stderr, "%s:%d: %s: CHECK(%s) failed\n", __FILE__, __LINE__, where, #c); \
        } \
    } while (0)

static dh_text_scratch scratch;
static dh_layout layout;
static dh_placed placed[DH_LAYOUT_MAX_PARTS];

/* The pretend font of protocol/v1/layout: every letter is half its size wide, and a line is a
 * quarter more than its size. Counts the letters it is asked about. */
static size_t letters_measured;

static int pretend(void *ctx, const char *s, size_t n, uint8_t size, bool strong)
{
    (void)ctx;
    (void)strong;
    if (s == NULL) {
        return size + size / 4;
    }
    int letters = 0;
    for (size_t i = 0; i < n; i++) {
        letters += ((unsigned char)s[i] & 0xC0) != 0x80;
    }
    letters_measured += (size_t)letters;
    return letters * size / 2;
}

/* ----- the shared files ----- */

static uint8_t *read_file(const char *path, size_t *len)
{
    FILE *f = fopen(path, "rb");
    if (!f) {
        return NULL;
    }
    size_t cap = 1 << 18;
    uint8_t *buf = malloc(cap);
    *len = buf ? fread(buf, 1, cap, f) : 0;
    fclose(f);
    if (*len == 0 || *len == cap) {
        free(buf);
        return NULL;
    }
    return buf;
}

static bool get(const dh_json_doc *doc, dh_json_value obj, const char *name, dh_json_value *v)
{
    if (dh_json_object_find(doc, obj, name, strlen(name), v) == 1) {
        return true;
    }
    fprintf(stderr, "%s: no \"%s\"\n", where, name);
    failures++;
    return false;
}

static bool is_number(const dh_json_doc *doc, dh_json_value obj, const char *name, long got)
{
    dh_json_value v;
    checks++;
    if (!get(doc, obj, name, &v)) {
        return false;
    }
    long want = (long)dh_json_number_double(doc, v);
    if (want != got) {
        fprintf(stderr, "  %s should be %ld, not %ld\n", name, want, got);
    }
    return want == got;
}

static bool is_true(const dh_json_doc *doc, dh_json_value obj, const char *name)
{
    dh_json_value v;
    return get(doc, obj, name, &v) && dh_json_type_of(doc, v) == DH_JSON_TRUE;
}

static void check_lines(const dh_json_doc *doc, dh_json_value spot, const dh_layout_part *p,
                        const dh_placed *at)
{
    dh_json_value lines, line;
    dh_json_iter it;
    if (!get(doc, spot, "lines", &lines) || !dh_json_array_begin(doc, lines, &it)) {
        CHECK(false);
        return;
    }
    const char *s = layout.words + p->words_at;
    size_t left = p->words_len;
    int high = 0;
    while (left > 0) {
        size_t next = 0;
        size_t n = dh_layout_line(s, left, at->w, at->size, at->strong, pretend, NULL, &next);
        CHECK(n <= next && next > 0 && next <= left);
        if (next == 0 || next > left) {
            return;
        }
        bool same = dh_json_array_next(doc, &it, &line) && dh_json_string_equals(doc, line, s, n);
        if (!same) {
            fprintf(stderr, "  line \"%.*s\"\n", (int)n, s);
        }
        CHECK(same);
        s += next;
        left -= next;
        high += pretend(NULL, NULL, 0, at->size, at->strong);
    }
    CHECK(!dh_json_array_next(doc, &it, &line));
    CHECK(p->type > DH_PART_NUMBER || high == at->h);
}

static void check_sizing(const dh_json_doc *doc, dh_json_value root)
{
    static const char *const types[] = {"text", "number", "bar", "box", "row", "column"};
    dh_json_value width, height, data, spots, spot, type;
    if (!get(doc, root, "width", &width) || !get(doc, root, "height", &height) ||
        !get(doc, root, "layout", &data) || !get(doc, root, "spots", &spots)) {
        return;
    }
    bool ok = dh_layout_read(doc, data, &layout, &scratch) == DH_LAYOUT_OK;
    CHECK(ok);
    if (!ok) {
        return;
    }
    bool scrolls = false;
    int high = dh_layout_place(&layout, (int)dh_json_number_double(doc, width),
                               (int)dh_json_number_double(doc, height), pretend, NULL, placed,
                               &scrolls);
    CHECK(is_number(doc, root, "laid_height", high));
    CHECK(is_true(doc, root, "scrolls") == scrolls);
    CHECK(dh_json_array_length(doc, spots) == layout.count);
    dh_json_iter it;
    if (!dh_json_array_begin(doc, spots, &it)) {
        return;
    }
    for (size_t i = 0; i < layout.count && dh_json_array_next(doc, &it, &spot); i++) {
        const dh_layout_part *p = &layout.parts[i];
        const dh_placed *at = &placed[i];
        int before = failures;
        CHECK(get(doc, spot, "type", &type) &&
              dh_json_string_equals(doc, type, types[p->type], strlen(types[p->type])));
        CHECK(is_number(doc, spot, "x", at->x));
        CHECK(is_number(doc, spot, "y", at->y));
        CHECK(is_number(doc, spot, "w", at->w));
        CHECK(is_number(doc, spot, "h", at->h));
        CHECK(is_number(doc, spot, "size", at->size));
        CHECK(is_true(doc, spot, "strong") == at->strong);
        check_lines(doc, spot, p, at);
        if (failures > before) {
            fprintf(stderr, "  in part %zu\n", i);
        }
    }
}

/* Every limit at its edge and one over, as a display answers. */
static void check_limits(const dh_json_doc *doc, dh_json_value cases)
{
    static const char *const answers[] = {
        [DH_LAYOUT_OK] = "ok",
        [DH_LAYOUT_UNKNOWN_PART] = "unknown_kind",
        [DH_LAYOUT_BAD] = "bad_data",
    };
    dh_json_iter it;
    dh_json_value c, data, want, name;
    CHECK(dh_json_array_length(doc, cases) > 0);
    if (!dh_json_array_begin(doc, cases, &it)) {
        return;
    }
    while (dh_json_array_next(doc, &it, &c)) {
        if (!get(doc, c, "data", &data) || !get(doc, c, "display", &want) ||
            !get(doc, c, "name", &name)) {
            return;
        }
        const char *got = answers[dh_layout_read(doc, data, &layout, &scratch)];
        bool same = dh_json_string_equals(doc, want, got, strlen(got));
        if (!same) {
            char text[200];
            size_t n;
            (void)dh_json_string_copy(doc, name, text, sizeof text, &n);
            fprintf(stderr, "  \"%s\" gave %s\n", text, got);
        }
        CHECK(same);
    }
}

static void test_shared_files(char *const paths[], int count)
{
    int sizing = 0, limits = 0;
    for (int i = 0; i < count; i++) {
        const char *slash = strrchr(paths[i], '/');
        where = slash ? slash + 1 : paths[i];
        size_t len;
        uint8_t *file = read_file(paths[i], &len);
        CHECK(file != NULL);
        if (!file) {
            continue;
        }
        dh_json_doc doc;
        dh_json_value root, cases;
        bool parsed = dh_json_parse(&doc, file, len, NULL, &root) == DH_JSON_OK;
        CHECK(parsed);
        if (parsed && dh_json_object_find(&doc, root, "cases", 5, &cases) == 1) {
            check_limits(&doc, cases);
            limits++;
        } else if (parsed) {
            check_sizing(&doc, root);
            sizing++;
        }
        free(file);
    }
    where = "the shared files";
    CHECK(sizing >= 25 && limits >= 12);
    printf("%d sizing files, %d limit files\n", sizing, limits);
}

/* ----- what the shared files don't say ----- */

static dh_layout_status read(const char *json)
{
    dh_json_doc doc;
    dh_json_value root;
    where = json;
    if (dh_json_parse(&doc, (const uint8_t *)json, strlen(json), NULL, &root) != DH_JSON_OK) {
        CHECK(false);
        return DH_LAYOUT_BAD;
    }
    return dh_layout_read(&doc, root, &layout, &scratch);
}

static void test_no_parts(void)
{
    bool scrolls = true;
    where = "no parts";
    memset(&layout, 0, sizeof layout);
    CHECK(dh_layout_place(&layout, 336, 293, pretend, NULL, placed, &scrolls) == 0);
    CHECK(!scrolls);
}

/* What a part is without its optional fields, and what the struct says of one with them. */
static void test_fields(void)
{
    CHECK(read("{\"parts\":[{\"type\":\"text\",\"text\":\"Hi\"},{\"type\":\"number\",\"value\":1},"
               "{\"type\":\"bar\",\"percent\":5},{\"type\":\"row\",\"parts\":[{\"type\":\"box\","
               "\"parts\":[{\"type\":\"column\",\"parts\":[{\"type\":\"bar\"}]}]}]},"
               "{\"type\":\"text\",\"colour\":\"bad\"}]}") == DH_LAYOUT_OK);
    const dh_layout_part *p = layout.parts;
    CHECK(layout.count == 8 && layout.gap == 12);
    CHECK(p[0].type == DH_PART_TEXT && p[0].end == 1 && p[0].share == 1 && p[0].size == 20 &&
          !p[0].strong && p[0].known && p[0].colour == DH_COLOUR_TEXT &&
          p[0].align == DH_ALIGN_START && p[0].words_len == 2);
    CHECK(p[1].type == DH_PART_NUMBER && p[1].size == 48 && p[1].strong && p[1].known);
    CHECK(p[2].type == DH_PART_BAR && p[2].known && !p[2].thin && p[2].thousandths == 50);
    CHECK(p[3].type == DH_PART_ROW && p[3].end == 7 && p[3].gap == 12 &&
          p[3].align == DH_ALIGN_MIDDLE);
    CHECK(p[4].type == DH_PART_BOX && p[4].end == 7 && p[4].gap == 4 && p[4].share == 1);
    CHECK(p[5].type == DH_PART_COLUMN && p[5].end == 7 && p[5].gap == 4);
    CHECK(p[6].type == DH_PART_BAR && p[6].end == 7 && !p[6].known && p[6].thousandths == 0);
    /* Words that aren't known are a dash, and grey whatever was asked for. */
    CHECK(p[7].type == DH_PART_TEXT && !p[7].known && p[7].colour == DH_COLOUR_QUIET &&
          strcmp(layout.words + p[7].words_at, "\xe2\x80\x93") == 0 && p[7].words_len == 3);

    CHECK(read("{\"gap\":0,\"parts\":[{\"type\":\"row\",\"gap\":3,\"align\":\"bottom\",\"parts\":["
               "{\"type\":\"number\",\"value\":2,\"size\":\"title\",\"colour\":\"good\","
               "\"align\":\"right\",\"width\":\"fit\"},{\"type\":\"bar\",\"percent\":null,"
               "\"thin\":true,\"colour\":\"warning\",\"width\":12}]},"
               "{\"type\":\"text\",\"text\":\"a\",\"size\":\"small-bold\",\"width\":7}]}") ==
          DH_LAYOUT_OK);
    CHECK(layout.gap == 0 && p[0].gap == 3 && p[0].align == DH_ALIGN_END);
    CHECK(p[1].size == 26 && p[1].strong && p[1].colour == DH_COLOUR_GOOD &&
          p[1].align == DH_ALIGN_END && p[1].share == DH_SHARE_FIT);
    CHECK(p[2].thin && !p[2].known && p[2].colour == DH_COLOUR_WARNING && p[2].share == 12);
    CHECK(p[3].size == 16 && p[3].strong && p[3].share == 1); /* it isn't in a row */
}

static void test_numbers(void)
{
    static const struct {
        const char *fields, *words;
    } cases[] = {
        {"\"value\":0", "0"},
        {"\"value\":-0.0", "0"},
        {"\"value\":-0.4", "0"},
        {"\"value\":-0.6", "-1"},
        {"\"value\":0.5", "0"},
        {"\"value\":1.5", "2"},
        {"\"value\":2.5", "2"},
        {"\"value\":-5,\"prefix\":\"$\"", "-$5"},
        {"\"value\":64.1,\"decimals\":2,\"prefix\":\"$\"", "$64.10"},
        {"\"value\":82,\"unit\":\"%\"", "82%"},
        {"\"value\":14,\"unit\":\"\xc2\xb0\"", "14\xc2\xb0"},
        {"\"value\":14,\"unit\":\"\xc2\xb0""C\"", "14 \xc2\xb0""C"},
        {"\"value\":3.2,\"decimals\":1,\"unit\":\"kW\"", "3.2 kW"},
        {"\"value\":-1e15,\"decimals\":3,\"unit\":\"W\"", "-1000000000000000.000 W"},
        {"\"value\":null,\"prefix\":\"$\",\"unit\":\"kW\"", "\xe2\x80\x93"},
        {"\"unit\":\"kW\"", "\xe2\x80\x93"},
    };
    for (size_t i = 0; i < LEN(cases); i++) {
        char json[200];
        snprintf(json, sizeof json, "{\"parts\":[{\"type\":\"number\",%s}]}", cases[i].fields);
        CHECK(read(json) == DH_LAYOUT_OK);
        CHECK(strcmp(layout.words, cases[i].words) == 0);
        CHECK(layout.parts[0].words_len == strlen(cases[i].words));
    }
    /* Ten times the double, then to the nearest. */
    CHECK(read("{\"parts\":[{\"type\":\"bar\",\"percent\":8.35}]}") == DH_LAYOUT_OK);
    CHECK(layout.parts[0].thousandths == 84);
    CHECK(read("{\"parts\":[{\"type\":\"bar\",\"percent\":100}]}") == DH_LAYOUT_OK);
    CHECK(layout.parts[0].thousandths == 1000);
}

/* A page of long words in the narrowest space: one letter a line, and still little work. */
static void test_worst_case(void)
{
    char json[4096];
    size_t n = (size_t)snprintf(json, sizeof json, "{\"parts\":[{\"type\":\"row\",\"gap\":0,"
                                                   "\"parts\":[");
    for (int k = 0; k < 4; k++) {
        n += (size_t)snprintf(json + n, sizeof json - n, "%s{\"type\":\"text\",\"text\":\"",
                              k ? "," : "");
        memset(json + n, k % 2 ? '.' : 'm', 280);
        n += 280;
        n += (size_t)snprintf(json + n, sizeof json - n, "\"}");
    }
    snprintf(json + n, sizeof json - n, "]}]}");
    CHECK(read(json) == DH_LAYOUT_OK);
    where = "the worst case";
    static const int widths[] = {0, 1, 32, 336, 100000, -5};
    for (size_t i = 0; i < LEN(widths); i++) {
        bool scrolls;
        letters_measured = 0;
        int high = dh_layout_place(&layout, widths[i], 293, pretend, NULL, placed, &scrolls);
        /* Two passes over 1,120 letters, each looked at a few dozen times at most. */
        CHECK(letters_measured < 2u * 1120u * 40u);
        CHECK(widths[i] != 0 || (high == 280 * 20 && scrolls));
    }
}

int main(int argc, char **argv)
{
    test_shared_files(argv + 1, argc - 1);
    test_no_parts();
    test_fields();
    test_numbers();
    test_worst_case();
    printf("%d checks, %d failures\n", checks, failures);
    return failures ? 1 : 0;
}
