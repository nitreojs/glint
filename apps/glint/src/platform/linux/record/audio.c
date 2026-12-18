#include <pipewire/pipewire.h>
#include <pipewire/extensions/metadata.h>
#include <spa/param/audio/format-utils.h>
#include <spa/utils/json.h>
#include <stdio.h>

extern void glint_audio_device(void *, const char *, const char *);
extern void glint_audio_packet(void *, bool, uint64_t, const float *, size_t);

struct node {
    struct node *next;
    uint32_t id;
    bool sink;
    char *name, *label, *serial;
};

struct packet {
    struct packet *next;
    uint64_t start;
    bool system;
    size_t count;
    float samples[];
};

struct input {
    struct audio *audio;
    struct pw_stream *stream;
    struct spa_hook listener;
    uint32_t id, channels;
    uint64_t last, received;
};

// Non-RT stream callbacks and registry events all run under the thread loop lock.
struct audio {
    struct pw_thread_loop *loop;
    struct pw_context *context;
    struct pw_core *core;
    struct pw_registry *registry;
    struct pw_metadata *metadata;
    struct spa_hook core_hook, registry_hook, metadata_hook;
    int done;
    bool pinned, running;
    char sink[1024], source[1024];
    struct node *nodes;
    struct input system, mic;
    struct packet *head, *tail;
    size_t samples, packets;
    const char *error;
};

uint64_t glint_audio_now(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return SPA_TIMESPEC_TO_NSEC(&ts);
}

static void fail(struct audio *a, const char *error) {
    if (!a->error) a->error = error;
    pw_thread_loop_signal(a->loop, false);
}

static void done(void *data, uint32_t id, int seq) {
    struct audio *a = data;
    if (id == PW_ID_CORE) {
        a->done = seq;
        pw_thread_loop_signal(a->loop, false);
    }
}

static void core_error(void *data, uint32_t id, int seq, int res, const char *message) {
    fail(data, res == -EACCES || res == -EPERM ? "pipewire denied audio access" : "pipewire audio connection failed");
}

static int property(void *data, uint32_t subject, const char *key, const char *type, const char *value) {
    struct audio *a = data;
    if (a->pinned || subject != PW_ID_CORE) return 0;
    if (!key) {
        a->sink[0] = a->source[0] = 0;
        return 0;
    }
    char *name;
    if (!strcmp(key, "default.audio.sink")) name = a->sink;
    else if (!strcmp(key, "default.audio.source")) name = a->source;
    else return 0;
    name[0] = 0;
    if (!value) return 0;
    struct spa_json json[2];
    spa_json_init(json, value, strlen(value));
    if (spa_json_enter_object(json, json + 1) <= 0) return 0;
    char field[128];
    while (spa_json_get_string(json + 1, field, sizeof(field)) > 0) {
        if (!strcmp(field, "name")) {
            if (spa_json_get_string(json + 1, name, sizeof(a->source)) <= 0) name[0] = 0;
            break;
        }
        const char *ignored;
        if (spa_json_next(json + 1, &ignored) <= 0) break;
    }
    return 0;
}

static const struct pw_metadata_events metadata_events = { PW_VERSION_METADATA_EVENTS, .property = property };

static void global(void *data, uint32_t id, uint32_t permissions, const char *type,
                   uint32_t version, const struct spa_dict *props) {
    struct audio *a = data;
    if (a->pinned || !props || !(permissions & PW_PERM_R)) return;
    if (!strcmp(type, PW_TYPE_INTERFACE_Metadata) && !a->metadata) {
        const char *name = spa_dict_lookup(props, PW_KEY_METADATA_NAME);
        if (name && !strcmp(name, "default")) {
            a->metadata = pw_registry_bind(a->registry, id, type, PW_VERSION_METADATA, 0);
            if (a->metadata) pw_metadata_add_listener(a->metadata, &a->metadata_hook, &metadata_events, a);
        }
        return;
    }
    if (strcmp(type, PW_TYPE_INTERFACE_Node)) return;
    const char *kind = spa_dict_lookup(props, PW_KEY_MEDIA_CLASS);
    const char *name = spa_dict_lookup(props, PW_KEY_NODE_NAME);
    const char *serial = spa_dict_lookup(props, PW_KEY_OBJECT_SERIAL);
    if (!kind || !name || !*name || !serial || !*serial) return;
    bool sink = !strcmp(kind, "Audio/Sink");
    if (!sink && strcmp(kind, "Audio/Source") && strcmp(kind, "Audio/Source/Virtual")) return;
    const char *label = spa_dict_lookup(props, PW_KEY_NODE_DESCRIPTION);
    if (!label || !*label) label = spa_dict_lookup(props, PW_KEY_NODE_NICK);
    struct node *n = calloc(1, sizeof(*n));
    if (!n) return fail(a, "out of memory listing audio devices");
    *n = (struct node){ a->nodes, id, sink, strdup(name), strdup(label && *label ? label : name), strdup(serial) };
    a->nodes = n;
    if (!n->name || !n->label || !n->serial) fail(a, "out of memory listing audio devices");
}

static void remove_node(void *data, uint32_t id) {
    struct audio *a = data;
    if (a->system.stream && a->system.id == id) fail(a, "system sound device disconnected");
    if (a->mic.stream && a->mic.id == id) fail(a, "microphone disconnected");
    for (struct node **p = &a->nodes; *p; p = &(*p)->next) {
        struct node *n = *p;
        if (n->id != id) continue;
        *p = n->next;
        free(n->name);
        free(n->label);
        free(n->serial);
        free(n);
        break;
    }
}

static void state(void *data, enum pw_stream_state old, enum pw_stream_state next, const char *error) {
    struct input *in = data;
    if (next == PW_STREAM_STATE_ERROR || next == PW_STREAM_STATE_UNCONNECTED)
        fail(in->audio, in->channels == 2 ? "system sound stream lost" : "microphone stream lost");
}

static void enqueue(struct input *in, struct pw_buffer *buffer, struct pw_time t, uint64_t cycle) {
    struct audio *a = in->audio;
    struct spa_buffer *b = buffer->buffer;
    if (b->n_datas != 1 || !b->datas[0].chunk) return fail(a, "invalid pipewire audio buffer");
    struct spa_data *d = b->datas;
    struct spa_chunk *c = d->chunk;
    if (!c->size) return;
    size_t stride = sizeof(float) * in->channels;
    if (!d->data || c->offset > d->maxsize || c->size > d->maxsize - c->offset ||
        c->size % stride || (c->stride && c->stride != (int32_t)stride) || (c->flags & SPA_CHUNK_FLAG_CORRUPTED))
        return fail(a, "invalid pipewire audio samples");
    size_t count = c->size / sizeof(float);
    if (a->samples + count > 48000 * 3 * 3 || a->packets >= 4096)
        return fail(a, "audio capture queue overflow");

    // Graph time is CLOCK_MONOTONIC, not the (possibly much later) drain time.
    // Graph delay uses graph ticks; converter backlog and this buffer use 48 kHz.
    double delay = (double)t.delay * t.rate.num / t.rate.denom + (t.buffered + count / in->channels) / 48000.0;
    if (delay < -3 || delay > 3) return fail(a, "invalid pipewire audio latency");
    uint64_t start = cycle - (int64_t)(delay * SPA_NSEC_PER_SEC);
    uint64_t now = glint_audio_now();
    if (start > now + SPA_NSEC_PER_SEC || start + 4 * SPA_NSEC_PER_SEC < now)
        return fail(a, "invalid pipewire audio clock");
    if (start <= in->last) return;
    struct packet *p = malloc(sizeof(*p) + c->size);
    if (!p) return fail(a, "out of memory capturing audio");
    *p = (struct packet){ NULL, start, in->channels == 2, count };
    if (c->flags & SPA_CHUNK_FLAG_EMPTY) memset(p->samples, 0, c->size);
    else memcpy(p->samples, (char *)d->data + c->offset, c->size);
    if (a->tail) a->tail->next = p;
    else a->head = p;
    a->tail = p;
    a->samples += count;
    a->packets++;
    if (!in->received) pw_thread_loop_signal(a->loop, false);
    in->received = now;
    in->last = p->start;
}

static void process(void *data) {
    struct input *in = data;
    struct pw_buffer *buffer = pw_stream_dequeue_buffer(in->stream);
    bool first = true;
    while (buffer) {
        struct pw_time t = {0};
        if (!in->audio->error && (pw_stream_get_time_n(in->stream, &t, sizeof(t)) < 0 || !t.rate.denom || t.now <= 0))
            fail(in->audio, "pipewire audio clock unavailable");
        struct pw_buffer *next = pw_stream_dequeue_buffer(in->stream);
        uint64_t cycle = 0;
#if PW_CHECK_VERSION(1, 0, 5)
        if (pw_check_library_version(1, 0, 5)) cycle = buffer->time;
#endif
        // The graph clock dates only the current cycle. Never assign it to
        // a backlog, which could include samples captured during a pause.
        if (!cycle && first && !next) cycle = t.now;
        if (!in->audio->error && cycle) enqueue(in, buffer, t, cycle);
        pw_stream_queue_buffer(in->stream, buffer);
        buffer = next;
        first = false;
    }
}

static const struct pw_stream_events stream_events = { PW_VERSION_STREAM_EVENTS, .state_changed = state, .process = process };
static const struct pw_registry_events registry_events = { PW_VERSION_REGISTRY_EVENTS, .global = global, .global_remove = remove_node };
static const struct pw_core_events core_events = { PW_VERSION_CORE_EVENTS, .done = done, .error = core_error };

static void start(struct audio *a, struct input *in, const char *name, bool system) {
    struct node *target = NULL;
    for (struct node *n = a->nodes; n; n = n->next) {
        if (system != n->sink || strcmp(n->name, name)) continue;
        if (target) return fail(a, "ambiguous pipewire audio device name");
        target = n;
    }
    if (!target) return fail(a, system ? "default audio output unavailable" : "selected microphone unavailable");
    in->audio = a;
    in->channels = system ? 2 : 1;
    in->id = target->id;
    struct pw_properties *props = pw_properties_new(PW_KEY_MEDIA_TYPE, "Audio", PW_KEY_MEDIA_CATEGORY, "Capture",
        PW_KEY_TARGET_OBJECT, target->serial, PW_KEY_STREAM_CAPTURE_SINK, system ? "true" : "false",
        "node.dont-fallback", "true", "node.dont-move", "true", NULL);
    if (!props) return fail(a, "couldn't configure audio capture");
    in->stream = pw_stream_new(a->core, system ? "system sound" : "microphone", props);
    if (!in->stream) return fail(a, "couldn't create audio stream");
    pw_stream_add_listener(in->stream, &in->listener, &stream_events, in);
    uint8_t bytes[512];
    struct spa_pod_builder builder = SPA_POD_BUILDER_INIT(bytes, sizeof(bytes));
    struct spa_audio_info_raw fmt = { .format = SPA_AUDIO_FORMAT_F32, .rate = 48000, .channels = in->channels,
        .position = { system ? SPA_AUDIO_CHANNEL_FL : SPA_AUDIO_CHANNEL_MONO, SPA_AUDIO_CHANNEL_FR } };
    const struct spa_pod *param = spa_format_audio_raw_build(&builder, SPA_PARAM_EnumFormat, &fmt);
    if (pw_stream_connect(in->stream, PW_DIRECTION_INPUT, PW_ID_ANY,
        PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS | PW_STREAM_FLAG_DONT_RECONNECT, &param, 1) < 0)
        fail(a, "couldn't connect audio stream");
}

const char *glint_audio_status(struct audio *a) {
    if (!a) return NULL;
    pw_thread_loop_lock(a->loop);
    const char *error = a->error;
    pw_thread_loop_unlock(a->loop);
    return error;
}

const char *glint_audio_drain(struct audio *a, void *packets) {
    if (!a) return NULL;
    pw_thread_loop_lock(a->loop);
    uint64_t now = glint_audio_now();
    if (a->system.received && now > a->system.received + 2 * SPA_NSEC_PER_SEC) fail(a, "system sound stopped");
    if (a->mic.received && now > a->mic.received + 2 * SPA_NSEC_PER_SEC) fail(a, "microphone stopped");
    struct packet *p = a->head;
    // Keep loss sticky, but deliver the last valid batch before reporting it.
    const char *error = p ? NULL : a->error;
    a->head = a->tail = NULL;
    a->samples = a->packets = 0;
    pw_thread_loop_unlock(a->loop);
    while (p) {
        struct packet *next = p->next;
        if (packets) glint_audio_packet(packets, p->system, p->start, p->samples, p->count);
        free(p);
        p = next;
    }
    return error;
}

void glint_audio_close(struct audio *a) {
    if (!a) return;
    if (a->running) pw_thread_loop_stop(a->loop);
    if (a->system.stream) pw_stream_destroy(a->system.stream);
    if (a->mic.stream) pw_stream_destroy(a->mic.stream);
    if (a->metadata) pw_proxy_destroy((struct pw_proxy *)a->metadata);
    if (a->registry) pw_proxy_destroy((struct pw_proxy *)a->registry);
    if (a->core) pw_core_disconnect(a->core);
    if (a->context) pw_context_destroy(a->context);
    while (a->nodes) remove_node(a, a->nodes->id);
    if (a->loop) {
        a->error = "closed";
        glint_audio_drain(a, NULL);
        pw_thread_loop_destroy(a->loop);
    }
    free(a);
}

struct audio *glint_audio_open(bool system, const char *mic, void *list, char *error) {
    pw_init(NULL, NULL);
    struct audio *a = calloc(1, sizeof(*a));
    if (!a) goto failed;
    a->loop = pw_thread_loop_new("glint-audio", NULL);
    if (!a->loop) goto failed;
    a->context = pw_context_new(pw_thread_loop_get_loop(a->loop), NULL, 0);
    if (!a->context) goto failed;
    a->core = pw_context_connect(a->context, NULL, 0);
    if (!a->core) goto failed;
    pw_core_add_listener(a->core, &a->core_hook, &core_events, a);
    a->registry = pw_core_get_registry(a->core, PW_VERSION_REGISTRY, 0);
    if (!a->registry) goto failed;
    pw_registry_add_listener(a->registry, &a->registry_hook, &registry_events, a);
    if (pw_thread_loop_start(a->loop) < 0) goto failed;
    a->running = true;
    pw_thread_loop_lock(a->loop);
    struct timespec deadline;
    pw_thread_loop_get_time(a->loop, &deadline, 4 * SPA_NSEC_PER_SEC);
    // The metadata binding issued during registry enumeration needs a second round trip.
    for (int i = 0; i < 2 && !a->error; i++) {
        int seq = pw_core_sync(a->core, PW_ID_CORE, 0);
        if (seq < 0) fail(a, "couldn't query pipewire audio devices");
        while (!a->error && a->done != seq)
            if (pw_thread_loop_timed_wait_full(a->loop, &deadline) < 0) fail(a, "pipewire audio query timed out");
    }
    a->pinned = true;
    if (!a->error && list) {
        for (struct node *n = a->nodes; n; n = n->next)
            if (!n->sink) glint_audio_device(list, n->name, n->label);
    }
    if (!a->error && system) start(a, &a->system, a->sink, true);
    if (!a->error && mic) start(a, &a->mic, *mic ? mic : a->source, false);
    while (!a->error && ((system && !a->system.received) || (mic && !a->mic.received))) {
        if (pw_thread_loop_timed_wait_full(a->loop, &deadline) < 0)
            fail(a, system && !a->system.received ? "no system sound; check pipewire access" : "no microphone samples; check pipewire access");
    }
    const char *reason = a->error;
    pw_thread_loop_unlock(a->loop);
    if (!reason) return a;
failed:
    snprintf(error, 256, "%s", a && a->error ? a->error : "couldn't connect to pipewire audio");
    glint_audio_close(a);
    return NULL;
}
