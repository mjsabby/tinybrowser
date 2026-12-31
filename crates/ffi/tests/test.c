/* Uses the engine as a C program does. Prints what is wrong and returns 1 then. */
#include "tinybrowser.h"

#include <math.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static int failures = 0;
#define CHECK(x) \
    do { \
        if (!(x)) { \
            printf("%s:%d: %s\n", __FILE__, __LINE__, #x); \
            failures++; \
        } \
    } while (0)

static int wakes = 0, released = 0, forgotten = 0;

static void wake(void *user) {
    __atomic_add_fetch((int *)user, 1, __ATOMIC_SEQ_CST);
}

static void forget(void *user) {
    (void)user;
    __atomic_add_fetch(&forgotten, 1, __ATOMIC_SEQ_CST);
}

static void *answer_later(void *reply) {
    tb_reply_head(reply, 200, "Content-Type: text/plain\nX-Test: yes\n", NULL);
    tb_reply_data(reply, (const uint8_t *)"from C", 6);
    tb_reply_end(reply);
    return NULL;
}

static bool load(void *user, const tb_request *request, tb_reply *reply) {
    (void)user;
    if (strcmp(request->url, "app://data/text") == 0) {
        CHECK(strcmp(request->method, "POST") == 0 && request->body_length == 3);
        CHECK(memcmp(request->body, "a=b", 3) == 0);
        CHECK(strstr(request->headers, "x-own: 1\n") != NULL);
        pthread_t t;
        pthread_create(&t, NULL, answer_later, reply);
        pthread_detach(t);
        return true;
    }
    if (strcmp(request->url, "app://data/none") == 0) {
        tb_reply_fail(reply, "There is nothing");
        return true;
    }
    return false;
}

static tb_view *shared;

static tb_value *sum(void *user, const tb_value *arguments, const char **error) {
    size_t n = 0;
    const double *all = tb_value_as_array(tb_value_at(arguments, 0), &n);
    if (all == NULL || tb_value_type(tb_value_at(arguments, 0)) != TB_DOUBLES) {
        *error = "This needs a Float64Array";
        return NULL;
    }
    /* The view is busy. */
    CHECK(tb_view_eval(shared, "1", TB_TERMINATED, NULL) == NULL);
    CHECK(tb_view_run(shared, NULL) == TB_WAIT_IDLE);
    double s = *(double *)user;
    for (size_t i = 0; i < n; i++) s += all[i];
    return tb_value_number(s);
}

static void release(void *user) {
    (void)user;
    released++;
}

static void *give_later(void *answer) {
    tb_value *map = tb_value_map(), *list = tb_value_list();
    const double column[] = {1.5, NAN, 3};
    tb_list_add(list, tb_value_text("x\0y", 3));
    tb_list_add(list, tb_value_doubles(column, 3));
    tb_map_set(map, "list", list);
    tb_map_set(map, "ok", tb_value_bool(true));
    tb_answer_give(answer, map);
    return NULL;
}

static void query(void *user, const tb_value *arguments, tb_answer *answer) {
    (void)user;
    if (tb_value_count(arguments) == 0) {
        tb_answer_fail(answer, "What?");
        return;
    }
    pthread_t t;
    pthread_create(&t, NULL, give_later, answer);
    pthread_detach(t);
}

static void *stop_later(void *handle) {
    struct timespec t = {0, 100000000};
    nanosleep(&t, NULL);
    tb_interrupt_stop(handle);
    return NULL;
}

/* Whether a script gives a text. */
static bool gives(tb_view *view, const char *script, const char *text) {
    char *error = NULL;
    tb_value *v = tb_view_eval(view, script, TB_TERMINATED, &error);
    const char *s = v ? tb_value_as_text(v, NULL) : error;
    bool ok = s != NULL && strcmp(s, text) == 0;
    if (!ok) printf("%s gives %s\n", script, s ? s : "something else");
    tb_value_free(v);
    tb_text_free(error);
    return ok;
}

int main(void) {
    CHECK(strlen(tb_version()) >= 5);

    /* Values. */
    tb_value *v = tb_value_from_json("{\"a\": [1, true, null, \"\\u00e4\"], \"b\": {\"c\": 0.5}}", TB_TERMINATED);
    CHECK(tb_value_type(v) == TB_MAP && tb_value_count(v) == 2);
    const tb_value *a = tb_value_get(v, "a");
    CHECK(tb_value_type(a) == TB_LIST && tb_value_count(a) == 4);
    CHECK(tb_value_as_number(tb_value_at(a, 0)) == 1 && tb_value_as_bool(tb_value_at(a, 1)));
    CHECK(tb_value_type(tb_value_at(a, 2)) == TB_NULL && tb_value_at(a, 4) == NULL);
    size_t n = 0;
    CHECK(strcmp(tb_value_as_text(tb_value_at(a, 3), &n), "\xc3\xa4") == 0 && n == 2);
    CHECK(strcmp(tb_value_name_at(v, 1), "b") == 0 && tb_value_get(v, "x") == NULL);
    CHECK(tb_value_as_number(tb_value_get(tb_value_at(v, 1), "c")) == 0.5);
    char *json = tb_value_to_json(v);
    CHECK(strcmp(json, "{\"a\":[1,true,null,\"\xc3\xa4\"],\"b\":{\"c\":0.5}}") == 0);
    tb_text_free(json);
    tb_value *copy = tb_value_copy(v);
    tb_value_free(v);
    CHECK(tb_value_count(copy) == 2);
    tb_value_free(copy);
    CHECK(tb_value_from_json("[1,", TB_TERMINATED) == NULL);

    /* A page. */
    tb_config config;
    tb_config_init(&config);
    CHECK(config.size == sizeof config);
    config.width = 64, config.height = 48, config.scale = 2, config.scrollbars = false;
    config.user = &wakes, config.wake = wake, config.load = load, config.release = forget;
    tb_view *view = tb_view_new(&config);
    CHECK(view != NULL);
    shared = view;
    double start = 100;
    tb_view_bind(view, "sum", sum, &start, release);
    tb_view_bind_async(view, "query", query, NULL, release);
    tb_view_load_html(
        view,
        "<!DOCTYPE html><html lang=en><head><title>Test</title><style>html{background:#102030}"
        "#b{position:absolute;left:8px;top:4px;width:16px;height:8px;background:#f80}</style></head><body>"
        "<div id=b></div><input id=i style='position:absolute;top:14px;left:0;width:30px'><script>"
        "b.onclick = () => host.postMessage({ n: new Uint8Array([1, 2]) });"
        "let got; host.addEventListener('message', (e) => got = e.data);"
        "</script></body></html>",
        TB_TERMINATED, "https://example.org/a");
    CHECK(tb_view_settle(view, 5000));
    char *title = tb_view_title(view), *url = tb_view_url(view);
    CHECK(strcmp(title, "Test") == 0 && strcmp(url, "https://example.org/a") == 0);
    tb_text_free(title);
    tb_text_free(url);

    /* Pictures. The rows are longer than they need to be. */
    uint32_t pixels[80 * 48];
    memset(pixels, 0x55, sizeof pixels);
    tb_view_invalidate(view);
    tb_rect rects[TB_MAX_RECTS];
    CHECK(tb_view_frame(view, rects, TB_MAX_RECTS) == 1);
    CHECK(rects[0].x == 0 && rects[0].y == 0 && rects[0].width == 64 && rects[0].height == 48);
    tb_view_paint(view, pixels, 80 * 4, NULL, TB_RGBA);
    const uint8_t *p = (const uint8_t *)&pixels[0];
    CHECK(p[0] == 0x10 && p[1] == 0x20 && p[2] == 0x30 && p[3] == 0xff);
    p = (const uint8_t *)&pixels[80 * 10 + 20];
    CHECK(p[0] == 0xff && p[1] == 0x88 && p[2] == 0);
    CHECK(pixels[64] == 0x55555555 && pixels[80 * 47 + 64] == 0x55555555);
    tb_rect part = {16, 8, 8, 8};
    tb_view_paint(view, pixels, 80 * 4, &part, TB_BGRA);
    CHECK(p[0] == 0 && p[1] == 0x88 && p[2] == 0xff);
    p = (const uint8_t *)&pixels[0];
    CHECK(p[0] == 0x10);
    CHECK(gives(view, "b.style.background = '#fff'; 'ok'", "ok"));
    CHECK(tb_view_run(view, NULL) == TB_WAIT_FRAME);
    CHECK(tb_view_frame(view, rects, TB_MAX_RECTS) == 1 && rects[0].x == 16 && rects[0].width == 32);

    /* The user. */
    tb_pointer e = {.phase = TB_DOWN, .x = 10, .y = 6};
    CHECK(tb_view_pointer(view, &e));
    e.phase = TB_UP;
    tb_view_pointer(view, &e);
    e.y = 20, e.phase = TB_DOWN;
    tb_view_pointer(view, &e);
    e.phase = TB_UP;
    tb_view_pointer(view, &e);
    tb_view_key(view, "a", "KeyA", true, false, 0);
    tb_view_text(view, "a");
    tb_view_compose(view, "\xc3\xa4", 2, 2);
    CHECK(gives(view, "i.value", "a\xc3\xa4"));
    bool has_message = false, has_input = false;
    tb_event event;
    while (tb_view_next_event(view, &event)) {
        if (event.kind == TB_EVENT_MESSAGE) {
            const uint8_t *bytes = tb_value_as_array(tb_value_get(event.value, "n"), &n);
            has_message = n == 2 && bytes[1] == 2 && strcmp(event.name, "message") == 0;
        }
        if (event.kind == TB_EVENT_TEXT_INPUT && tb_value_type(event.value) == TB_MAP) {
            has_input = strcmp(tb_value_as_text(tb_value_get(event.value, "type"), NULL), "text") == 0;
        }
    }
    CHECK(has_message);
    tb_view_run(view, NULL);
    tb_view_frame(view, NULL, 0);
    while (tb_view_next_event(view, &event)) {
        has_input |= event.kind == TB_EVENT_TEXT_INPUT && tb_value_type(event.value) == TB_MAP;
    }
    CHECK(has_input);

    /* Scripts. */
    v = tb_view_eval(view, "host.sum(new Float64Array([1, 2, 3.5]))", TB_TERMINATED, NULL);
    CHECK(tb_value_as_number(v) == 106.5);
    tb_value_free(v);
    CHECK(gives(view, "try { host.sum(1) } catch (e) { e.message }", "This needs a Float64Array"));
    CHECK(gives(view, "throw new TypeError('no')", "TypeError: no\n    at eval:1:7"));
    v = tb_view_eval_wait(view, "new Promise((r) => setTimeout(r, 5, 7))", TB_TERMINATED, 1000, NULL);
    CHECK(tb_value_as_number(v) == 7);
    tb_value_free(v);
    char *error = NULL;
    CHECK(tb_view_eval(view, "null.x", TB_TERMINATED, &error) == NULL && error != NULL);
    tb_text_free(error);
    int before = __atomic_load_n(&wakes, __ATOMIC_SEQ_CST);
    CHECK(gives(
        view,
        "var out = []; host.query(1).then((r) => out.push(r.list[0].length, r.list[1][2], r.ok));"
        "host.query().catch((e) => out.push(e.message));"
        "fetch('app://data/text', { method: 'POST', body: 'a=b', headers: { 'X-Own': 1 } })"
        ".then(async (r) => out.push(r.headers.get('x-test') + await r.text()));"
        "fetch('app://data/none').catch((e) => out.push(e.name)); 'ok'",
        "ok"));
    CHECK(tb_view_settle(view, 5000));
    CHECK(__atomic_load_n(&wakes, __ATOMIC_SEQ_CST) > before);
    CHECK(gives(view, "out.map(String).sort().join()", "3,3,TypeError,What?,true,yesfrom C"));
    v = tb_value_from_json("{\"rows\": [[1, 2]]}", TB_TERMINATED);
    tb_view_post_message(view, v);
    tb_value_free(v);
    CHECK(gives(view, "JSON.stringify(got)", "{\"rows\":[[1,2]]}"));

    /* A script that never ends. */
    tb_interrupt *stop = tb_view_interrupt(view);
    pthread_t t;
    pthread_create(&t, NULL, stop_later, stop);
    CHECK(tb_view_eval(view, "for (;;);", TB_TERMINATED, NULL) == NULL);
    pthread_join(t, NULL);
    CHECK(gives(view, "let k = 0; for (let i = 0; i < 1e6; i++) k++; String(k)", "1000000"));
    tb_interrupt_free(stop);

    /* Wrong use is no reason to fall over. */
    tb_view_run(NULL, NULL);
    tb_view_paint(view, NULL, 0, NULL, TB_RGBA);
    tb_view_paint(view, pixels, 8, NULL, TB_RGBA);
    CHECK(!tb_view_go(view, -1) && !tb_view_can_go(view, 5));
    config.size = 1;
    CHECK(tb_view_new(&config) == NULL);

    CHECK(released == 0 && forgotten == 0);
    tb_view_free(view);
    /* Another thread can still have it for a moment. */
    for (int i = 0; i < 1000 && !__atomic_load_n(&forgotten, __ATOMIC_SEQ_CST); i++) usleep(1000);
    CHECK(forgotten == 1);
    CHECK(released == 2);
    if (failures == 0) printf("all is well\n");
    return failures != 0;
}
