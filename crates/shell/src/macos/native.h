#import <AppKit/AppKit.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>

#define GLINT_HOTKEY_COUNT 5

typedef enum : uint32_t {
    GlintScreenshot, GlintRecord, GlintMonitor, GlintAllScreens, GlintPause,
    GlintRecordWindow, GlintSettings, GlintFolder, GlintLog, GlintRecent, GlintMenu, GlintReload, GlintQuit, GlintSeparator, GlintGallery,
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
    const char *path;
} GlintRecentItem;

typedef struct {
    uint32_t fps;
    uint32_t countdown;
    uint32_t quality;
    bool cursor;
    bool audio;
    bool mic;
    bool hevc;
} GlintRecordingOptions;

typedef void (*GlintActionHandler)(void *, GlintAction, const char *);
typedef struct { bool cursor, drawFirst, crosshair, magnifier; } GlintShotOptions;
typedef struct { void *panel; CGRect region; GlintShotOptions options; } GlintShotRegion;
typedef void (*GlintShotHandler)(void *, void *, const GlintShotRegion *, const char *);
typedef void (*GlintRecordingHandler)(void *, uint32_t, uint32_t, const char *);

void glint_mac_run(GlintActionHandler handler, void *context);
void glint_mac_set_hotkeys(const GlintHotkey *keys);
void glint_mac_set_icon(const uint8_t *rgba, bool recording);
void glint_mac_set_state(GlintState state);
void glint_mac_set_menu(const GlintMenuItem *items, size_t count);
void glint_mac_set_recent(const GlintRecentItem *items, size_t count);
void glint_mac_message(const char *title, const char *message);
void glint_mac_status(const char *message);
void glint_mac_shot(GlintAction action, GlintShotOptions options, GlintShotHandler handler, void *context);
void glint_mac_record(bool window, const char *path, GlintRecordingOptions options, GlintRecordingHandler handler, void *context);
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

typedef struct {
    uint32_t index;
    const char *label;
    const char *sizeLabel;
    uint8_t digit;
    uint8_t letter;
    float size;
    float presets[3];
    float min;
    float max;
    float step;
} GlintEditorTool;

typedef struct { int32_t x, y, w, h; } GlintEditorArea;
uint32_t glint_selection_edges(GlintEditorArea selection, int32_t x, int32_t y, int32_t radius);
typedef struct { int32_t x, y; } GlintEditorPixel;
NSPoint glint_mac_aid_corner(NSRect selection, NSPoint cursor, bool left, bool top);
void glint_mac_draw_selection_aids(NSView *view, NSImage *source, GlintShotOptions options,
    NSPoint at, NSRect clear, bool left, bool top);
GlintEditorArea glint_loupe_layout(GlintEditorPixel at, GlintEditorArea screen, bool left, bool top, int32_t *cells);
void *glint_editor_snap_new(const GlintEditorArea *windows, size_t windowCount, const GlintEditorArea *screens, size_t screenCount);
void glint_editor_snap_free(void *targets);
void *glint_mac_snap_targets(NSRect frame, NSSize pixels);
GlintEditorPixel glint_editor_snap_point(GlintEditorPixel point, const void *targets, float scale, bool enabled);
GlintEditorArea glint_selection_drag(GlintEditorArea selection, GlintEditorArea bounds, GlintEditorPixel start,
    GlintEditorPixel point, uint32_t drag, const void *targets, float scale, bool enabled);
typedef void (*GlintEditorEffect)(uint32_t *, size_t, size_t, GlintEditorArea, bool, uint32_t);
typedef void (*GlintEditorBrush)(uint32_t *, size_t, size_t, GlintEditorArea, const float (*)[2], size_t, bool, float);
float glint_brush_radius(bool blur, float strength);
void *glint_editor_history_new(void);
void glint_editor_history_free(void *history);
uint32_t glint_editor_history_flags(const void *history);
void glint_editor_history_record(void *history, void *previous);
void *glint_editor_history_travel(void *history, void *current, bool back);
typedef void (*GlintEditorHandler)(void *, uint32_t, void *, const GlintPinLocation *, const char *);

typedef struct { uint32_t id; GlintEditorArea rect; } GlintToolbarCell;
typedef struct { float r, g, b, a; } GlintToolbarColor;

typedef struct { GlintEditorArea rect, square, strip, swatch, hex; } GlintPaletteLayout;
typedef struct { float hue, sat, val; } GlintHsv;

GlintPaletteLayout glint_palette_layout(GlintEditorArea anchor, GlintEditorArea bar, GlintEditorArea screen, bool below);
GlintHsv glint_palette_hsv(uint32_t rgb);
uint32_t glint_palette_rgb(GlintHsv hsv);
void glint_palette_gradient(void *context, GlintEditorArea rect, float hue, bool strip);

int32_t glint_mac_selection_width(const GlintShotRegion *selection);
bool glint_mac_draw_first(const GlintShotRegion *selection);
GlintEditorArea glint_toolbar_placement(GlintEditorArea selection, const GlintEditorArea *screens, size_t count,
    int32_t width, int32_t height, bool selected, int32_t mouseX, int32_t mouseY);
GlintEditorArea glint_editor_strip_layout(size_t count, bool clipboard, GlintEditorArea bar,
    GlintEditorArea screen, bool below, GlintEditorArea *cells, size_t *shown);
void glint_toolbar_icon(void *context, uint32_t id, bool enabled, uint32_t rgb);

typedef struct {
    const GlintEditorTool *tools;
    size_t count;
    const uint8_t *palette;
    const char *const *recentShots;
    size_t recentCount;
    const GlintToolbarCell *cells;
    size_t cellCount;
    const int32_t (*dividers)[2];
    size_t dividerCount;
    int32_t toolbarSize[2];
    float highlightAlpha;
    float (*arrowHead)(float, float);
    GlintEditorEffect effect;
    GlintEditorBrush brush;
} GlintEditorOptions;

void glint_mac_edit_image(void *image, const GlintShotRegion *selection, const GlintEditorOptions *options,
    GlintEditorHandler handler, void *context);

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
typedef void (*GlintHTTPProgress)(void *, uint64_t);
typedef void (*GlintHTTPDone)(void *, uint32_t, const char *, const char *, const uint8_t *, size_t, const char *);
void glint_mac_http(const GlintHTTP *options, GlintHTTPProgress progress, GlintHTTPDone done, void *context);

typedef void (*GlintPickedFile)(void *, const char *);
void glint_mac_pick_files(const char *extension, GlintPickedFile picked, void *context);

bool glint_mac_drag_file(void *view, const char *path, double width, double height);
typedef void (*GlintStartupResult)(void *, const char *);
void glint_mac_autostart(bool enabled, GlintStartupResult result, void *context);
void glint_mac_pick_folder(const char *current, GlintPickedFile picked, void *context);
