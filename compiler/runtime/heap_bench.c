#define _POSIX_C_SOURCE 200809L
#include "naviary.h"
#include <assert.h>
#include <sched.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static uint64_t now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * 1000000000 + (uint64_t)t.tv_nsec;
}

// A directory of three-field nodes with a 4 KiB live string each and mutable cross-links.
int main(int argc, char **argv) {
    if (argc == 3 && !strcmp(argv[1], "--grown-array")) {
        char *end;
        size_t count = strtoul(argv[2], &end, 10);
        if (*end || count < 1024 || count > 4194304 || (count & (count - 1))) return 2;
        na_init();
        NaFrame frame;
        NaValue array = na_array((NaValue[]){na_nil()}, 1);
        na_enter(&frame, &array, 1, NULL);
        na_collect(true);
        na_set_index(array, na_int(0), na_string("first", 5));
        na_gc_threshold(128 * 1024 * 1024);
        for (size_t i = 1; i < count; i++) {
            na_append(array, na_int((int64_t)i));
            if (!(i & 255)) na_safepoint();
        }
        // Growing the mature array has accumulated enough debt for one nursery cycle.
        na_gc_threshold(count * sizeof(NaValue));
        NaStats before = na_stats(), after;
        struct timespec cpu_before, cpu_after;
        uint64_t start = now();
        clock_gettime(CLOCK_THREAD_CPUTIME_ID, &cpu_before);
        do {
            na_safepoint();
            after = na_stats();
        } while (after.minor_cycles == before.minor_cycles &&
                 after.escalated_minor_cycles == before.escalated_minor_cycles);
        clock_gettime(CLOCK_THREAD_CPUTIME_ID, &cpu_after);
        uint64_t elapsed = now() - start;
        double cpu_us = (cpu_after.tv_sec - cpu_before.tv_sec) * 1e6 +
                        (cpu_after.tv_nsec - cpu_before.tv_nsec) / 1e3;
        na_collect(true);
        assert(na_stats().objects == 2 && !strcmp(na_string_cstr(na_index(array, na_int(0))), "first"));
        printf("slots=%zu wall_us=%.2f cpu_us=%.2f minor=%zu escalated=%zu\n", count,
               elapsed / 1e3, cpu_us, after.minor_cycles - before.minor_cycles,
               after.escalated_minor_cycles - before.escalated_minor_cycles);
        na_leave(&frame);
        na_shutdown();
        return 0;
    }
    size_t mib = argc > 1 ? (size_t)strtoul(argv[1], NULL, 10) : 100;
    if (mib < 1 || mib > 8192) { fputs("expected 1..8192 MiB\n", stderr); return 2; }
    const char *mode = argc > 2 ? argv[2] : "forced";
    bool forced = !strcmp(mode, "forced"), deferred = !strcmp(mode, "deferred");
    bool live = !strcmp(mode, "collect-live"), half = !strcmp(mode, "collect-half");
    if (!forced && !deferred && !live && !half && strcmp(mode, "scheduled")) {
        fputs("expected deferred, scheduled, forced, collect-live or collect-half\n", stderr); return 2;
    }
    const size_t count = mib * 256;
    na_init();
    NaValue roots[3] = {na_array(NULL, 0)};
    NaFrame frame;
    na_enter(&frame, roots, 3, NULL);
    char bytes[4096];
    memset(bytes, 'a', sizeof bytes);
    const uint64_t refs = 3;
    const NaType node = {"Node", 3, &refs};
    for (size_t i = 0; i < count; i++) {
        bytes[0] = (char)('a' + (i % 26));
        roots[1] = na_string(bytes, sizeof bytes);
        NaValue prior = i ? na_index(roots[0], na_int((int64_t)i - 1)) : na_nil();
        roots[2] = na_instance(NULL, 0, &node, (NaValue[]){roots[1], prior, na_nil()});
        na_append(roots[0], roots[2]);
        na_safepoint();
    }
    roots[1] = roots[2] = na_nil();
    na_collect(true);
    NaStats base = na_stats();
    assert(base.objects == count * 2 + 1 && base.bytes >= ((uint64_t)mib << 20));

    // Time one completed full collection without mutator work in the interval.
    if (live || half) {
        size_t step = half ? 2 : 1;
        size_t pool_before = na_string_pool_capacity();
        if (half) {
            for (size_t i = 0; i < count; i += 2) {
                NaValue bird = na_index(roots[0], na_int((int64_t)i));
                NaValue previous = i ? na_index(roots[0], na_int((int64_t)i - 2)) : na_nil();
                na_set_field(bird, 1, previous);
                na_set_index(roots[0], na_int((int64_t)i + 1), na_nil());
            }
        }
        uint64_t start = now();
        na_collect(true);
        uint64_t elapsed = now() - start;
        NaStats end = na_stats();
        assert(end.major_cycles == base.major_cycles + 1 && end.objects == (count / step) * 2 + 1);
        uint64_t sum = 0;
        NaValue previous = na_nil();
        for (size_t i = 0; i < count; i += step) {
            NaValue bird = na_index(roots[0], na_int((int64_t)i));
            assert(na_equal(na_field(bird, 1), previous));
            sum += (uint64_t)na_length(na_field(bird, 0)).as.i;
            previous = bird;
        }
        assert(sum == (count / step) * UINT64_C(4096));
        printf("mode=%s payload_MiB=%zu elapsed_ms=%.3f retained=%zu reclaimed_bytes=%zu "
               "pool_capacity_before=%zu pool_capacity_after=%zu checksum=%llu\n",
               mode, mib, elapsed / 1e6, count / step, base.bytes - end.bytes,
               pool_before, na_string_pool_capacity(), (unsigned long long)sum);
        na_leave(&frame);
        na_shutdown();
        return 0;
    }

    if (deferred) na_gc_threshold(SIZE_MAX / 4);
    const size_t operations = count * 4;
    uint64_t begin = now(), sum = 0;
    if (forced) na_request_major();
    for (size_t i = 0; i < operations; i++) {
        size_t which = (i * UINT64_C(8191)) % count, other = (i * 31 + i / count + 1) % count;
        NaValue a = na_index(roots[0], na_int((int64_t)which));
        NaValue b = na_index(roots[0], na_int((int64_t)other));
        na_set_field(a, 1, b);
        na_set_field(a, 2, na_int((int64_t)i));
        if (i % 64 == 0) roots[1] = na_result(true, b);
        sum += (uint64_t)na_length(na_field(b, 0)).as.i;
        na_safepoint();
    }
    uint64_t join_start = now();
    if (forced) {
        while (na_stats().major_cycles == base.major_cycles) {
            na_safepoint();
            sched_yield();
        }
    }
    uint64_t finish = now();
    NaStats timed = na_stats();
    if (deferred) assert(timed.minor_cycles == base.minor_cycles && timed.major_cycles == base.major_cycles);
    assert(sum == operations * UINT64_C(4096));
    roots[1] = na_nil();
    na_collect(true);
    NaStats end = na_stats();
    assert(end.objects == count * 2 + 1);
    // A full period of the prime stride covers the final write to every visited node.
    size_t period = count % 8191 == 0 ? count / 8191 : count;
    for (size_t i = operations - period; i < operations; i++) {
        size_t which = (i * UINT64_C(8191)) % count, other = (i * 31 + i / count + 1) % count;
        NaValue obj = na_index(roots[0], na_int((int64_t)which));
        assert(na_length(na_field(obj, 0)).as.i == 4096);
        assert(na_equal(na_field(obj, 1), na_index(roots[0], na_int((int64_t)other))));
        assert(na_equal(na_field(obj, 2), na_int((int64_t)i)));
    }
    printf("mode=%s payload_MiB=%zu live_bytes=%zu live_objects=%zu operations=%zu checksum=%llu\n"
           "minor=%zu major=%zu timed_minor=%zu timed_major=%zu max_pause_us=%.1f minor_us=%.1f "
           "mark_start_us=%.1f mark_end_us=%.1f heap_lock_wait_us=%.1f max_explicit_collect_ms=%.2f\n"
           "elapsed_ms=%.3f join_ms=%.3f\n",
           mode, mib, base.bytes, base.objects, operations, (unsigned long long)sum, end.minor_cycles,
           end.major_cycles, timed.minor_cycles - base.minor_cycles, timed.major_cycles - base.major_cycles,
           end.max_pause_ns / 1000., end.max_minor_ns / 1000., end.max_mark_start_ns / 1000.,
           end.max_mark_end_ns / 1000., end.max_heap_wait_ns / 1000., end.max_forced_collect_ns / 1e6,
           (finish - begin) / 1e6, (finish - join_start) / 1e6);
    roots[0] = na_nil();
    na_collect(true);
    assert(na_stats().bytes == 0 && na_stats().objects == 0);
    na_leave(&frame);
    na_shutdown();
    return 0;
}
