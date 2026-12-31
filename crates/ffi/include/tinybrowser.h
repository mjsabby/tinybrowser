/* tinybrowser: a browser engine to put into other programs.
 *
 * A tb_view is a page in a window or a part of one. The program gives it a size, tells it what
 * the user does, and gets pictures and events in return:
 *
 *     tb_config config;
 *     tb_config_init(&config);
 *     config.width = 800, config.height = 600;
 *     tb_view *view = tb_view_new(&config);
 *     tb_view_load_html(view, html, TB_TERMINATED, "https://example.org/");
 *     for (;;) {
 *         double milliseconds;
 *         switch (tb_view_run(view, &milliseconds)) {
 *             case TB_WAIT_FRAME: ... tb_view_frame() and tb_view_paint() when the screen is ready
 *             case TB_WAIT_UNTIL: ... call tb_view_run() again after this time
 *             case TB_WAIT_IDLE:  ... wait for the user or for config.wake
 *         }
 *         tb_event event;
 *         while (tb_view_next_event(view, &event)) ...
 *     }
 *
 * Rules:
 *  - A view and everything that belongs to it is used on the thread that has made it. Only
 *    tb_reply_..., tb_answer_... and tb_interrupt_... functions may be called on any thread.
 *  - A view cannot be used from a function that it is calling (config.load and functions for
 *    scripts); such calls do nothing. Remember what to do and do it afterwards.
 *  - All text is UTF-8. A length of TB_TERMINATED stands for text that ends with a zero.
 *  - What functions return as `char *` is given back with tb_text_free(), a `tb_value *` with
 *    tb_value_free(), unless it was handed to a function that takes it.
 *  - `const` pointers belong to somebody else, who says how long they stay valid.
 */
#ifndef TINYBROWSER_H
#define TINYBROWSER_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define TB_TERMINATED ((size_t)-1)

typedef struct tb_view tb_view;
typedef struct tb_value tb_value;
typedef struct tb_reply tb_reply;
typedef struct tb_answer tb_answer;
typedef struct tb_interrupt tb_interrupt;

/* A text such as "0.1.0" that stays valid. */
const char *tb_version(void);

void tb_text_free(char *text);

/* ---- values ---------------------------------------------------------------------------------
 * What goes back and forth between the program and scripts. */

typedef enum tb_type {
    TB_NULL = 0,
    TB_BOOL = 1,
    TB_NUMBER = 2,
    TB_TEXT = 3,
    TB_BYTES = 4,   /* Uint8Array and ArrayBuffer */
    TB_DOUBLES = 5, /* Float64Array, the quickest way to hand over a column of numbers */
    TB_FLOATS = 6,  /* Float32Array */
    TB_INTS = 7,    /* Int32Array */
    TB_LIST = 8,
    TB_MAP = 9 /* a plain object */
} tb_type;

tb_value *tb_value_null(void);
tb_value *tb_value_bool(bool value);
tb_value *tb_value_number(double value);
tb_value *tb_value_text(const char *text, size_t length);
/* These copy the numbers. */
tb_value *tb_value_bytes(const uint8_t *data, size_t count);
tb_value *tb_value_doubles(const double *data, size_t count);
tb_value *tb_value_floats(const float *data, size_t count);
tb_value *tb_value_ints(const int32_t *data, size_t count);
tb_value *tb_value_list(void);
tb_value *tb_value_map(void);
/* NULL if the text is not JSON. */
tb_value *tb_value_from_json(const char *text, size_t length);
tb_value *tb_value_copy(const tb_value *value);
void tb_value_free(tb_value *value);

/* Both take the item. */
void tb_list_add(tb_value *list, tb_value *item);
void tb_map_set(tb_value *map, const char *name, tb_value *item);

tb_type tb_value_type(const tb_value *value);
/* These give false or 0 for values of another type. */
bool tb_value_as_bool(const tb_value *value);
double tb_value_as_number(const tb_value *value);
/* The text, which also ends with a zero, or NULL. Valid as long as the value is. */
const char *tb_value_as_text(const tb_value *value, size_t *length);
/* The numbers in an array of one of the four kinds above, or NULL. */
const void *tb_value_as_array(const tb_value *value, size_t *count);
/* How many items a list, a map or an array has. */
size_t tb_value_count(const tb_value *value);
/* An item of a list or a map; it belongs to the value. NULL if there is none. */
const tb_value *tb_value_at(const tb_value *value, size_t index);
const char *tb_value_name_at(const tb_value *map, size_t index);
const tb_value *tb_value_get(const tb_value *map, const char *name);
char *tb_value_to_json(const tb_value *value);

/* ---- settings ------------------------------------------------------------------------------- */

typedef struct tb_font {
    const char *family;
    const uint8_t *data;
    size_t length;
} tb_font;

typedef struct tb_request {
    const char *method;
    const char *url;
    const char *headers; /* lines such as "accept: text/html\n" */
    const uint8_t *body;
    size_t body_length;
} tb_request;

typedef struct tb_config {
    size_t size; /* of this struct; set by tb_config_init() */
    uint32_t width; /* device pixels */
    uint32_t height;
    float scale; /* device pixels for each CSS pixel */
    uint32_t screen_width; /* device pixels, or 0 if it is not known */
    uint32_t screen_height;
    float safe_area[4]; /* covered space at the top, right, bottom and left, in CSS pixels */
    uint32_t background; /* 0xRRGGBBAA, behind pages that have none; can be transparent */
    uint32_t threads; /* that draw; 0 for a good number */
    size_t memory_limit; /* for scripts in bytes; 0 for none */
    const char *language; /* such as "en-US" */
    const char *timezone; /* such as "Europe/Berlin"; NULL for that of the system */
    const char *storage; /* the file for localStorage, or NULL */
    const tb_font *fonts;
    size_t font_count;
    bool dark;
    bool reduced_motion;
    bool touch; /* the user has fingers rather than a mouse */
    bool read_files; /* file: addresses may be loaded */
    bool follow_links; /* or else TB_EVENT_NAVIGATE is sent for each */
    bool scrollbars;
    bool manual_time; /* time only passes with tb_view_advance(), for tests */
    void *user; /* for the functions below */
    /* Called on any thread when tb_view_run() has something to do. */
    void (*wake)(void *user);
    /* Loads something for the page, on the thread of the view. Answers with tb_reply_...()
     * now or later, on any thread. Returns false to leave it to the engine, which knows
     * http:, data: and, if allowed, file: addresses. For https: it uses WinHTTP on Windows and the
     * program curl on Linux and macOS, if that is installed; elsewhere, this function has to load
     * it. The request is valid during the call. */
    bool (*load)(void *user, const tb_request *request, tb_reply *reply);
    /* Called on any thread when neither of these two is called any more, which can be some time
     * after tb_view_free(). Can be NULL. */
    void (*release)(void *user);
} tb_config;

void tb_config_init(tb_config *config);

/* First the head, then the data in as many pieces as there are, then the end or a failure,
 * both of which take the reply. `headers` has lines such as "content-type: text/html\n". `url` is
 * where the content came from in the end, or NULL for that of the request. */
void tb_reply_head(tb_reply *reply, int status, const char *headers, const char *url);
void tb_reply_data(tb_reply *reply, const uint8_t *data, size_t length);
void tb_reply_end(tb_reply *reply);
void tb_reply_fail(tb_reply *reply, const char *why);
/* Whether nobody waits for it any more. It still has to end. */
bool tb_reply_is_cancelled(const tb_reply *reply);

/* ---- views ---------------------------------------------------------------------------------- */

tb_view *tb_view_new(const tb_config *config);
void tb_view_free(tb_view *view);

/* `base` is the address of the document. */
void tb_view_load_html(tb_view *view, const char *html, size_t length, const char *base);
void tb_view_load_url(tb_view *view, const char *url);
void tb_view_reload(tb_view *view);
/* Goes some steps in the history, such as -1. */
bool tb_view_go(tb_view *view, int by);
bool tb_view_can_go(tb_view *view, int by);
char *tb_view_url(tb_view *view);
char *tb_view_title(tb_view *view);

typedef enum tb_wait {
    TB_WAIT_FRAME = 0, /* something has changed: call tb_view_frame() when the next picture is due */
    TB_WAIT_UNTIL = 1, /* call tb_view_run() again after some time */
    TB_WAIT_IDLE = 2   /* nothing happens unless the user, the program or a loader does something */
} tb_wait;

/* Does everything that is due. `milliseconds` can be NULL. */
tb_wait tb_view_run(tb_view *view, double *milliseconds);
/* Runs until everything has been loaded and nothing changes any more, or the time is over. */
bool tb_view_settle(tb_view *view, double milliseconds);
void tb_view_advance(tb_view *view, double milliseconds);

typedef struct tb_rect {
    int32_t x, y, width, height;
} tb_rect;

#define TB_MAX_RECTS 24

/* Makes the next picture. Returns how many areas have changed, and writes them to `rects`.
 * With less space than TB_MAX_RECTS several areas can become one. */
size_t tb_view_frame(tb_view *view, tb_rect *rects, size_t capacity);

/* The order of the parts of a pixel in memory. Alpha is premultiplied. */
typedef enum tb_format {
    TB_RGBA = 0, /* Android bitmaps, iOS, WebGL and OpenGL textures */
    TB_BGRA = 1  /* Windows, X11, Wayland, Cairo, GTK, Qt, Direct3D */
} tb_format;

/* Draws an area of the picture, or all of it for NULL. `pixels` is the buffer for the whole view
 * with `stride` bytes for each row; both are multiples of 4. */
void tb_view_paint(tb_view *view, void *pixels, size_t stride, const tb_rect *area, tb_format format);

void tb_view_resize(tb_view *view, uint32_t width, uint32_t height, float scale);
/* The next picture has to be drawn completely. */
void tb_view_invalidate(tb_view *view);
void tb_view_set_dark(tb_view *view, bool dark);
void tb_view_set_reduced_motion(tb_view *view, bool on);
void tb_view_set_safe_area(tb_view *view, float top, float right, float bottom, float left);

/* ---- the user ------------------------------------------------------------------------------- */

typedef enum tb_modifiers { TB_SHIFT = 1, TB_CONTROL = 2, TB_ALT = 4, TB_META = 8 } tb_modifiers;
typedef enum tb_phase { TB_MOVE = 0, TB_DOWN = 1, TB_UP = 2, TB_CANCEL = 3, TB_LEAVE = 4 } tb_phase;
typedef enum tb_pointer_kind { TB_MOUSE = 0, TB_TOUCH = 1, TB_PEN = 2 } tb_pointer_kind;
typedef enum tb_button {
    TB_BUTTON_LEFT = 0,
    TB_BUTTON_MIDDLE = 1,
    TB_BUTTON_RIGHT = 2,
    TB_BUTTON_BACK = 3,
    TB_BUTTON_FORWARD = 4
} tb_button;

/* All places are in CSS pixels: device pixels divided by the scale. */
typedef struct tb_pointer {
    int32_t phase; /* tb_phase */
    int32_t kind;  /* tb_pointer_kind */
    float x, y;
    int32_t button;     /* tb_button that goes down or up */
    int32_t id;         /* tells fingers apart */
    float pressure;     /* between 0 and 1, or 0 if it is not known */
    uint32_t modifiers; /* tb_modifiers */
} tb_pointer;

/* These return whether the page has done something with it. */
bool tb_view_pointer(tb_view *view, const tb_pointer *event);
bool tb_view_wheel(tb_view *view, float x, float y, float dx, float dy, uint32_t modifiers);
/* `key` is what the key means, as in scripts: a character or a name such as "Enter". `code` is
 * where it is, such as "KeyA". The text that it makes follows with tb_view_text(). */
bool tb_view_key(tb_view *view, const char *key, const char *code, bool down, bool repeat, uint32_t modifiers);
void tb_view_text(tb_view *view, const char *text);
/* Text of an input method that is not finished. The selection is in bytes, or -1. */
void tb_view_compose(tb_view *view, const char *text, int32_t selection_start, int32_t selection_end);
/* Answers TB_EVENT_PASTE. */
void tb_view_paste(tb_view *view, const char *text);

typedef struct tb_file {
    const char *name;
    const char *type; /* such as "text/csv" */
    const uint8_t *data;
    size_t length;
    double modified; /* milliseconds since 1970 */
} tb_file;

/* Answers TB_EVENT_CHOOSE_FILES. */
void tb_view_choose_files(tb_view *view, const tb_file *files, size_t count);
/* The window has got or lost the keyboard. */
void tb_view_focus(tb_view *view, bool on);

/* ---- events --------------------------------------------------------------------------------- */

typedef enum tb_event_kind {
    TB_EVENT_TITLE = 0,        /* text */
    TB_EVENT_THEME_COLOR = 1,  /* text: the page wants this colour around it */
    TB_EVENT_CURSOR = 2,       /* text: a name as in CSS, such as "pointer" */
    TB_EVENT_CONSOLE = 3,      /* { level, text } */
    TB_EVENT_MESSAGE = 4,      /* what the page gave to host.postMessage() */
    TB_EVENT_NAVIGATE = 5,     /* { url, newWindow }: up to the program */
    TB_EVENT_STARTED = 6,      /* text: the address of the page that is shown now */
    TB_EVENT_LOADED = 7,       /* null */
    TB_EVENT_FAILED = 8,       /* { url, why } */
    TB_EVENT_ADDRESS = 9,      /* text: the address has changed without loading anything */
    TB_EVENT_COPY = 10,        /* text for the clipboard */
    TB_EVENT_PASTE = 11,       /* null: answer with tb_view_paste() */
    TB_EVENT_DOWNLOAD = 12,    /* { name, type, bytes } */
    TB_EVENT_CHOOSE_FILES = 13, /* { multiple, accept }: answer with tb_view_choose_files() */
    TB_EVENT_TEXT_INPUT = 14,  /* { caret: [x, y, width, height], type, multiline }, or null if no text can be entered */
    TB_EVENT_FULLSCREEN = 15,  /* bool */
    TB_EVENT_ALERT = 16,       /* text */
    TB_EVENT_PRINT = 17,       /* null */
    TB_EVENT_CLOSE = 18        /* null */
} tb_event_kind;

typedef struct tb_event {
    tb_event_kind kind;
    const char *name; /* such as "title" */
    const tb_value *value;
} tb_event;

/* Gets the next event, which stays valid until the next call. Returns false if there is none. */
bool tb_view_next_event(tb_view *view, tb_event *event);

/* ---- scripts -------------------------------------------------------------------------------- */

/* Runs a script and returns its result, or NULL if it has failed. `error` can be NULL. */
tb_value *tb_view_eval(tb_view *view, const char *source, size_t length, char **error);

/* The same, but if the result is a promise, the page goes on until that has an outcome or time is
 * up. For programs without a loop of their own. */
tb_value *tb_view_eval_wait(tb_view *view, const char *source, size_t length, double milliseconds, char **error);

/* A function for scripts: host.name(...). `arguments` is a list and valid during the call. The
 * result, which can be NULL, is taken. If `error` is set, the script gets an exception. */
typedef tb_value *(*tb_function)(void *user, const tb_value *arguments, const char **error);
/* One that takes a while: scripts get a promise. The answer has to be given once, now or later,
 * on any thread. */
typedef void (*tb_async_function)(void *user, const tb_value *arguments, tb_answer *answer);

/* Functions stay for all pages of a view. `release` is called with `user` when the function is
 * no longer needed, and can be NULL. */
void tb_view_bind(tb_view *view, const char *name, tb_function function, void *user, void (*release)(void *user));
void tb_view_bind_async(
    tb_view *view, const char *name, tb_async_function function, void *user, void (*release)(void *user));

/* Both take the answer; the first also takes the value. */
void tb_answer_give(tb_answer *answer, tb_value *value);
void tb_answer_fail(tb_answer *answer, const char *why);

/* Sends a "message" event to the page's `host` object. */
void tb_view_post_message(tb_view *view, const tb_value *value);
void tb_view_collect_garbage(tb_view *view);

/* A handle to stop a script that runs for too long, from another thread. */
tb_interrupt *tb_view_interrupt(tb_view *view);
void tb_interrupt_stop(const tb_interrupt *handle);
void tb_interrupt_free(tb_interrupt *handle);

/* ---- windows -------------------------------------------------------------------------------- */

#ifdef _WIN32
/* A window that shows a view and takes care of everything that lies between: drawing, the mouse,
 * fingers, the keyboard, input methods, the clipboard and the pointer. It belongs to the thread that has
 * made it, and works together with any message loop there that calls TranslateMessage() and
 * DispatchMessage(). Nobody else needs to call tb_view_run(), tb_view_frame() or
 * tb_view_next_event() for its view. */
typedef struct tb_window tb_window;

/* Is called for each event of the page. The event is valid during the call, in which the view can be
 * used. Returns whether the window should do what is usual: change the title, the pointer and the
 * clipboard, fill the screen, ask for files, show an alert() and close itself. */
typedef bool (*tb_window_event)(void *user, tb_view *view, const tb_event *event);

/* `parent` is the window (HWND) that this one becomes a part of, at its top left until it is moved
 * with SetWindowPos(). Without one, it is a window of its own. The size in `config` is in CSS
 * pixels here, and `scale` is not used: it is what the user has set. */
tb_window *tb_window_new(void *parent, const tb_config *config, tb_window_event on_event, void *user);
/* Also closes it. */
void tb_window_free(tb_window *window);
/* The HWND, or NULL after it has been closed, by the user or together with its parent. */
void *tb_window_handle(const tb_window *window);
/* The view, which belongs to the window. */
tb_view *tb_window_view(const tb_window *window);
/* A message loop for programs without one. Returns when the window has been closed. */
void tb_window_run(tb_window *window);
#endif

#ifdef __cplusplus
}
#endif
#endif
