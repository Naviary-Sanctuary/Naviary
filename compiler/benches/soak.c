// Cooperative request handlers share a retained graph and replace live string payloads.
#define _POSIX_C_SOURCE 200809L
#include "../runtime/naviary.h"
#include <assert.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#ifdef _WIN32
#include <windows.h>
#include <psapi.h>
#else
#include <unistd.h>
#ifdef __APPLE__
#include <mach/mach.h>
#endif
#endif

static struct {
    size_t nodes;
    uint64_t starts, ends, requests, checksum, slowest, next_sample, next_report, rss_first, rss_last, rss_peak;
    uint64_t buckets[65536];
} load;

static uint64_t monotonic_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}

static uint64_t resident_bytes(void) {
#ifdef _WIN32
    PROCESS_MEMORY_COUNTERS info;
    if (!K32GetProcessMemoryInfo(GetCurrentProcess(),&info,sizeof info)) abort();
    return info.WorkingSetSize;
#elif defined(__APPLE__)
    mach_task_basic_info_data_t info;
    mach_msg_type_number_t count = MACH_TASK_BASIC_INFO_COUNT;
    if (task_info(mach_task_self(), MACH_TASK_BASIC_INFO, (task_info_t)&info, &count) != KERN_SUCCESS) abort();
    return info.resident_size;
#else
    FILE *f = fopen("/proc/self/statm", "r");
    unsigned long resident;
    if (!f || fscanf(f, "%*u%lu", &resident) != 1) abort();
    fclose(f);
    return resident * (uint64_t)sysconf(_SC_PAGESIZE);
#endif
}

static NaValue serve(NaValue self, const NaValue *args) {
    (void)args;
    NaValue roots[] = {na_field(self, 0), na_nil(), na_nil()};
    NaFrame frame;
    na_enter(&frame, roots, 3, NULL);
    uint32_t state = (uint32_t)na_field(self, 1).as.i + 1;
    char payload[4096];
    memset(payload, 'p', sizeof payload);
    uint64_t start;
    while ((start = monotonic_ns()) < load.ends) {
        uint64_t sum = 0;
        for (unsigned i = 0; i < 64; i++) {
            state = state * UINT32_C(1664525) + UINT32_C(1013904223);
            roots[1] = na_index(roots[0], na_int(state % load.nodes));
            roots[2] = na_field(roots[1], 1);
            sum += (uint64_t)na_length(na_field(roots[2], 0)).as.i;
            if (i == 0) {
                payload[0] = (char)('A' + state % 26);
                na_set_field(roots[1], 0, na_string(payload, sizeof payload));
            }
            na_set_field(roots[1], 1, na_index(roots[0], na_int((state >> 8) % load.nodes)));
            na_safepoint();
        }
        uint64_t end = monotonic_ns(), elapsed = end - start;
        size_t us = (elapsed + 999) / 1000;
        load.buckets[us < 65535 ? us : 65535]++;
        if (load.slowest < elapsed) load.slowest = elapsed;
        assert(sum == 64 * 4096);
        load.checksum += sum;
        load.requests++;
        if (end >= load.next_sample) {
            load.rss_last = resident_bytes();
            if (load.rss_last > load.rss_peak) load.rss_peak = load.rss_last;
            load.next_sample = end + UINT64_C(1000000000);
            if (end >= load.next_report) {
                NaStats sample = na_stats();
                fprintf(stderr, "elapsed_s=%.0f requests=%" PRIu64 " rss_MiB=%.1f managed_MiB=%.1f max_gc_pause_us=%.1f\n",
                        (end - load.starts) / 1e9, load.requests, load.rss_last / 1048576.,
                        sample.bytes / 1048576., sample.max_pause_ns / 1e3);
                load.next_report += UINT64_C(60000000000);
            }
        }
    }
    na_leave(&frame);
    return na_nil();
}

int main(int argc, char **argv) {
    if (argc == 3 && !strcmp(argv[1], "--clock-baseline")) {
        char *end;
        unsigned long seconds = strtoul(argv[2], &end, 10);
        if (*end || !seconds || seconds > 86400) return 2;
        struct timespec cpu;
        if (clock_gettime(CLOCK_THREAD_CPUTIME_ID, &cpu)) return 1;
        uint64_t previous_cpu = (uint64_t)cpu.tv_sec * 1000000000 + cpu.tv_nsec;
        uint64_t previous_wall = monotonic_ns(), deadline = previous_wall + seconds * UINT64_C(1000000000);
        uint64_t samples = 0, late = 0, worst = 0, cpu_at_worst = 0;
        while (previous_wall < deadline) {
            if (clock_gettime(CLOCK_THREAD_CPUTIME_ID, &cpu)) return 1;
            uint64_t current_cpu = (uint64_t)cpu.tv_sec * 1000000000 + cpu.tv_nsec;
            uint64_t current_wall = monotonic_ns();
            uint64_t elapsed = current_wall - previous_wall;
            if (elapsed > UINT64_C(500000)) late++;
            if (elapsed > worst) {
                worst = elapsed;
                cpu_at_worst = current_cpu - previous_cpu;
            }
            previous_cpu = current_cpu;
            previous_wall = current_wall;
            samples++;
        }
        printf("seconds=%lu clock_samples=%" PRIu64 " above_500us=%" PRIu64
               " max_wall_us=%.1f cpu_at_max_us=%.1f\n", seconds, samples, late, worst/1e3, cpu_at_worst/1e3);
        return 0;
    }
    unsigned seconds = argc > 1 ? (unsigned)strtoul(argv[1], NULL, 10) : 300;
    unsigned mib = argc > 2 ? (unsigned)strtoul(argv[2], NULL, 10) : 100;
    unsigned actors = argc > 3 ? (unsigned)strtoul(argv[3], NULL, 10) : 16;
    if (!seconds || seconds > 86400 || !mib || mib > 8192 || !actors || actors > 1024) return 2;
    load.nodes = (size_t)mib * 256;
    na_init();
    NaFrame frame;
    NaValue roots[] = {na_array(NULL, 0), na_nil(), na_array(NULL, 0)};
    na_enter(&frame, roots, 3, NULL);
    const uint64_t mask = 3;
    const NaType node = {"Reading", 2, &mask};
    char text[4096];
    memset(text, 'x', sizeof text);
    for (size_t i = 0; i < load.nodes; i++) {
        roots[1] = na_instance(NULL, 0, &node, (NaValue[]){na_string(text, sizeof text), roots[1]});
        na_append(roots[0], roots[1]);
        na_safepoint();
    }
    na_set_field(na_index(roots[0], na_int(0)), 1, roots[1]);
    roots[1] = na_nil();
    na_collect(true);
    const NaMethod callback = serve;
    for (unsigned i = 0; i < actors; i++) {
        roots[1] = na_closure(&callback, (NaValue[]){roots[0],na_int(i)}, 2);
        na_append(roots[2], na_spawn(roots[1]));
    }
    load.rss_first = load.rss_last = load.rss_peak = resident_bytes();
    NaStats initial = na_stats();
    uint64_t start = load.starts = monotonic_ns();
    load.ends = start + (uint64_t)seconds * 1000000000;
    load.next_sample = start + 1000000000;
    load.next_report = start + UINT64_C(60000000000);
    for (unsigned i = 0; i < actors; i++) na_await(na_index(roots[2], na_int(i)));
    uint64_t elapsed = monotonic_ns() - start;
    assert(load.requests && load.checksum == load.requests * 64 * 4096);
    uint64_t seen = 0, rank = load.requests - load.requests / 100;
    unsigned p99 = 0;
    while ((seen += load.buckets[p99]) < rank) p99++;
    NaStats stats = na_stats();
    printf("seconds=%.2f payload_MiB=%u tasks=%u requests=%" PRIu64 " requests_per_sec=%.1f "
           "p99_us_upper=%" PRIu64 " max_request_us=%.1f max_gc_pause_us=%.1f minor_us=%.1f "
           "mark_start_us=%.1f mark_end_us=%.1f heap_lock_wait_us=%.1f max_gc_cpu_us=%.1f "
           "cpu_at_worst_pause_us=%.1f mutator_gc_pct=%.2f minor=%zu major=%zu escalated_minor=%zu "
           "rss_start_MiB=%.1f rss_last_MiB=%.1f rss_sample_peak_MiB=%.1f checksum=%" PRIu64 "\n",
           elapsed/1e9, mib, actors, load.requests, load.requests/(elapsed/1e9),
           p99 == 65535 ? (load.slowest + 999) / 1000 : (uint64_t)p99,
           load.slowest/1e3, stats.max_pause_ns/1e3, stats.max_minor_ns/1e3,
           stats.max_mark_start_ns/1e3, stats.max_mark_end_ns/1e3, stats.max_heap_wait_ns/1e3,
           stats.max_pause_cpu_ns/1e3, stats.cpu_at_worst_pause_ns/1e3,
           100. * (stats.mutator_gc_ns - initial.mutator_gc_ns) / elapsed,
           stats.minor_cycles - initial.minor_cycles, stats.major_cycles - initial.major_cycles,
           stats.escalated_minor_cycles - initial.escalated_minor_cycles,
           load.rss_first/1048576., load.rss_last/1048576., load.rss_peak/1048576., load.checksum);
    na_leave(&frame);
    na_collect(true);
    assert(na_stats().objects == 0 && na_stats().bytes == 0);
    na_shutdown();
}
