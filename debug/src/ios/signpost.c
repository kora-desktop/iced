// Intervals and events in the system trace on iOS, in the Points of Interest track that
// Instruments' App Launch and Time Profiler templates show. The signpost macros need
// literal names and formats, so they live in C.
#include <os/signpost.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>

static os_log_t iced_log;
static pthread_once_t iced_once = PTHREAD_ONCE_INIT;

static void iced_log_create(void) {
    iced_log = os_log_create("rs.iced", OS_LOG_CATEGORY_POINTS_OF_INTEREST);
}

static os_log_t iced_signpost_log(void) {
    pthread_once(&iced_once, iced_log_create);
    return iced_log;
}

// Lets the caller skip building a name while no trace records the app.
bool iced_signpost_enabled(void) {
    return os_signpost_enabled(iced_signpost_log());
}

uint64_t iced_signpost_begin(const char *name) {
    os_log_t log = iced_signpost_log();
    if (!os_signpost_enabled(log)) {
        return 0;
    }
    os_signpost_id_t id = os_signpost_id_generate(log);
    os_signpost_interval_begin(log, id, "iced", "%{public}s", name);
    return id;
}

void iced_signpost_end(uint64_t id) {
    if (id == 0) {
        return;
    }
    os_signpost_interval_end(iced_signpost_log(), id, "iced");
}

void iced_signpost_event(const char *name) {
    os_log_t log = iced_signpost_log();
    if (!os_signpost_enabled(log)) {
        return;
    }
    os_signpost_event_emit(log, OS_SIGNPOST_ID_EXCLUSIVE, "iced", "%{public}s", name);
}
