/* A program for Windows with a page as a part of its window. */
#include "tinybrowser.h"

#include <stdio.h>
#include <string.h>
#include <windows.h>

static int failures;
#define CHECK(x) \
    do { \
        if (!(x)) { \
            printf("line %d: %s\n", __LINE__, #x); \
            failures++; \
        } \
    } while (0)

static int titles, messages, closed;

static bool on_event(void *user, tb_view *view, const tb_event *event) {
    CHECK(user == &titles);
    if (event->kind == TB_EVENT_TITLE) {
        titles++;
        CHECK(!strcmp(tb_value_as_text(event->value, NULL), "Part"));
    }
    if (event->kind == TB_EVENT_MESSAGE) {
        messages++;
        /* The view can be used here. */
        tb_value *v = tb_view_eval(view, "innerWidth", TB_TERMINATED, NULL);
        CHECK(tb_value_as_number(v) == tb_value_as_number(event->value));
        tb_value_free(v);
    }
    if (event->kind == TB_EVENT_CLOSE) {
        closed++;
        return false;
    }
    return true;
}

static void loop(DWORD milliseconds) {
    DWORD end = GetTickCount() + milliseconds;
    while ((LONG)(end - GetTickCount()) > 0) {
        MSG m;
        while (PeekMessageW(&m, NULL, 0, 0, PM_REMOVE)) {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        Sleep(1);
    }
}

int main(void) {
    HWND parent = CreateWindowExW(0, L"STATIC", L"Program", WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0, 0, 500, 400, NULL,
        NULL, NULL, NULL);
    CHECK(parent != NULL);
    tb_config config;
    tb_config_init(&config);
    config.width = 200, config.height = 100;
    tb_window *w = tb_window_new(parent, &config, on_event, &titles);
    CHECK(w != NULL);
    HWND own = tb_window_handle(w);
    CHECK(IsWindow(own) && GetParent(own) == parent);
    tb_view_load_html(tb_window_view(w),
        "<!DOCTYPE html><html lang=en><head><title>Part</title><style>body { margin: 0; background: #f00 }"
        "</style></head><body><script>host.postMessage(innerWidth);"
        "addEventListener('resize', () => host.postMessage(innerWidth))</script></body></html>",
        TB_TERMINATED, "about:blank");
    loop(150);
    CHECK(titles == 1 && messages == 1);
    SetWindowPos(own, NULL, 10, 10, 300, 200, SWP_NOZORDER);
    loop(150);
    CHECK(messages == 2);
    HDC dc = GetDC(own);
    CHECK(GetPixel(dc, 290, 190) == RGB(255, 0, 0));
    ReleaseDC(own, dc);
    tb_value_free(tb_view_eval(tb_window_view(w), "close()", TB_TERMINATED, NULL));
    loop(50);
    CHECK(closed == 1 && tb_window_handle(w) == own);
    DestroyWindow(parent);
    CHECK(tb_window_handle(w) == NULL);
    tb_window_free(w);

    w = tb_window_new(NULL, &config, NULL, NULL);
    CHECK(w != NULL);
    tb_view_load_html(tb_window_view(w), "<!DOCTYPE html><p>a<script>setTimeout(() => close(), 50)</script>",
        TB_TERMINATED, "about:blank");
    tb_window_run(w);
    CHECK(tb_window_handle(w) == NULL);
    tb_window_free(w);
    puts(failures ? "something is wrong" : "all is well");
    return failures != 0;
}
