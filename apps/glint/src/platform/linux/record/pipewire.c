#include <pipewire/pipewire.h>
#include <spa/param/video/format-utils.h>
#include <unistd.h>

struct plane {
    const uint8_t *data;
    uint32_t capacity, offset, size;
    int32_t stride;
    uint32_t width, height, fps;
    bool rgb;
    int64_t pts;
};

struct capture {
    struct pw_main_loop *loop;
    struct pw_context *context;
    struct pw_core *core;
    struct pw_registry *registry;
    struct pw_stream *stream;
    struct spa_hook core_hook, registry_hook, stream_hook;
    uint32_t node;
    char *serial;
    struct pw_buffer *held;
    struct spa_rectangle size;
    uint32_t fps;
    bool formatted, rgb, ready;
    int refresh_seq;
    const char *error;
};

static void state_changed(void *data, enum pw_stream_state old,
                          enum pw_stream_state state, const char *error) {
    struct capture *c = data;
    if (state == PW_STREAM_STATE_ERROR || state == PW_STREAM_STATE_UNCONNECTED)
        c->error = "pipewire video stream disconnected";
}

static void format_changed(void *data, uint32_t id, const struct spa_pod *param) {
    struct capture *c = data;
    if (id != SPA_PARAM_Format) return;
    c->formatted = false;
    if (!param) return;
    struct spa_video_info_raw info = {0};
    if (spa_format_video_raw_parse(param, &info) < 0 || !info.size.width || !info.size.height ||
        info.interlace_mode != SPA_VIDEO_INTERLACE_MODE_PROGRESSIVE ||
        (info.flags & SPA_VIDEO_FLAG_MODIFIER) ||
        (info.format != SPA_VIDEO_FORMAT_BGRA && info.format != SPA_VIDEO_FORMAT_BGRx &&
         info.format != SPA_VIDEO_FORMAT_RGBA && info.format != SPA_VIDEO_FORMAT_RGBx)) {
        c->error = "unsupported pipewire video format";
        return;
    }
    c->size = info.size;
    c->rgb = info.format == SPA_VIDEO_FORMAT_RGBA || info.format == SPA_VIDEO_FORMAT_RGBx;
    struct spa_fraction rate = info.framerate.num ? info.framerate : info.max_framerate;
    c->fps = rate.denom ? ((uint64_t)rate.num + rate.denom / 2) / rate.denom : 0;
    c->formatted = true;

    uint8_t storage[256];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(storage, sizeof(storage));
    const struct spa_pod *params[2];
    params[0] = spa_pod_builder_add_object(&b,
        SPA_TYPE_OBJECT_ParamBuffers, SPA_PARAM_Buffers,
        SPA_PARAM_BUFFERS_blocks, SPA_POD_Int(1),
        SPA_PARAM_BUFFERS_dataType, SPA_POD_CHOICE_FLAGS_Int(1 << SPA_DATA_MemFd | 1 << SPA_DATA_MemPtr));
    params[1] = spa_pod_builder_add_object(&b,
        SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta,
        SPA_PARAM_META_type, SPA_POD_Id(SPA_META_Header),
        SPA_PARAM_META_size, SPA_POD_Int(sizeof(struct spa_meta_header)));
    if (!params[0] || !params[1] || pw_stream_update_params(c->stream, params, 2) < 0)
        c->error = "cannot negotiate mapped pipewire buffers";
}

static void process(void *data) {
    ((struct capture *)data)->ready = true;
}

static const struct pw_stream_events stream_events = {
    .version = PW_VERSION_STREAM_EVENTS,
    .state_changed = state_changed, .param_changed = format_changed, .process = process,
};

static void stop(struct capture *c) {
    if (!c->stream) return;
    spa_hook_remove(&c->stream_hook);
    pw_stream_destroy(c->stream);
    c->stream = NULL;
    c->ready = c->formatted = false;
}

static const char *start(struct capture *c) {
    c->stream = pw_stream_new(c->core, "glint", pw_properties_new(
        PW_KEY_MEDIA_TYPE, "Video", PW_KEY_MEDIA_CATEGORY, "Capture",
        PW_KEY_MEDIA_ROLE, "Screen", PW_KEY_TARGET_OBJECT, c->serial,
        "node.dont-fallback", "true", NULL));
    if (!c->stream) return c->error = "cannot create pipewire stream";
    pw_stream_add_listener(c->stream, &c->stream_hook, &stream_events, c);
    uint8_t storage[512];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(storage, sizeof(storage));
    const struct spa_pod *format = spa_pod_builder_add_object(&b,
        SPA_TYPE_OBJECT_Format, SPA_PARAM_EnumFormat,
        SPA_FORMAT_mediaType, SPA_POD_Id(SPA_MEDIA_TYPE_video),
        SPA_FORMAT_mediaSubtype, SPA_POD_Id(SPA_MEDIA_SUBTYPE_raw),
        SPA_FORMAT_VIDEO_format, SPA_POD_CHOICE_ENUM_Id(5, SPA_VIDEO_FORMAT_BGRx,
            SPA_VIDEO_FORMAT_BGRx, SPA_VIDEO_FORMAT_BGRA, SPA_VIDEO_FORMAT_RGBx, SPA_VIDEO_FORMAT_RGBA),
        SPA_FORMAT_VIDEO_size, SPA_POD_CHOICE_RANGE_Rectangle(
            &SPA_RECTANGLE(1920,1080), &SPA_RECTANGLE(1,1), &SPA_RECTANGLE(32768,32768)));
    if (pw_stream_connect(c->stream, PW_DIRECTION_INPUT, PW_ID_ANY,
            PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS | PW_STREAM_FLAG_DONT_RECONNECT,
            &format, 1) < 0)
        c->error = "cannot connect to the selected pipewire node";
    return c->error;
}

const char *glint_pw_refresh(struct capture *c) {
    if (c->error || !c->serial) return c->error;
    // Even without capture timestamps, no old input buffers can cross this
    // barrier. Wait asynchronously so cancellation and the caller's timeout work.
    stop(c);
    c->refresh_seq = pw_core_sync(c->core, PW_ID_CORE, 0);
    if (c->refresh_seq < 0) c->error = "cannot synchronize pipewire video refresh";
    return c->error;
}

static void done(void *data, uint32_t id, int seq) {
    struct capture *c = data;
    if (id != PW_ID_CORE || seq != c->refresh_seq || c->error || c->stream || !c->serial) return;
    c->refresh_seq = -1;
    start(c);
}

static void global(void *data, uint32_t id, uint32_t permissions, const char *type,
                   uint32_t version, const struct spa_dict *props) {
    struct capture *c = data;
    if (id != c->node || c->serial || c->error) return;
    const char *serial = props ? spa_dict_lookup(props, PW_KEY_OBJECT_SERIAL) : NULL;
    if (strcmp(type, PW_TYPE_INTERFACE_Node) || !serial || !(c->serial = strdup(serial))) {
        c->error = "invalid pipewire video node";
        return;
    }
    start(c);
}

static void removed(void *data, uint32_t id) {
    struct capture *c = data;
    if (id == c->node) c->error = "selected pipewire node disappeared";
}

static void core_error(void *data, uint32_t id, int seq, int res, const char *message) {
    struct capture *c = data;
    if (id == PW_ID_CORE || res == -EPIPE) c->error = "pipewire remote disconnected";
}

static const struct pw_core_events core_events = {
    .version = PW_VERSION_CORE_EVENTS, .error = core_error, .done = done,
};
static const struct pw_registry_events registry_events = {
    .version = PW_VERSION_REGISTRY_EVENTS, .global = global, .global_remove = removed,
};

void glint_pw_close(struct capture *c) {
    stop(c);
    if (c->registry) pw_proxy_destroy((struct pw_proxy *)c->registry);
    if (c->core) pw_core_disconnect(c->core);
    if (c->context) pw_context_destroy(c->context);
    if (c->loop) pw_main_loop_destroy(c->loop);
    free(c->serial);
    free(c);
    pw_deinit();
}

struct capture *glint_pw_open(int fd, uint32_t node) {
    struct capture *c = calloc(1, sizeof(*c));
    if (!c) { close(fd); return NULL; }
    pw_init(NULL, NULL);
    c->node = node;
    c->loop = pw_main_loop_new(NULL);
    if (c->loop) c->context = pw_context_new(pw_main_loop_get_loop(c->loop), NULL, 0);
    if (c->context) c->core = pw_context_connect_fd(c->context, fd, NULL, 0);
    else close(fd);
    if (c->core) {
        pw_core_add_listener(c->core, &c->core_hook, &core_events, c);
        c->registry = pw_core_get_registry(c->core, PW_VERSION_REGISTRY, 0);
    }
    if (!c->registry) { glint_pw_close(c); return NULL; }
    pw_registry_add_listener(c->registry, &c->registry_hook, &registry_events, c);
    return c;
}

void glint_pw_release(struct capture *c) {
    if (pw_stream_queue_buffer(c->stream, c->held) < 0)
        c->error = "cannot return pipewire buffer";
    c->held = NULL;
}

const char *glint_pw_poll(struct capture *c, int ms, struct plane *out) {
    if (c->error) return c->error;
    struct pw_loop *loop = pw_main_loop_get_loop(c->loop);
    pw_loop_enter(loop);
    int result = pw_loop_iterate(loop, ms);
    pw_loop_leave(loop);
    if (result < 0 && result != -EINTR) c->error = "pipewire event loop failed";
    if (c->error || !c->ready) return c->error;
    c->ready = false;
    struct pw_buffer *next;
    int64_t pts = SPA_TIME_INVALID;
    while ((next = pw_stream_dequeue_buffer(c->stream))) {
        // A delayed old buffer must not displace the only fresh frame on an idle screen.
        struct spa_meta_header *header = spa_buffer_find_meta_data(next->buffer, SPA_META_Header, sizeof(*header));
        int64_t next_pts = header ? header->pts : SPA_TIME_INVALID;
        if ((pts > 0 && next_pts < pts) ||
            (header && (header->flags & (SPA_META_HEADER_FLAG_CORRUPTED | SPA_META_HEADER_FLAG_GAP)))) {
            if (pw_stream_queue_buffer(c->stream, next) < 0)
                return c->error = "cannot return pipewire buffer";
            continue;
        }
        pts = next_pts;
        if (c->held) glint_pw_release(c);
        c->held = next;
    }
    if (!c->held) return NULL;
    struct spa_buffer *buffer = c->held->buffer;
    struct spa_meta_region *crop = spa_buffer_find_meta_data(buffer, SPA_META_VideoCrop, sizeof(*crop));
    struct spa_meta_videotransform *transform = spa_buffer_find_meta_data(buffer, SPA_META_VideoTransform, sizeof(*transform));
    struct spa_data *d = buffer->datas;
    if (!c->formatted || buffer->n_datas != 1 || !d || !d->chunk || !d->data ||
        (d->type != SPA_DATA_MemFd && d->type != SPA_DATA_MemPtr) ||
        (transform && transform->transform != SPA_META_TRANSFORMATION_None) ||
        (crop && spa_meta_region_is_valid(crop) && (crop->region.position.x || crop->region.position.y ||
            crop->region.size.width != c->size.width || crop->region.size.height != c->size.height))) {
        c->error = "unsupported pipewire video layout";
    } else if (d->chunk->size && !(d->chunk->flags & (SPA_CHUNK_FLAG_CORRUPTED | SPA_CHUNK_FLAG_EMPTY))) {
        *out = (struct plane){d->data, d->maxsize, d->chunk->offset, d->chunk->size,
            d->chunk->stride, c->size.width, c->size.height, c->fps, c->rgb, pts};
        return NULL;
    }
    glint_pw_release(c);
    return c->error;
}
