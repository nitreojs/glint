#import <AppKit/AppKit.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>

#define GLINT_HOTKEY_COUNT 5

typedef enum : uint32_t {
    GlintScreenshot, GlintRecord, GlintMonitor, GlintAllScreens, GlintPause,
    GlintRecordWindow, GlintSettings, GlintFolder, GlintLog, GlintRecent, GlintMenu, GlintReload, GlintQuit, GlintSeparator, GlintGallery, GlintTrim, GlintCancelUpload,
} GlintAction;

typedef enum : uint32_t { GlintIdle, GlintSelecting, GlintStarting, GlintRecording, GlintSaving, GlintEditing, GlintCountdown } GlintState;

typedef struct {
    uint32_t key;
    uint32_t modifiers;
    const char *label;
} GlintHotkey;

typedef struct {
    GlintAction action;
    const char *label;
    bool enabled;
} GlintMenuItem;

typedef struct {
    const char *label;
    const char *target;
    bool link;
} GlintRecentItem;

typedef struct {
    uint32_t fps;
    uint32_t countdown;
    uint32_t quality;
    bool cursor;
    bool audio;
    bool mic;
    bool hevc;
    bool frame;
    bool clicks;
    uint8_t keys;
    uint8_t keyPosition;
} GlintRecordingOptions;

typedef struct { const char *id; const char *name; } GlintAudioApp;
typedef void (*GlintAudioSource)(void *, bool, const char *, const char *);

typedef void (*GlintActionHandler)(void *, GlintAction, const char *);
typedef struct { bool cursor, drawFirst, crosshair, magnifier, live; uint8_t elements; } GlintShotOptions;
typedef struct { void *panel; CGRect region; GlintShotOptions options; } GlintShotRegion;
typedef void (*GlintShotHandler)(void *, void *, const GlintShotRegion *, const char *);
typedef struct { const char *id; const char *app; const char *title; } GlintRecordedWindow;
typedef void (*GlintRecordingHandler)(void *, uint32_t, uint32_t, const char *, const GlintRecordedWindow *);

void glint_mac_run(GlintActionHandler handler, void *context);
void glint_mac_set_hotkeys(const GlintHotkey *keys);
void glint_mac_set_icon(const uint8_t *rgba, bool recording);
void glint_mac_set_state(GlintState state);
void glint_mac_set_menu(const GlintMenuItem *items, size_t count);
void glint_mac_set_recent(const GlintRecentItem *items, size_t count);
void glint_mac_finish_quit(void);
void glint_mac_uploads_finished(void);
void glint_mac_message(const char *title, const char *message);
void glint_mac_status(const char *message);
void glint_mac_shot(GlintAction action, GlintShotOptions options, GlintShotHandler handler, void *context);
void glint_mac_record(bool window, const char *path, GlintRecordingOptions options, const char *mic,
    const GlintAudioApp *apps, size_t count, GlintRecordingHandler handler, void *context);
void glint_mac_audio_sources(GlintAudioSource read, void *context);
void glint_mac_stop_recording(void);
void glint_mac_pause_recording(bool pause);
void glint_mac_cancel_recording_start(void);
void glint_mac_cancel_shot(void);
typedef void (*GlintImageDataHandler)(void *, const uint8_t *, size_t);
bool glint_mac_encode_image(void *image, bool jpg, uint32_t quality, GlintImageDataHandler handler, void *context);
bool glint_mac_copy_image(void *image);
void glint_mac_preview_image(void *image);
void glint_mac_close_preview(void);
typedef struct { double x, y, w, h; } GlintPinLocation;
typedef void (*GlintPinHandler)(void *, uint32_t);
void glint_mac_pin_image(void *image, GlintPinLocation frame, GlintPinHandler handler);
bool glint_mac_animations(void);
void glint_mac_activate(uint32_t pid);

typedef struct { int32_t x, y, w, h; } GlintEditorArea;
typedef struct { int32_t x, y; } GlintEditorPixel;
typedef struct { float r, g, b, a; } GlintToolbarColor;

typedef struct {
    GlintEditorArea region;
    GlintPinLocation desktop;
    GlintEditorPixel pointer;
    GlintShotOptions options;
} GlintEditorGeometry;

typedef void (*GlintReadTarget)(void *, bool, GlintEditorArea);
bool glint_mac_editor_geometry(const GlintShotRegion *shot, uint32_t width, uint32_t height,
    GlintEditorGeometry *out, GlintReadTarget read, void *context);

typedef struct {
    uint32_t kind, value;
    GlintEditorPixel point;
    uint32_t mods;
    int32_t delta;
} GlintEditorInput;

typedef struct {
    bool redraw, close, text;
    uint32_t cursor, tickMillis;
    bool guide, left, top;
    GlintEditorPixel aim;
    GlintEditorArea clear, dirty;
} GlintEditorUpdate;

typedef void (*GlintReadControl)(void *, GlintEditorArea, const char *, bool);
typedef struct {
    GlintEditorUpdate (*send)(void *, GlintEditorInput);
    bool (*paint)(void *, void *, GlintEditorArea);
    void (*controls)(void *, GlintReadControl, void *);
    void (*closed)(void *);
} GlintEditorCallbacks;

bool glint_mac_open_editor(CGImageRef image, const GlintShotRegion *shot, GlintEditorCallbacks callbacks, void *context);

void *glint_editor_snap_new(const GlintEditorArea *windows, size_t windowCount, const GlintEditorArea *screens, size_t screenCount);
void glint_editor_snap_free(void *targets);
GlintEditorPixel glint_editor_snap_point(GlintEditorPixel point, const void *targets, float scale, bool enabled);
GlintEditorArea glint_loupe_layout(GlintEditorPixel at, GlintEditorArea screen, bool left, bool top, int32_t *cells);
NSPoint glint_mac_aid_corner(NSRect selection, NSPoint cursor, bool left, bool top);
void glint_mac_draw_selection_aids(NSView *view, NSImage *source, GlintShotOptions options,
    NSPoint at, NSRect clear, bool left, bool top);

typedef void (*GlintVideoFrameHandler)(void *, uint32_t, uint32_t, const uint8_t *, size_t);
void *glint_mac_video_reader(const char *path, uint32_t width, uint32_t height);
bool glint_mac_video_frame(void *reader, uint64_t timeMillis, bool exact, GlintVideoFrameHandler handler, void *context);
void glint_mac_release_video_reader(void *reader);
bool glint_mac_copy_gallery_file(const char *path, bool image);
bool glint_mac_copy_gallery_link(const char *link);
bool glint_mac_trash_gallery_file(const char *path);

typedef struct { const char *key; const char *value; } GlintHTTPHeader;
typedef struct {
    const char *method;
    const char *url;
    const GlintHTTPHeader *headers;
    size_t headerCount;
    const char *body;
    const char *proxyHost;
    uint16_t proxyPort;
    bool direct;
} GlintHTTP;
typedef bool (*GlintHTTPProgress)(void *, uint64_t);
typedef void (*GlintHTTPDone)(void *, uint32_t, const char *, const char *, const uint8_t *, size_t, const char *);
void glint_mac_http(const GlintHTTP *options, GlintHTTPProgress progress, GlintHTTPDone done, void *context);

typedef void (*GlintPickedFile)(void *, const char *);
void glint_mac_pick_files(const char *extension, GlintPickedFile picked, void *context);

bool glint_mac_drag_file(void *view, const char *path, double width, double height);
typedef void (*GlintStartupResult)(void *, const char *);
void glint_mac_autostart(bool enabled, GlintStartupResult result, void *context);
void glint_mac_pick_folder(const char *current, GlintPickedFile picked, void *context);

CGImageRef glint_cg_finished_image(const uint32_t *pixels, size_t width, size_t height, bool opaque) CF_RETURNS_RETAINED;
