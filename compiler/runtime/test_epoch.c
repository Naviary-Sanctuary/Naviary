// Include the private state to reach the 64-bit boundary in a finite test.
#include "naviary.c"
#include <assert.h>
#if defined(__x86_64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
#include <mach/mach.h>
#include <sys/sysctl.h>
#endif

static size_t pending_runs, waiters, waiter_checksum;
static NaValue waited;
static bool private_waiters;
static NaValue *host_slot;

static NaValue pending_task(NaValue self, const NaValue *args) {
    (void)args;
    size_t id = ++pending_runs;
    if (id <= waiters) {
        NaValue local = na_object(NULL, 0, 1);
        na_set_field(local, 0, na_int((int64_t)id));
        NaLocalFrame private_frame;
        NaFrame public_frame;
        bool public = !private_waiters && id % 2;
        NaFrame *frame = public ? &public_frame : &private_frame.frame;
        if (public && id == 1) host_slot = &local;
        if (public) na_enter(frame, &local, 1, NULL);
        else na_enter_local(&private_frame, &local, 1, NULL);
        NaValue result = na_await(waited);
        assert(result.tag == NA_INT && result.as.i == 17);
        if (private_waiters && tasks.frame_root_count == 256) {
            assert(tasks.handles && !tasks.parked_roots && !tasks.parked_capacity);
        }
        NaValue field = na_field(local, 0);
        assert(field.tag == NA_INT && field.as.i == (int64_t)id);
        waiter_checksum += (size_t)field.as.i;
        na_leave(frame);
    }
    return na_field(self, 0);
}

int main(int argc, char **argv) {
    bool large_nursery = argc == 2 && !strcmp(argv[1], "large-nursery-tasks");
    bool nursery = large_nursery || (argc == 2 && !strcmp(argv[1], "nursery-tasks"));
    if (argc == 2 && (nursery || !strcmp(argv[1], "pending-tasks") || !strcmp(argv[1], "mixed-tasks"))) {
        waiters = strcmp(argv[1], "pending-tasks") ? 8 : 0;
        size_t count = 32768;
        if (nursery) count = large_nursery ? 65536 : 8192;
        size_t early_completions = nursery ? 1 : 0;
        NaValue completed = na_nil(), moved = na_nil();
        static const NaMethod entry = pending_task;
        na_init();
        na_gc_threshold(SIZE_MAX / 8);
        NaValue root = na_nil(), last = na_nil(), value = na_int(17);
        NaFrame frame;
        na_enter(&frame, &root, 1, NULL);
        root = na_closure(&entry, &value, 1);
        for (size_t i = 0; i < count; i++) {
            if (waiters && i == waiters + early_completions) enqueue_task(&tasks.main);
            last = na_spawn(root);
            if (nursery && i == waiters) completed = last;
        }
        root = completed; // All queued handles and the shared thunk belong to the scheduler.
        if (nursery) {
            na_collect(true);
            NaValue capture = na_int(100);
            moved = na_spawn(na_closure(&entry, &capture, 1)); // Early completion moves this young handle into the dense vector.
        }
        if (waiters) {
            waited = last;
            transfer_task(false); // Resume main after the first eight tasks suspend on last.
            size_t frames = 0, locals = 0;
            for (TaskFiber *w = last.as.p->task->waiters; w; w = w->next_waiter) {
                assert(w->stack && w->frames && w->frames->count == 1);
                assert(w->frames->slots[0].tag == NA_REF);
                frames++;
                if (w->locals) locals++;
            }
            assert(tasks.count == count && pending_runs == waiters + early_completions);
            assert(frames == waiters && locals == waiters / 2);
        }
        if (nursery) {
            assert(!completed.as.p->task && na_await(completed).as.i == 17);
            size_t automatic = 0, escalated = 0;
            uint64_t elapsed = 0, cpu = 0;
            for (int pass = 0; pass < 2; pass++) {
                NaValue fresh[2] = {moved, na_nil()}; // These C locals are deliberately absent from every GC frame.
                for (int j = pass == 0 ? 1 : 0; j < 2; j++) {
                    NaValue capture = na_int(100 + 2 * pass + j);
                    fresh[j] = na_spawn(na_closure(&entry, &capture, 1));
                }
                (void)na_object(NULL, 0, 0);
                NaStats before = na_stats();
                if (pass == 0) {
                    na_collect(false);
                    assert(na_stats().minor_cycles == before.minor_cycles + 1);
                } else {
                    na_gc_threshold(gc.debt); // Trigger automatic collection without a large allocation interval.
                    uint64_t wall_start = clock_ns(CLOCK_MONOTONIC);
                    uint64_t cpu_start = clock_ns(CLOCK_THREAD_CPUTIME_ID);
                    na_safepoint();
                    cpu = clock_ns(CLOCK_THREAD_CPUTIME_ID) - cpu_start;
                    elapsed = clock_ns(CLOCK_MONOTONIC) - wall_start;
                    NaStats progress = na_stats();
                    automatic = progress.minor_cycles - before.minor_cycles;
                    escalated = progress.escalated_minor_cycles - before.escalated_minor_cycles;
                    assert(automatic + escalated == 1);
                    na_gc_threshold(SIZE_MAX / 8);
                    if (escalated) na_collect(false); // Wait for the deadline-triggered major before checking the heap.
                }
                NaStats after = na_stats();
                assert(after.objects + 1 == before.objects && after.collected == before.collected + 1);
                for (int j = 0; j < 2; j++) {
                    NaValue capture = na_field(na_field(fresh[j], 0), 0);
                    assert(capture.tag == NA_INT && capture.as.i == 100 + 2 * pass + j);
                }
                last = fresh[1];
            }
            root = last;
            NaValue result = na_await(root);
            assert(result.tag == NA_INT && result.as.i == 103);
            assert(!tasks.count && pending_runs == count + 4 && waiter_checksum == 36);
            na_leave(&frame);
            na_collect(true);
            NaStats final = na_stats();
            assert(!final.objects && !final.bytes);
            printf("mature_queue=%zu completed_before=1 suspended_waiters=%zu fresh_handles=4 explicit_minor=1"
                   " automatic_minor=%zu escalated_minor=%zu automatic_wall_ns=%" PRIu64 " automatic_cpu_ns=%" PRIu64
                   " ran=%zu waiter_checksum=%zu final_objects=%zu final_bytes=%zu\n",
                   count, waiters, automatic, escalated, elapsed, cpu, pending_runs, waiter_checksum, final.objects, final.bytes);
            na_shutdown();
            return 0;
        }
        (void)na_object(NULL, 0, 0); // Keep one unreachable object for the final root scan.
        NaStats before = na_stats();
        assert(before.objects == count + waiters + 2 && before.major_cycles == 0 && before.minor_cycles == 0);

        uint64_t wall = clock_ns(CLOCK_MONOTONIC), cpu = clock_ns(CLOCK_THREAD_CPUTIME_ID);
        na_request_major();
        uint64_t request_cpu = clock_ns(CLOCK_THREAD_CPUTIME_ID) - cpu;
        uint64_t request_wall = clock_ns(CLOCK_MONOTONIC) - wall;
        pthread_mutex_lock(&gc.lock);
        while (gc.phase == MARK && !gc.handshake) pthread_cond_wait(&gc.changed, &gc.lock);
        assert(gc.phase == MARK && gc.handshake && gc.unmarked_at_start == 1 && pending_runs == waiters);
        pthread_mutex_unlock(&gc.lock);

        wall = clock_ns(CLOCK_MONOTONIC);
        cpu = clock_ns(CLOCK_THREAD_CPUTIME_ID);
        na_safepoint();
        uint64_t finish_cpu = clock_ns(CLOCK_THREAD_CPUTIME_ID) - cpu;
        uint64_t finish_wall = clock_ns(CLOCK_MONOTONIC) - wall;
        pthread_mutex_lock(&gc.lock);
        assert(gc.phase != MARK);
        while (gc.phase != IDLE) pthread_cond_wait(&gc.changed, &gc.lock);
        pthread_mutex_unlock(&gc.lock);
        NaStats after = na_stats();
        assert(after.major_cycles == 1 && after.minor_cycles == 0 && after.objects == count + waiters + 1);
        assert(after.collected == before.collected + 1 && pending_runs == waiters);
        root = last;
        NaValue result = na_await(root);
        assert(result.tag == NA_INT && result.as.i == 17 && pending_runs == count);
        if (waiters) {
            enqueue_task(&tasks.main); // Main was woken first. Let the eight resumed waiters finish.
            transfer_task(false);
            assert(!tasks.count && waiter_checksum == waiters * (waiters + 1) / 2);
        }
        na_leave(&frame);
        na_collect(true);
        NaStats final = na_stats();
        assert(final.objects == 0 && final.bytes == 0);
        printf("pending_tasks=%zu request_wall_ns=%" PRIu64 " request_cpu_ns=%" PRIu64
               " finish_wall_ns=%" PRIu64 " finish_cpu_ns=%" PRIu64
               " first_major=%zu reclaimed=%zu ran=%zu final_objects=%zu final_bytes=%zu\n",
               count, request_wall, request_cpu, finish_wall, finish_cpu, after.major_cycles,
               after.collected - before.collected, pending_runs, final.objects, final.bytes);
        if (waiters) printf("suspended_waiters=%zu waiter_checksum=%zu\n", waiters, waiter_checksum);
        na_shutdown();
        return 0;
    }
    if (argc != 1) return 2;
#if defined(__x86_64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
    int translated = 0;
    size_t size = sizeof translated;
    if (sysctlbyname("sysctl.proc_translated", &translated, &size, NULL, 0) == 0 && translated == 1) {
        assert(setenv("NAVIARY_GC_VERBOSE", "1", 1) == 0);
        na_init();
        assert(gc.verbose);
        uint64_t measured[2], reference[2];
        volatile uint32_t work = 1;
        for (unsigned sample = 0; sample < 2; sample++) {
            thread_basic_info_data_t info;
            mach_msg_type_number_t count = THREAD_BASIC_INFO_COUNT;
            assert(thread_info(pthread_mach_thread_np(pthread_self()), THREAD_BASIC_INFO,
                               (thread_info_t)&info, &count) == KERN_SUCCESS);
            reference[sample] = ((uint64_t)info.user_time.seconds + info.system_time.seconds) * UINT64_C(1000000) +
                                info.user_time.microseconds + info.system_time.microseconds;
            measured[sample] = clock_ns(CLOCK_THREAD_CPUTIME_ID) / 1000;
            if (!sample) for (unsigned i = 0; i < 8000000; i++) work = work * 1664525u + 1013904223u;
        }
        uint64_t cpu = measured[1] - measured[0], mach = reference[1] - reference[0];
        assert(mach > 1000 && cpu >= mach * 8 / 10 && cpu <= mach * 12 / 10);
    }
#endif
    na_init();
    NaValue table = na_array(NULL, 8193);
    NaLocalFrame caller, callee;
    na_enter_local(&caller, &table, 1, NULL);
    na_enter_local(&callee, NULL, 0, NULL);
    na_set_index(table, na_int(7), na_string("old", 3));
    na_collect(false);
    na_collect(false);
    gc.generation = UINT64_MAX - 2;
    na_collect(true);
    na_collect(true);
    assert(na_stats().objects == 2);

    NaValue old = na_index(table, na_int(7));
    NaValue dead = na_string("dead", 4);
    // These marks and births can remain on a long-lived page or suspended caller.
    gc.mark_epoch = UINT64_MAX;
    caller.marked_epoch = table.as.p->page->epoch = dead.as.p->page->birth_epoch = 2;
    table.as.p->page->marked = UINT64_C(1) << table.as.p->slot;
    dead.as.p->page->births = UINT64_C(1) << dead.as.p->slot;
    atomic_store(&old.as.p->state->string_cursor_busy, true);
    na_collect(true);
    assert(na_stats().objects == 2);
    assert(atomic_exchange(&old.as.p->state->string_cursor_busy, false));
    assert(!strcmp(na_string_cstr(na_index(table, na_int(7))), "old"));

    gc.remembered_epoch = UINT64_MAX;
    na_set_index(table, na_int(0), na_string("first", 5));
    na_set_index(table, na_int(8192), na_string("last", 4));
    NaStats before = na_stats();
    na_collect(false);
    NaStats after = na_stats();
    assert(after.major_cycles == before.major_cycles && after.minor_cycles == before.minor_cycles + 1);
    assert(after.objects == 4 && !strcmp(na_string_cstr(na_index(table, na_int(8192))), "last"));

    na_leave(&callee.frame);
    na_leave(&caller.frame);
    na_collect(true);
    assert(na_stats().objects == 0 && na_stats().bytes == 0);

    // A suspended private frame is stable across majors until its task resumes.
    // An embedder can replace a public frame's root between collections.
    for (unsigned scenario = 0; scenario < 2; scenario++) {
        private_waiters = scenario == 0;
        host_slot = NULL;
        waiters = 257;
        pending_runs = waiter_checksum = 0;
        static const NaMethod entry = pending_task;
        NaValue value = na_int(17), holder = na_closure(&entry, &value, 1);
        NaFrame main_frame;
        na_enter(&main_frame, &holder, 1, NULL);
        for (size_t i = 0; i < waiters; i++) na_spawn(holder);
        enqueue_task(&tasks.main);
        waited = na_spawn(holder);
        transfer_task(false);
        assert(pending_runs == waiters && tasks.count == waiters + 1);
        for (unsigned cycle = 0; cycle < 3; cycle++) {
            na_request_major();
            na_collect(false);
        }
        if (private_waiters) {
            assert(tasks.parked_state == PARKED_CACHED && tasks.parked_count >= waiters);
        } else {
            assert(host_slot && tasks.parked_state == PARKED_UNCACHED);
            *host_slot = na_object(NULL, 0, 1);
            na_set_field(*host_slot, 0, na_int(1));
            na_request_major();
            na_collect(false);
            assert(na_field(*host_slot, 0).as.i == 1);
        }
        while (tasks.count) {
            holder = tasks.all->handle;
            assert(na_await(holder).as.i == 17);
        }
        assert(tasks.parked_state == PARKED_CHANGED);
        assert(waiter_checksum == waiters * (waiters + 1) / 2);
        na_leave(&main_frame);
        na_collect(true);
        assert(na_stats().objects == 0 && na_stats().bytes == 0);
    }
    na_shutdown();
    return 0;
}
