//go:build ignore

// Only the monotonic clock and collector instrumentation cross this bridge.
#define _POSIX_C_SOURCE 200809L
#include "../../runtime/naviary.h"
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

int64_t bench_clock(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}
void bench_collect(void) { na_collect(true); }
void bench_defer(void) { na_gc_threshold(SIZE_MAX / 4); }
void bench_request_major(void) { na_request_major(); }
int64_t bench_gc_stat(int32_t metric) {
    NaStats stats = na_stats();
    switch (metric) {
    case 0: return (int64_t)stats.minor_cycles;
    case 1: return (int64_t)stats.major_cycles;
    case 2: return (int64_t)stats.mutator_gc_ns;
    case 3: return (int64_t)stats.max_pause_ns;
    case 4: return (int64_t)stats.max_mark_start_ns;
    case 5: return (int64_t)stats.max_mark_end_ns;
    default:
        fprintf(stderr, "unknown benchmark GC metric %d\n", (int)metric);
        exit(EXIT_FAILURE);
    }
}
int64_t bench_managed_bytes(void) { return (int64_t)na_stats().bytes; }
