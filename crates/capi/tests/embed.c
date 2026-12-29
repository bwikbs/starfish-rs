/* Built and run by c.rs: every function of starfish.h once. */
#include "starfish.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHECK(ok)                                                  \
    do {                                                           \
        if (!(ok)) {                                               \
            fprintf(stderr, "embed.c:%d: %s\n", __LINE__, #ok);    \
            exit(1);                                               \
        }                                                          \
    } while (0)

/* Whether the result is `want`; frees it. */
static bool is(char *text, const char *want) {
    bool same = text && want ? strcmp(text, want) == 0 : !text && !want;
    if (!same) fprintf(stderr, "got: %s\n", text ? text : "NULL");
    starfish_string_free(text);
    return same;
}

int main(void) {
    enum { W = 120, H = 80 };
    static uint8_t pixels[W * H * 4];
    char *text;
    bool failed;

    starfish_view *view = starfish_view_new(W, H);
    CHECK(view);
    CHECK(is(starfish_view_url(view), "about:blank") && is(starfish_view_title(view), NULL));

    starfish_view_load_html(view,
                            "<title>\xed\x95\x9c</title><body style='margin:0;height:500px;background:#00f'>"
                            "<input id=i style='display:block;width:50px;height:20px'>"
                            "<div style='position:absolute;top:110px;right:0;width:9px;height:9px;background:#0f0'>",
                            "http://example.com/a/");
    CHECK(is(starfish_view_url(view), "http://example.com/a/"));
    CHECK(is(starfish_view_title(view), "\xed\x95\x9c"));
    CHECK(starfish_view_next_event(view, &text) == STARFISH_EVENT_LOADED);
    CHECK(is(text, "http://example.com/a/"));
    CHECK(starfish_view_next_event(view, NULL) == STARFISH_EVENT_TITLE);
    CHECK(starfish_view_next_event(view, &text) == STARFISH_EVENT_NONE && !text);

    CHECK(!starfish_view_pixels(view, pixels, sizeof pixels - 1));
    CHECK(starfish_view_pixels(view, pixels, sizeof pixels));
    const uint8_t *last = pixels + sizeof pixels - 4;
    CHECK(last[0] == 0 && last[1] == 0 && last[2] == 255 && last[3] == 255);

    starfish_view_mouse_move(view, 10, 10);
    starfish_view_mouse_button(view, true);
    starfish_view_mouse_button(view, false);
    starfish_view_type_text(view, "abc");
    starfish_view_key(view, STARFISH_KEY_BACKSPACE);
    starfish_view_modifiers(view, false, false, false);
    starfish_view_advance(view, 20);
    starfish_string_free(starfish_view_evaluate(view, "1", &failed));
    if (!failed) {
        CHECK(is(starfish_view_evaluate(view, "i.value", &failed), "\"ab\"") && !failed);
        CHECK(is(starfish_view_evaluate(view, "undefined", NULL), "undefined"));
        CHECK(is(starfish_view_evaluate(view, "throw 1", &failed), "1") && failed);
        starfish_string_free(starfish_view_evaluate(view, "console.log('hi')", NULL));
        CHECK(starfish_view_next_event(view, &text) == STARFISH_EVENT_CONSOLE && is(text, "hi"));
        starfish_view_set_touch_screen(view, true);
        starfish_string_free(starfish_view_evaluate(
            view, "saw = ''; for (const t of ['touchstart', 'touchend', 'click', 'auxclick']) addEventListener(t, (e) => saw += t + ' ')", NULL));
        starfish_view_touch(view, 1, STARFISH_TOUCH_DOWN, 5, 60);
        starfish_view_touch(view, 1, STARFISH_TOUCH_UP, 5, 60);
        starfish_view_other_button(view, 2, true);
        starfish_view_other_button(view, 2, false);
        CHECK(is(starfish_view_evaluate(view, "saw", NULL), "\"touchstart touchend click auxclick \""));
    } else {
        CHECK(is(starfish_view_evaluate(view, "1", &failed), "built without scripting") && failed);
    }
    starfish_view_wheel(view, 35); /* the green box, rows 110 to 118, comes to 75 */
    CHECK(starfish_view_pixels(view, pixels, sizeof pixels));
    CHECK(last[1] == 255 && last[2] == 0 && last[1 - 5 * W * 4] == 0);
    starfish_view_mouse_leave(view);
    starfish_view_resize(view, 10, 10);
    CHECK(starfish_view_pixels(view, pixels, 400));

    text = starfish_view_load_url(view, "/no/such/file.html");
    CHECK(text);
    starfish_string_free(text);
    CHECK(is(starfish_view_load_url(view, "data:text/html,<title>two</title>"), NULL));
    CHECK(is(starfish_view_reload(view), NULL) && is(starfish_view_title(view), "two"));
    CHECK(!starfish_view_go_by(view, 1) && starfish_view_go_by(view, -2));
    CHECK(is(starfish_view_url(view), "about:blank"));

    starfish_view_free(view);
    starfish_view_free(NULL);
    CHECK(!starfish_view_pixels(NULL, pixels, 400) && is(starfish_view_url(NULL), NULL));
    return 0;
}
