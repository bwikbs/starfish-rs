/* The starfish web engine for C (docs/EMBEDDING.md).
 *
 * A view is one browser tab without a window. It belongs to the thread that
 * made it: every call on it must come from that thread. It does nothing on its
 * own; time passes for the page only in starfish_view_advance().
 *
 * Text is UTF-8 and ends with a zero byte. A `char *` result belongs to the
 * caller, who gives it back to starfish_string_free(). NULL for a view is
 * allowed everywhere and does nothing.
 */
#ifndef STARFISH_H
#define STARFISH_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct starfish_view starfish_view;

typedef enum {
  STARFISH_TOUCH_DOWN = 0,
  STARFISH_TOUCH_MOVE = 1,
  STARFISH_TOUCH_UP = 2,
  /* The platform took the finger for itself. */
  STARFISH_TOUCH_CANCEL = 3,
} starfish_touch;

typedef enum {
    STARFISH_KEY_TAB,
    STARFISH_KEY_ENTER,
    STARFISH_KEY_BACKSPACE,
    STARFISH_KEY_DELETE,
    STARFISH_KEY_SPACE,
    STARFISH_KEY_LEFT,
    STARFISH_KEY_RIGHT,
    STARFISH_KEY_UP,
    STARFISH_KEY_DOWN,
    STARFISH_KEY_PAGE_UP,
    STARFISH_KEY_PAGE_DOWN,
    STARFISH_KEY_HOME,
    STARFISH_KEY_END,
    STARFISH_KEY_F5,
    STARFISH_KEY_ESCAPE
} starfish_key;

typedef enum {
    STARFISH_EVENT_NONE,         /* nothing happened since */
    STARFISH_EVENT_LOADED,       /* a document was loaded: its URL */
    STARFISH_EVENT_URL_CHANGED,  /* inside the document: the new URL */
    STARFISH_EVENT_TITLE,        /* the new window title */
    STARFISH_EVENT_LOAD_FAILED,  /* the URL, a line break, why */
    STARFISH_EVENT_CONSOLE,      /* a line a script logged */
    STARFISH_EVENT_SCRIPT_ERROR, /* what an uncaught exception says */
    STARFISH_EVENT_OTHER
} starfish_event;

/* A view of width x height pixels showing an empty page. */
starfish_view *starfish_view_new(uint32_t width, uint32_t height);
void starfish_view_free(starfish_view *view);

/* Load a URL or the path of a file. Returns NULL, or why it failed; the page
 * shown stays then. */
char *starfish_view_load_url(starfish_view *view, const char *url);
/* Show a document; relative URLs in it resolve against base (may be NULL). */
void starfish_view_load_html(starfish_view *view, const char *html, const char *base);
char *starfish_view_reload(starfish_view *view);
/* Go delta entries through the history (-1: back); false: no such entry. */
bool starfish_view_go_by(starfish_view *view, int32_t delta);
char *starfish_view_url(const starfish_view *view);
/* NULL for a document without a title. */
char *starfish_view_title(const starfish_view *view);

/* Let time pass: timers, animation frames and animations run. Returns at once. */
void starfish_view_advance(starfish_view *view, uint32_t milliseconds);
/* Take the oldest event not taken yet; *text (may be NULL) gets its text. */
starfish_event starfish_view_next_event(starfish_view *view, char **text);

void starfish_view_resize(starfish_view *view, uint32_t width, uint32_t height);
/* Positions are pixels from the top left corner of the view. */
void starfish_view_mouse_move(starfish_view *view, float x, float y);
void starfish_view_mouse_leave(starfish_view *view);
void starfish_view_mouse_button(starfish_view *view, bool down);
/* Another button: 2 is the right one, 1 the middle one. */
void starfish_view_other_button(starfish_view *view, uint8_t button, bool down);
/* Whether there is a touch screen, for the documents loaded from now on. */
void starfish_view_set_touch_screen(starfish_view *view, bool touch_screen);
/* A finger; id tells them apart while they are down. */
void starfish_view_touch(starfish_view *view, uint32_t id, starfish_touch phase, float x, float y);
void starfish_view_wheel(starfish_view *view, float dy);
/* Hold or let go of these keys for the input that follows. */
void starfish_view_modifiers(starfish_view *view, bool alt, bool ctrl, bool shift);
void starfish_view_key(starfish_view *view, starfish_key key);
void starfish_view_type_text(starfish_view *view, const char *text);

/* Evaluate code in the page. Returns the value as JSON, "undefined" for what
 * JSON has no form for. When it threw, *failed (may be NULL) is set and the
 * result says what. In a build without scripting: failed. */
char *starfish_view_evaluate(starfish_view *view, const char *code, bool *failed);

/* Write what the view shows to pixels: rows from the top without gaps, four
 * bytes (red, green, blue, alpha) per pixel, width * height * 4 bytes in all.
 * false, and nothing is written, when size is not that. */
bool starfish_view_pixels(const starfish_view *view, uint8_t *pixels, size_t size);

void starfish_string_free(char *text);

#ifdef __cplusplus
}
#endif

#endif
