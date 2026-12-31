/* A C program that shows its own data on a page: examples/dashboard/index.html asks for it with
 * host.sales(). The numbers are handed over as arrays, which is quick even for many of them.
 *
 *     cargo build --release -p tb-ffi
 *     cc examples/embed.c -Icrates/ffi/include target/release/libtinybrowser.a -lpthread -ldl -lm -o embed
 *     ./embed examples/dashboard/index.html dashboard.bmp
 *
 * On Windows, the page is shown in a window if no picture is asked for:
 *
 *     cl examples\embed.c /Icrates\ffi\include target\release\tinybrowser.dll.lib
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "tinybrowser.h"

enum { ORDERS = 20000, PRODUCTS = 6, WIDTH = 1000, HEIGHT = 1200 };

static double random_number(void) {
    static unsigned state = 1;
    state = state * 1103515245u + 12345u;
    return (state >> 16) / 65536.0;
}

/* host.sales(): this would come from a database or a file. */
static tb_value *sales(void *user, const tb_value *arguments, const char **error) {
    (void)user, (void)arguments;
    static const struct { const char *name, *category; double price; } products[PRODUCTS] = {
        { "Desk lamp", "Lighting", 39 }, { "Floor lamp", "Lighting", 119 }, { "Kettle", "Kitchen", 45 },
        { "Teapot", "Kitchen", 28 }, { "Bookend", "Office", 15 }, { "Chair", "Office", 210 },
    };
    double *time = malloc(ORDERS * sizeof *time), *value = malloc(ORDERS * sizeof *value);
    int32_t *region = malloc(ORDERS * sizeof *region), *product = malloc(ORDERS * sizeof *product);
    uint8_t *returned = malloc(ORDERS);
    tb_value *out = NULL;
    if (time && value && region && product && returned) {
        for (int i = 0; i < ORDERS; i++) {
            int p = product[i] = (int)(random_number() * PRODUCTS);
            time[i] = 1735689600000.0 + (double)(int)(random_number() * 365 * 24) * 3600000.0; /* in 2025 */
            region[i] = random_number() < 0.6 ? 0 : 1;
            value[i] = products[p].price * (1 + (int)(random_number() * 3));
            returned[i] = random_number() < 0.04;
        }
        tb_value *regions = tb_value_list(), *list = tb_value_list();
        tb_list_add(regions, tb_value_text("Shops", TB_TERMINATED));
        tb_list_add(regions, tb_value_text("Online", TB_TERMINATED));
        for (int i = 0; i < PRODUCTS; i++) {
            tb_value *p = tb_value_map();
            tb_map_set(p, "name", tb_value_text(products[i].name, TB_TERMINATED));
            tb_map_set(p, "category", tb_value_text(products[i].category, TB_TERMINATED));
            tb_map_set(p, "price", tb_value_number(products[i].price));
            tb_list_add(list, p);
        }
        out = tb_value_map();
        tb_map_set(out, "source", tb_value_text("Orders of a C program", TB_TERMINATED));
        tb_map_set(out, "regions", regions);
        tb_map_set(out, "products", list);
        tb_map_set(out, "time", tb_value_doubles(time, ORDERS));
        tb_map_set(out, "region", tb_value_ints(region, ORDERS));
        tb_map_set(out, "product", tb_value_ints(product, ORDERS));
        tb_map_set(out, "value", tb_value_doubles(value, ORDERS));
        tb_map_set(out, "returned", tb_value_bytes(returned, ORDERS));
    } else {
        *error = "There is not enough memory";
    }
    free(time), free(value), free(region), free(product), free(returned);
    return out;
}

static char *read_file(const char *name, size_t *length) {
    FILE *f = fopen(name, "rb");
    if (!f) return NULL;
    char *text = NULL;
    if (fseek(f, 0, SEEK_END) == 0) {
        long n = ftell(f);
        rewind(f);
        text = n < 0 ? NULL : malloc((size_t)n + 1);
        *length = text ? fread(text, 1, (size_t)n, f) : 0;
    }
    fclose(f);
    return text;
}

static void put(uint8_t *to, uint32_t v) {
    for (int i = 0; i < 4; i++) to[i] = (uint8_t)(v >> 8 * i);
}

/* A BMP file has the pixels as Windows does, from the top if the height is negative. */
static bool write_picture(const char *name, const uint8_t *pixels) {
    uint8_t head[54] = { 'B', 'M' };
    uint32_t bytes = WIDTH * HEIGHT * 4;
    put(head + 2, 54 + bytes), put(head + 10, 54), put(head + 14, 40);
    put(head + 18, WIDTH), put(head + 22, (uint32_t)-HEIGHT), put(head + 26, 1 | 32 << 16), put(head + 34, bytes);
    FILE *f = fopen(name, "wb");
    if (!f) return false;
    bool ok = fwrite(head, 1, sizeof head, f) == sizeof head && fwrite(pixels, 1, bytes, f) == bytes;
    return fclose(f) == 0 && ok;
}

static void tell(const tb_event *e) {
    if (e->kind == TB_EVENT_CONSOLE) fprintf(stderr, "%s\n", tb_value_as_text(tb_value_get(e->value, "text"), NULL));
}

#ifdef _WIN32
static bool on_event(void *user, tb_view *view, const tb_event *e) {
    (void)user, (void)view;
    tell(e);
    return true;
}
#endif

int main(int count, char **names) {
    size_t length = 0;
    char *html = count > 1 ? read_file(names[1], &length) : NULL;
    if (!html) return fprintf(stderr, "Usage: embed page.html [picture.bmp]\n"), 2;
    tb_config config;
    tb_config_init(&config);
    config.width = WIDTH, config.height = HEIGHT;
    config.background = 0xffffffff;

    int result = 0;
    if (count > 2) {
        /* Without a window, the program waits until the page is ready and takes a picture. */
        tb_view *view = tb_view_new(&config);
        tb_view_bind(view, "sales", sales, NULL, NULL);
        tb_view_load_html(view, html, length, "about:blank");
        tb_view_settle(view, 10000);
        tb_event event;
        while (tb_view_next_event(view, &event)) tell(&event);
        uint8_t *pixels = malloc(WIDTH * HEIGHT * 4);
        tb_view_frame(view, NULL, 0);
        if (pixels) tb_view_paint(view, pixels, WIDTH * 4, NULL, TB_BGRA);
        if (!pixels || !write_picture(names[2], pixels)) result = 1, fprintf(stderr, "Cannot write %s\n", names[2]);
        free(pixels);
        tb_view_free(view);
    } else {
#ifdef _WIN32
        tb_window *window = tb_window_new(NULL, &config, on_event, NULL);
        tb_view *view = tb_window_view(window);
        tb_view_bind(view, "sales", sales, NULL, NULL);
        tb_view_load_html(view, html, length, "about:blank");
        tb_window_run(window);
        tb_window_free(window);
#else
        /* A program with a window of its own calls tb_view_run() from its loop, see tinybrowser.h. */
        result = 2, fprintf(stderr, "Usage: embed page.html picture.bmp\n");
#endif
    }
    free(html);
    return result;
}
