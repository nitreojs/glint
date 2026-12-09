#import <AppKit/AppKit.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>

#define GLINT_HOTKEY_COUNT 4

typedef enum : uint32_t {
    GlintScreenshot, GlintRecord, GlintMonitor, GlintAllScreens,
    GlintRecordWindow, GlintSettings, GlintFolder, GlintLog, GlintRecent, GlintMenu, GlintReload,
} GlintAction;

typedef enum : uint32_t { GlintIdle, GlintSelecting, GlintStarting, GlintRecording, GlintSaving } GlintState;

typedef struct {
    uint32_t key;
    uint32_t modifiers;
    const char *label;
} GlintHotkey;

typedef struct {
    const char *label;
    const char *path;
} GlintRecentItem;

typedef struct {
    uint32_t fps;
    bool cursor;
    bool audio;
    bool mic;
    bool hevc;
} GlintRecordingOptions;

typedef void (*GlintActionHandler)(void *, GlintAction, const char *);
typedef void (*GlintShotHandler)(void *, void *, const char *);
typedef void (*GlintRecordingHandler)(void *, uint32_t, uint32_t, const char *);

void glint_mac_run(GlintActionHandler handler, void *context);
void glint_mac_set_hotkeys(const GlintHotkey *keys);
void glint_mac_set_icon(const uint8_t *rgba, bool recording);
void glint_mac_set_state(GlintState state);
void glint_mac_set_recent(const GlintRecentItem *items, size_t count);
void glint_mac_message(const char *title, const char *message);
void glint_mac_status(const char *message);
void glint_mac_shot(GlintAction action, bool cursor, GlintShotHandler handler, void *context);
void glint_mac_record(bool window, const char *path, GlintRecordingOptions options, GlintRecordingHandler handler, void *context);
void glint_mac_stop_recording(void);
typedef void (*GlintImageDataHandler)(void *, const uint8_t *, size_t);
bool glint_mac_encode_image(void *image, bool jpg, uint32_t quality, GlintImageDataHandler handler, void *context);
bool glint_mac_copy_image(void *image);
void glint_mac_preview_image(void *image);
void glint_mac_close_preview(void);
bool glint_mac_animations(void);
void glint_mac_activate(uint32_t pid);
