#define _POSIX_C_SOURCE 200809L
#define _XOPEN_SOURCE 700
#define _DEFAULT_SOURCE 1
#ifdef __APPLE__
#define _DARWIN_C_SOURCE 1
#endif
#include "naviary.h"
#include "unicode_tables.h"
#include <ctype.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <inttypes.h>
#include <limits.h>
#include <math.h>
#ifdef _WIN32
#define WINPTHREAD_STATIC
#endif
#include <pthread.h>
#include <sched.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <sys/stat.h>
#if defined(__APPLE__) && defined(__x86_64__)
#include <TargetConditionals.h>
#if TARGET_OS_OSX
#define NAVIARY_MACOS_X86_64 1
#include <mach/mach.h>
#include <sys/sysctl.h>
#endif
#endif
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <io.h>
#else
#include <ucontext.h>
#include <sys/mman.h>
#endif
#include <unistd.h>

#if defined(__has_feature)
#if __has_feature(address_sanitizer)
#define NAVIARY_ASAN 1
#endif
#endif
#if !defined(_WIN32) && (defined(__SANITIZE_ADDRESS__) || defined(NAVIARY_ASAN))
#include <sanitizer/common_interface_defs.h>
#define NAVIARY_ASAN_FIBERS 1
#endif

enum { STRING_QUANTUM = 64, STRING_CLASSES = 256, STRING_PAGE_BYTES = 256 * 1024 };
enum Kind { STRING, OBJECT, ARRAY, MAP, SET, RESULT, RANGE };
enum Phase { IDLE, MARK, SWEEP };
typedef struct Page Page;
typedef struct NaObj NaObj;
typedef struct TaskFiber TaskFiber;
typedef struct FileWork {
    struct FileWork *next;
    TaskFiber *owner;
    pthread_t thread;
    char *path, *bytes;
    size_t size;
    int fd, error;
    bool writing;
#ifdef _WIN32
    atomic_bool cancelled;
#endif
} FileWork;
static struct {
    pthread_mutex_t lock;
    pthread_cond_t changed;
    FileWork *completed;
    size_t pending; /* Mutator-owned. Workers only touch the guarded completion queue. */
    atomic_bool available;
} files = {.lock = PTHREAD_MUTEX_INITIALIZER, .changed = PTHREAD_COND_INITIALIZER};
static void resume_file_tasks(bool wait);

struct TaskFiber {
#ifndef _WIN32
    ucontext_t context;
#endif
    TaskFiber *next_ready, *next, **prev, *waiters, *next_waiter;
    NaFrame *frames;
    NaLocalFrame *locals;
    NaValue handle;
    FileWork *io;
    void *stack;
    size_t stack_size;
#ifdef NAVIARY_ASAN_FIBERS
    void *fake_stack;
    const void *stack_bottom;
    size_t usable_size;
#endif
    size_t handle_index;
};
static struct {
    TaskFiber main, *active, *all, *first, *last, *retired;
    unsigned slice;
#ifdef NAVIARY_ASAN_FIBERS
    TaskFiber *switched_from;
#endif
    size_t count, capacity, frame_root_count;
    TaskFiber *frame_roots;
    uintptr_t *handles, *parked_roots;
    size_t parked_capacity, parked_count;
    enum { PARKED_CHANGED, PARKED_SEEN, PARKED_CACHED, PARKED_UNCACHED } parked_state;
} tasks;
static void transfer_task(bool finished);
typedef struct { uint64_t hash; NaPayload key, value; uint8_t key_tag, value_tag; } Entry;
typedef struct {
    NaObj *next, *remembered_next;
    union { uint64_t remembered_epoch; atomic_bool string_cursor_busy; };
    union { size_t cursor, string_index; };
    union { size_t card_words, string_offset; };
    uint64_t *dirty_cards;
    bool survived;
} Slot;

struct NaObj {
    Page *page;
    Slot *state;
    uint64_t generation;
    _Atomic size_t length;
    union {size_t capacity, nmethods;};
    union { NaValue *values; NaPayload *elements; Entry *entries; int64_t start; const NaType *type; char *bytes; } data;
    union { const NaMethod *vtable; uint8_t *element_tags; Page *string_page; TaskFiber *task; size_t record_shape; };
    uint32_t cached_length;
    union { uint16_t cached_field; atomic_bool collection_has_refs; };
    uint8_t kind, slot;
};
struct Page {
    Page *next, **prev, *next_free, **prev_free;
    uint64_t births, birth_epoch, pending;
    Page *gray_next;
    uint64_t occupied;
    _Atomic uint64_t marked, epoch;
    size_t stride;
    unsigned slots;
    bool contiguous_nursery;
    Slot *metadata;
    max_align_t storage[];
};

static struct {
    pthread_mutex_t lock, allocation, edges[128];
    pthread_cond_t changed;
    pthread_t worker;
    bool running, stopping, verbose, mutator_stopped, frozen_roots_pending;
    enum { FIRST_AUTO, FIRST_MINOR, FIRST_MAJOR } first_collection;
    atomic_int phase;
    atomic_bool handshake, waiting;
    NaFrame *frames;
    NaLocalFrame *locals;
    size_t root_slots, tenured_root_slots, snapshot_count, snapshot_capacity, traced_snapshot_count;
    // Raw object addresses have three zero low bits. Values 1..6 encode runs of 64.
    uintptr_t *snapshot;
    size_t snapshot_gap_begin, snapshot_gap_end;
    NaFrame *snapshot_half;
    size_t snapshot_half_end;
    bool copying_snapshot;
    // Preexisting objects still white in this major cycle. New allocations are already black.
    size_t unmarked_at_start;
    Page *string_pages[STRING_CLASSES];
    _Atomic size_t string_pool_capacity;
    Page *pages, *sweep_page, *free_pages[9];
    NaObj *young, *remembered;
    Page *gray, *gray_tail;
    NaValue insertions[128];
    size_t insert_count;
    // The mutator starts and finishes marking. Zero disables its mark barriers.
    uint64_t generation, mark_generation, mark_epoch, remembered_epoch, last_major_remembered_epoch;
    size_t poll_at, assist_at, threshold, debt, major_debt, major_target, nursery_objects, nursery_edges, remembered_work;
    uint64_t cpu_at_worst_mark_start_ns, cpu_at_worst_mark_end_ns;
    uint64_t wall_at_max_pause_cpu_ns;
    const char *path_at_max_pause_cpu, *path_at_max_pause, *minor_deadline_site;
    uint64_t major_entry_ns, major_entry_cpu_ns;
    struct {
        const char *site;
        uint64_t wall_ns, cpu_ns, before_major_ns, before_major_cpu_ns;
    } slowest_escalation;
    NaStats stats;
    size_t snapshot_task_count;
} gc = { .lock = PTHREAD_MUTEX_INITIALIZER, .allocation = PTHREAD_MUTEX_INITIALIZER, .changed = PTHREAD_COND_INITIALIZER };

static _Noreturn void na_fail(const char *reason) {
    fprintf(stderr, "Naviary runtime error: %s\n", reason);
    exit(EXIT_FAILURE);
}

#ifdef NAVIARY_MACOS_X86_64
static bool translated_cpu_clock;
#endif

static uint64_t clock_ns(clockid_t clock) {
#ifdef NAVIARY_MACOS_X86_64
    if (clock == CLOCK_THREAD_CPUTIME_ID && translated_cpu_clock) {
        thread_basic_info_data_t info;
        mach_msg_type_number_t count = THREAD_BASIC_INFO_COUNT;
        // pthread owns this port. The query borrows it only for the current call.
        mach_port_t thread = pthread_mach_thread_np(pthread_self());
        if (thread_info(thread, THREAD_BASIC_INFO, (thread_info_t)&info, &count) != KERN_SUCCESS ||
            count != THREAD_BASIC_INFO_COUNT) na_fail("cannot read translated thread CPU time");
        return ((uint64_t)info.user_time.seconds + (uint64_t)info.system_time.seconds) * UINT64_C(1000000000) +
               ((uint64_t)info.user_time.microseconds + (uint64_t)info.system_time.microseconds) * UINT64_C(1000);
    }
#endif
    struct timespec t;
    clock_gettime(clock, &t);
    return (uint64_t)t.tv_sec * 1000000000 + (uint64_t)t.tv_nsec;
}

static size_t storage_size(size_t count, size_t unit, size_t extra) {
    if (count > (SIZE_MAX - extra) / unit) na_fail("allocation is too large");
    return count * unit + extra;
}

// Parametric types have process-local, structural identities. Tokens contain
// only other token ids. Managed objects and the tracing heap never escape here.
typedef struct TypeToken {
    struct TypeToken *next;
    uint64_t hash;
    size_t constructor, count, id;
    int64_t arguments[];
} TypeToken;
static struct { TypeToken **table, **by_id; size_t capacity, length; } tokens;

size_t na_type_constructor(NaValue token) {
    if (token.tag != NA_INT || !token.as.i) return 0;
    if (token.as.i < 0) return (size_t)(-(token.as.i+1))+1;
    return (uint64_t)token.as.i <= tokens.length ? tokens.by_id[token.as.i-1]->constructor : 0;
}
NaValue na_type_argument(NaValue token, size_t index) {
    if (token.tag != NA_INT || token.as.i <= 0 || (uint64_t)token.as.i > tokens.length) return na_nil();
    const TypeToken *t=tokens.by_id[token.as.i-1];
    return index < t->count ? na_int(t->arguments[index]) : na_nil();
}

NaValue na_type_inner(NaValue type, size_t constructor) {
    if (type.tag != NA_INT || type.as.i <= 0 || (uint64_t)type.as.i > tokens.length) return na_nil();
    const TypeToken *t = tokens.by_id[type.as.i-1];
    return t->constructor == constructor && t->count == 1 ? na_int(t->arguments[0]) : na_nil();
}

NaValue na_type_token(size_t constructor, const NaValue *arguments, size_t count) {
    uint64_t hash = constructor;
    for (size_t i = 0; i < count; i++)
        hash = (hash ^ (uint64_t)arguments[i].as.i) * UINT64_C(1099511628211);
    if (!tokens.capacity || tokens.length >= tokens.capacity * 2) {
        size_t capacity = tokens.capacity ? storage_size(tokens.capacity, 2, 0) : 64;
        TypeToken **table = calloc(capacity, sizeof *table);
        TypeToken **by_id = realloc(tokens.by_id, storage_size(capacity, 2 * sizeof *by_id, 0));
        if (!table || !by_id) na_fail("out of memory");
        tokens.by_id = by_id;
        for (size_t i = 0; i < tokens.capacity; i++) {
            TypeToken *token = tokens.table[i];
            while (token) {
                TypeToken *next = token->next;
                size_t bucket = token->hash & (capacity - 1);
                token->next = table[bucket];
                table[bucket] = token;
                token = next;
            }
        }
        free(tokens.table);
        tokens.table = table;
        tokens.capacity = capacity;
    }
    size_t bucket = hash & (tokens.capacity - 1);
    for (TypeToken *t = tokens.table[bucket]; t; t = t->next) {
        if (t->hash != hash || t->constructor != constructor || t->count != count) continue;
        size_t i = 0;
        while (i < count && t->arguments[i] == arguments[i].as.i) i++;
        if (i == count) return na_int((int64_t)t->id);
    }
    TypeToken *t = malloc(storage_size(count, sizeof(int64_t), sizeof *t));
    if (!t) na_fail("out of memory");
    *t = (TypeToken){.next=tokens.table[bucket], .hash=hash, .constructor=constructor, .count=count, .id=tokens.length+1};
    for (size_t i = 0; i < count; i++) t->arguments[i] = arguments[i].as.i;
    tokens.table[bucket] = t;
    tokens.by_id[tokens.length++] = t;
    return na_int((int64_t)t->id);
}

static const size_t class_stride[] = {64, 80, 96, 112, 128, 256, 512, 1024, 2048};
static size_t size_class(size_t stride) {
    if (stride <= 128) return stride <= 64 ? 0 : (stride - 49) / 16;
    size_t index = 5;
    while (index < 8 && stride > class_stride[index]) index++;
    return index;
}

static void unlink_free_page(Page *p) {
    *p->prev_free = p->next_free;
    if (p->next_free) p->next_free->prev_free = p->prev_free;
    p->prev_free = NULL;
}

static void link_free_page(Page *p, Page **head) {
    p->next_free = *head;
    p->prev_free = head;
    if (*head) (*head)->prev_free = &p->next_free;
    *head = p;
}

static void account(size_t bytes) {
    gc.stats.bytes += bytes;
    gc.debt += bytes;
    if (gc.stats.bytes > gc.stats.peak_bytes) gc.stats.peak_bytes = gc.stats.bytes;
}

// The sweep worker and the mutator share size-class pages through the allocation lock.
static NaObj *allocate(enum Kind kind, size_t extra) {
    bool external_string = kind == STRING && extra > 2048 - sizeof(NaObj);
    size_t need = storage_size(1, sizeof(NaObj), external_string ? 0 : extra);
    size_t cls = size_class(need);
    size_t stride = need <= 2048 ? class_stride[cls] : need;
    Page *p = need <= 2048 ? gc.free_pages[cls] : NULL;
    if (!p) {
        size_t slots = need <= 2048 ? 64 : 1;
        p = malloc(storage_size(slots, storage_size(1, stride, sizeof(Slot)), sizeof *p));
        if (!p) na_fail("out of memory");
        *p = (Page){ .stride = stride, .slots = slots, .next = gc.pages, .prev = &gc.pages };
        p->metadata = (Slot *)((char *)p->storage + slots * stride);
        if (gc.pages) gc.pages->prev = &p->next;
        gc.pages = p;
        if (slots > 1) link_free_page(p, &gc.free_pages[cls]);
    }
    unsigned slot = (unsigned)__builtin_ctzll(~p->occupied);
    uint64_t bit = UINT64_C(1) << slot;
    p->occupied |= bit;
    if (gc.phase != IDLE) {
        if (p->birth_epoch != gc.mark_epoch) { p->births = 0; p->birth_epoch = gc.mark_epoch; }
        p->births |= bit;
    }
    if (p->occupied == UINT64_MAX) unlink_free_page(p);
    NaObj *obj = (NaObj *)((char *)p->storage + slot * stride);
    *obj = (NaObj){.page = p, .state = &p->metadata[slot], .kind = kind, .slot = (unsigned char)slot, .generation = gc.generation};
    // An unbroken allocation run has no intervening objects in the young list.
    bool inline_value = kind == OBJECT || kind == RESULT || kind == RANGE || (kind == STRING && !external_string);
    if (!slot) p->contiguous_nursery = p->occupied == 1 && inline_value;
    else if (!inline_value || gc.young != (NaObj *)((char *)obj - stride)) p->contiguous_nursery = false;
    p->metadata[slot] = (Slot){ .next = gc.young };
    gc.young = obj;
    account(stride + sizeof(Slot));
    gc.nursery_objects++;
    gc.stats.objects++;
    if (kind != STRING) return obj;
    atomic_init(&obj->state->string_cursor_busy, false);
    // String storage includes the trailing NUL in every allocation class.
    obj->length = extra - 1;
    if (!external_string) obj->data.bytes = (char *)(obj + 1);
    else if (extra > STRING_QUANTUM * STRING_CLASSES) {
        obj->data.bytes = malloc(extra);
        if (!obj->data.bytes) na_fail("out of memory");
        account(extra);
    } else {
        size_t index = (extra - 1) / STRING_QUANTUM;
        Page **available = &gc.string_pages[index];
        Page *backing = *available;
        if (!backing) {
            size_t stride = (index + 1) * STRING_QUANTUM;
            // Fill a page-sized allocation without spilling the header into another OS allocation unit.
            size_t slots = (STRING_PAGE_BYTES - sizeof *backing) / stride;
            if (slots > 64) slots = 64;
            backing = malloc(storage_size(slots, stride, sizeof *backing));
            if (!backing) na_fail("out of memory");
            *backing = (Page){.stride = stride, .slots = slots};
            link_free_page(backing, available);
            gc.string_pool_capacity += stride * slots;
        }
        unsigned slot = (unsigned)__builtin_ctzll(~backing->occupied);
        backing->occupied |= UINT64_C(1) << slot;
        if (backing->occupied == (UINT64_MAX >> (64 - backing->slots))) unlink_free_page(backing);
        obj->string_page = backing;
        obj->data.bytes = (char *)backing->storage + slot * backing->stride;
        account(backing->stride);
    }
    return obj;
}

static void release(NaObj *obj) {
    Page *p = obj->page;
    p->contiguous_nursery = false;
    size_t bytes = p->stride + sizeof(Slot);
    if (obj->kind == STRING && obj->data.bytes != (char *)(obj + 1)) {
        Page *backing = obj->string_page;
        if (backing) {
            bytes += backing->stride;
            size_t slot = (size_t)(obj->data.bytes - (char *)backing->storage) / backing->stride;
            bool full = !backing->prev_free;
            backing->occupied &= ~(UINT64_C(1) << slot);
            if (!backing->occupied) {
                if (backing->prev_free) unlink_free_page(backing);
                gc.string_pool_capacity -= backing->stride * backing->slots;
                free(backing);
            } else if (full) {
                link_free_page(backing, &gc.string_pages[backing->stride / STRING_QUANTUM - 1]);
            }
        } else {
            bytes += obj->length + 1;
            free(obj->data.bytes);
        }
    } else if (obj->kind == ARRAY) {
        bytes += obj->capacity * (sizeof(NaPayload) + 1);
        free(obj->data.elements);
    } else if (obj->kind == MAP || obj->kind == SET) {
        bytes += obj->capacity * sizeof(Entry);
        free(obj->data.entries);
    }
    free(obj->state->dirty_cards);
    uint64_t bit = UINT64_C(1) << obj->slot;
    bool full = p->occupied == UINT64_MAX;
    p->occupied &= ~bit;
    atomic_store_explicit(&p->marked, atomic_load_explicit(&p->marked, memory_order_relaxed) & ~bit, memory_order_relaxed);
    if (!p->occupied) {
        if (p->prev_free) unlink_free_page(p);
        *p->prev = p->next;
        if (p->next) p->next->prev = p->prev;
        free(p);
    } else if (full) link_free_page(p, &gc.free_pages[size_class(p->stride)]);
    gc.stats.bytes -= bytes;
    gc.stats.objects--;
    gc.stats.collected++;
}

static void shade(NaValue v, bool minor) {
    if (v.tag != NA_REF) return;
    NaObj *obj = v.as.p;
    if (minor ? obj->generation != gc.generation : obj->generation == gc.mark_generation) return;
    Page *p = obj->page;
    if (p->epoch != gc.mark_epoch) { p->marked = 0; p->epoch = gc.mark_epoch; }
    uint64_t bit = UINT64_C(1) << obj->slot;
    uint64_t marked = atomic_load_explicit(&p->marked, memory_order_relaxed);
    if (marked & bit) return;
    if (!minor) gc.unmarked_at_start--;
    // The marker is the only bitmap writer while the mutator tests insertion barriers.
    atomic_store_explicit(&p->marked, marked | bit, memory_order_relaxed);
    if (obj->kind == STRING || obj->kind == RANGE ||
            ((obj->kind == ARRAY || obj->kind == MAP || obj->kind == SET) &&
             !atomic_load_explicit(&obj->collection_has_refs, memory_order_relaxed))) return;
    if (obj->kind == OBJECT) {
        const NaType *type = obj->data.type;
        if (atomic_load_explicit(&obj->length, memory_order_relaxed) == 0 ||
                (type && type->nfields <= 64 && type->references && type->references[0] == 0)) {
            return;
        }
    }
    obj->state->cursor = 0;
    if (!p->pending) {
        if (gc.mutator_stopped && gc.gray) {
            // Follow newly discovered children while their objects are still in cache.
            p->gray_next = gc.gray;
            gc.gray = p;
        } else {
            // During mutation, finish the page's queued objects before following children.
            p->gray_next = NULL;
            if (gc.gray_tail) gc.gray_tail->gray_next = p;
            else gc.gray = p;
            gc.gray_tail = p;
        }
    }
    p->pending |= bit;
}

static void remember_edge(NaObj *owner, size_t index, NaValue value) {
    if (value.tag != NA_REF) return;
    if (owner->generation == gc.generation || value.as.p->generation != gc.generation) return;
    size_t count = (owner->kind == MAP || owner->kind == SET) ? owner->capacity : owner->length;
    if (owner->state->remembered_epoch != gc.remembered_epoch) {
        if (owner->state->remembered_epoch < gc.last_major_remembered_epoch && owner->state->card_words)
            memset(owner->state->dirty_cards, 0, owner->state->card_words * sizeof(uint64_t));
        gc.remembered_work += count <= 64 ? count : owner->state->card_words;
        owner->state->remembered_epoch = gc.remembered_epoch;
        owner->state->remembered_next = gc.remembered;
        gc.remembered = owner;
    }
    if (count <= 64) return;
    size_t words = 1 + (count - 1) / 4096;
    if (words > owner->state->card_words) {
        uint64_t *cards = realloc(owner->state->dirty_cards, storage_size(words, sizeof *cards, 0));
        if (!cards) na_fail("out of memory");
        memset(cards + owner->state->card_words, 0, (words - owner->state->card_words) * sizeof *cards);
        owner->state->dirty_cards = cards;
        // A small owner may already have unrecorded writes in its first card.
        if (!owner->state->card_words) cards[0] |= 1;
        owner->state->card_words = words;
    }
    uint64_t bit = UINT64_C(1) << ((index / 64) % 64);
    if (!(owner->state->dirty_cards[index / 4096] & bit)) gc.remembered_work += 64;
    owner->state->dirty_cards[index / 4096] |= bit;
}

static void write_barrier(NaObj *owner, size_t index, NaValue value) {
    if (value.tag != NA_REF) return;
    if (gc.mark_generation != 0) {
        shade(value, false);
        if (gc.gray && atomic_exchange(&gc.handshake, false)) pthread_cond_signal(&gc.changed);
    }
    remember_edge(owner, index, value);
}

static pthread_mutex_t *edges_of(const NaObj *obj) {
    return &gc.edges[((uintptr_t)obj >> 7) % 128];
}

static void mutator_lock(pthread_mutex_t *lock) {
    if (pthread_mutex_trylock(lock) == 0) return;
    uint64_t start = clock_ns(CLOCK_MONOTONIC);
    gc.waiting = true;
    pthread_mutex_lock(lock);
    gc.waiting = false;
    uint64_t waited = clock_ns(CLOCK_MONOTONIC) - start;
    if (waited > gc.stats.max_heap_wait_ns) gc.stats.max_heap_wait_ns = waited;
}

static void publish_edge(NaValue value) {
    if (gc.mark_generation == 0 || value.tag != NA_REF || value.as.p->generation == gc.mark_generation) return;
    NaObj *child = value.as.p;
    Page *p = child->page;
    if (p->epoch == gc.mark_epoch && (p->marked & (UINT64_C(1) << child->slot))) return;
    gc.insertions[gc.insert_count++] = value;
    if (gc.insert_count == sizeof gc.insertions / sizeof gc.insertions[0]) {
        mutator_lock(&gc.lock);
        for (size_t i = 0; i < gc.insert_count; i++) shade(gc.insertions[i], false);
        gc.insert_count = 0;
        if (gc.gray && atomic_exchange(&gc.handshake, false)) pthread_cond_signal(&gc.changed);
        pthread_mutex_unlock(&gc.lock);
    }
}

// Fixed-size stores contend only with a marker scanning the same stripe. There is one mutator.
static void store_edge(NaObj *owner, size_t index, NaValue *slot, NaValue value) {
    pthread_mutex_t *edge = NULL;
    if (gc.mark_generation != 0) {
        publish_edge(value);
        if (owner->kind == OBJECT && value.tag == NA_REF && slot->tag == NA_REF) {
            __atomic_store_n(&slot->as.p, value.as.p, __ATOMIC_RELEASE);
            remember_edge(owner, index, value);
            return;
        }
        edge = edges_of(owner);
        mutator_lock(edge);
    }
    if (owner->kind == ARRAY) {
        if ((uint64_t)value.tag > NA_REF) na_fail("invalid value tag");
        if (value.tag == NA_REF && !atomic_load_explicit(&owner->collection_has_refs, memory_order_relaxed))
            atomic_store_explicit(&owner->collection_has_refs, true, memory_order_relaxed);
        owner->element_tags[index] = (uint8_t)value.tag;
        owner->data.elements[index] = value.as;
    } else *slot = value;
    if (edge) pthread_mutex_unlock(edge);
    remember_edge(owner, index, value);
}

static void mark_frames(NaFrame *frames, NaLocalFrame *locals, bool minor, bool snapshot, size_t *offset) {
    for (NaFrame *f = frames; f; f = f->previous) {
        NaLocalFrame *private = NULL;
        if (locals && &locals->frame == f) {
            private = locals;
            locals = locals->caller;
            if (f != gc.frames && (minor ? private->tenured : private->marked_epoch == gc.mark_epoch))
                continue;
        }
        if (snapshot && !private && f->count >= 256 * 1024 && !gc.copying_snapshot) {
            // Both readers finish before the application can mutate, unmap or pop this frame.
            size_t split = (f->count / 2) & ~(size_t)63;
            size_t second_start = *offset + split;
            NaFrame first = {NULL, f->slots, split, f->bitmap};
            NaFrame second = {NULL, f->slots + split, f->count - split, f->bitmap ? f->bitmap + split / 64 : NULL};
            gc.copying_snapshot = true;
            gc.snapshot_half = &second;
            gc.snapshot_half_end = second_start;
            pthread_cond_signal(&gc.changed);
            pthread_mutex_unlock(&gc.lock);
            mark_frames(&first, NULL, false, true, offset);
            pthread_mutex_lock(&gc.lock);
            while (gc.snapshot_half) pthread_cond_wait(&gc.changed, &gc.lock);
            size_t count = gc.snapshot_half_end - second_start;
            if (*offset != second_start && count && !gc.snapshot_gap_end) {
                // The worker and the finishing handshake can jump over the untouched capacity.
                gc.snapshot_gap_begin = *offset;
                gc.snapshot_gap_end = second_start;
                *offset = gc.snapshot_half_end;
            } else {
                if (*offset != second_start && count)
                    memmove(gc.snapshot + *offset, gc.snapshot + second_start, count * sizeof *gc.snapshot);
                *offset += count;
            }
            gc.copying_snapshot = false;
            continue;
        }
        bool tenured = true;
        NaObj *previous = NULL;
        // Without a cached snapshot, shade in the worker's reverse traversal order.
        bool direct = !minor && !snapshot && !gc.traced_snapshot_count;
        for (size_t distance = 0; distance < f->count; distance += 64) {
            if (!minor && !snapshot && !gc.unmarked_at_start) return;
            size_t block = direct ? (f->count - 1 - distance) & ~(size_t)63 : distance;
            uint64_t bits = f->bitmap ? f->bitmap[block / 64] : UINT64_MAX;
            if (f->count - block < 64) bits &= (UINT64_C(1) << (f->count - block)) - 1;
            if (direct && bits == UINT64_MAX) {
                // Test adjacent tags together so scalar-only groups need no pointer loads.
                for (size_t i = 64; i; i -= 4) {
                    const NaValue *group = &f->slots[block + i - 4];
                    if ((group[0].tag != NA_REF) & (group[1].tag != NA_REF) &
                            (group[2].tag != NA_REF) & (group[3].tag != NA_REF)) continue;
                    for (unsigned j = 4; j-- > 0;) {
                        NaValue v = group[j];
                        if (v.tag == NA_REF && v.as.p != previous) {
                            previous = v.as.p;
                            shade(v, false);
                        }
                    }
                }
                continue;
            }
            if (snapshot && bits == UINT64_MAX) {
                uintptr_t *out = gc.snapshot + *offset;
                // A dense allocation run needs only its first address and size class.
                const NaValue *slots = f->slots + block;
                if (_Alignof(max_align_t) >= 8 && f->count >= 4096 && slots[0].tag == NA_REF &&
                        slots[1].tag == NA_REF && slots[63].tag == NA_REF) {
                    uintptr_t base = (uintptr_t)slots[0].as.p;
                    uintptr_t step = (uintptr_t)slots[1].as.p - base;
                    bool power_of_two = !(step & (step - 1));
                    if (step >= 64 && step <= 2048 && (uintptr_t)slots[63].as.p == base + 63 * step &&
                            (power_of_two || slots[0].as.p->page->stride == step)) {
                        uint64_t tag_mismatch = 0;
                        for (size_t j = 0; j < 64; j++) tag_mismatch |= (uint64_t)(slots[j].tag ^ NA_REF);
                        uintptr_t address_mismatch = 0;
                        if (!tag_mismatch) {
                            for (size_t j = 0; j < 64; j++)
                                address_mismatch |= (uintptr_t)slots[j].as.p ^ (base + j * step);
                        }
                        if (!tag_mismatch && !address_mismatch) {
                            // Tag 7 uses the immutable allocation-page stride of the first object.
                            unsigned tag = power_of_two ? (unsigned)(__builtin_ctzll(step) - 5) : 7;
                            gc.snapshot[(*offset)++] = base | tag;
                            continue;
                        }
                    }
                }
                for (size_t i = 0; i < 64; i += 4) {
                    const NaValue *group = &f->slots[block + i];
                    if ((group[0].tag == NA_REF) & (group[1].tag == NA_REF) &
                            (group[2].tag == NA_REF) & (group[3].tag == NA_REF)) {
                        out[0] = (uintptr_t)group[0].as.p;
                        out[1] = (uintptr_t)group[1].as.p;
                        out[2] = (uintptr_t)group[2].as.p;
                        out[3] = (uintptr_t)group[3].as.p;
                        out += 4;
                    } else {
                        for (unsigned j = 0; j < 4; j++) if (group[j].tag == NA_REF) *out++ = (uintptr_t)group[j].as.p;
                    }
                }
                *offset = (size_t)(out - gc.snapshot);
                continue;
            }
            size_t available = 0;
            if (!minor && !snapshot && *offset < gc.traced_snapshot_count) {
                if (*offset == gc.snapshot_gap_begin) *offset = gc.snapshot_gap_end;
                size_t limit = *offset < gc.snapshot_gap_begin ? gc.snapshot_gap_begin : gc.traced_snapshot_count;
                available = limit - *offset;
            }
            if (_Alignof(max_align_t) >= 8 && bits == UINT64_MAX && available) {
                uintptr_t run = gc.snapshot[*offset];
                if (run & 7) {
                    ++*offset;
                    uintptr_t start = run & ~(uintptr_t)7;
                    uintptr_t step = (run & 7) == 7 ? ((NaObj *)start)->page->stride : (uintptr_t)32 << (run & 7);
                    for (size_t i = 0; i < 64; i++) {
                        NaValue v = f->slots[block + i];
                        if (v.tag == NA_REF && (uintptr_t)v.as.p != start + i * step) shade(v, false);
                    }
                    continue;
                }
            }
            if (bits == UINT64_MAX && available >= 64) {
                uintptr_t *before = gc.snapshot + *offset;
                for (size_t i = 0; i < 64; i += 4) {
                    const NaValue *group = &f->slots[block + i];
                    if ((group[0].tag == NA_REF) & (group[1].tag == NA_REF) &
                            (group[2].tag == NA_REF) & (group[3].tag == NA_REF)) {
                        if (((uintptr_t)group[0].as.p != before[0]) | ((uintptr_t)group[1].as.p != before[1]) |
                                ((uintptr_t)group[2].as.p != before[2]) | ((uintptr_t)group[3].as.p != before[3])) {
                            for (unsigned j = 0; j < 4; j++) if ((uintptr_t)group[j].as.p != before[j]) shade(group[j], false);
                        }
                        before += 4;
                    } else {
                        for (unsigned j = 0; j < 4; j++)
                            if (group[j].tag == NA_REF && (uintptr_t)group[j].as.p != *before++) shade(group[j], false);
                    }
                }
                *offset = (size_t)(before - gc.snapshot);
                continue;
            }
            while (bits) {
                NaValue v = f->slots[block + (unsigned)__builtin_ctzll(bits)];
                bits &= bits - 1;
                if (v.tag != NA_REF) continue;
                if (snapshot) gc.snapshot[(*offset)++] = (uintptr_t)v.as.p;
                else {
                    if (minor) {
                        if (v.as.p->generation != gc.generation) continue;
                        tenured = false;
                    } else {
                        if (*offset == gc.snapshot_gap_begin) *offset = gc.snapshot_gap_end;
                        // This object was traced even if the frame or its slot has since changed.
                        if (*offset < gc.traced_snapshot_count && gc.snapshot[(*offset)++] == (uintptr_t)v.as.p) continue;
                    }
                    shade(v, minor);
                }
            }
        }
        if (private && f != gc.frames) {
            if (minor && tenured) {
                private->tenured = true;
                gc.tenured_root_slots += f->count;
            } else if (!minor) private->marked_epoch = gc.mark_epoch;
        }
    }
}

static void mark_roots(bool minor, bool snapshot) {
    if (!minor && !gc.unmarked_at_start) return;
    bool many_tasks = tasks.count > 256;
    size_t slots = snapshot && many_tasks ? storage_size(tasks.count, 1, gc.root_slots) : gc.root_slots;
    if (snapshot && slots > gc.snapshot_capacity) {
        size_t capacity = storage_size(slots, 1, slots / 2);
        uintptr_t *buffer = realloc(gc.snapshot, storage_size(capacity, sizeof *buffer, 0));
        if (!buffer) na_fail("out of memory");
        gc.snapshot = buffer;
        gc.snapshot_capacity = capacity;
    }
    size_t matched = 0;
    size_t *offset = snapshot ? &gc.snapshot_count : &matched;
    mark_frames(gc.frames, gc.locals, minor, snapshot, offset);
    if (!tasks.active) return;
    if (tasks.active != &tasks.main) mark_frames(tasks.main.frames, tasks.main.locals, minor, snapshot, offset);
    if (many_tasks || (!minor && gc.snapshot_task_count)) {
        // Reuse suspended roots only across major snapshots with no intervening task switch.
        bool group = !minor && tasks.frame_root_count > 256;
        if (group && tasks.parked_state == PARKED_CACHED && (snapshot || gc.snapshot_task_count)) {
            if (snapshot && tasks.parked_count) {
                memcpy(gc.snapshot + *offset, tasks.parked_roots, tasks.parked_count * sizeof *gc.snapshot);
                *offset += tasks.parked_count;
            }
        } else {
            size_t begin = *offset;
            bool capture = group && snapshot && tasks.parked_state == PARKED_SEEN;
            for (TaskFiber *fiber = tasks.frame_roots; fiber; fiber = fiber->next) {
                if (fiber == tasks.active || !fiber->frames) continue;
                mark_frames(fiber->frames, fiber->locals, minor, snapshot, offset);
                if (capture) {
                    NaLocalFrame *local = fiber->locals;
                    for (NaFrame *f = fiber->frames; f; f = f->previous) {
                        if (!local || &local->frame != f) {
                            capture = false;
                            tasks.parked_state = PARKED_UNCACHED;
                            break;
                        }
                        local = local->caller;
                    }
                }
            }
            if (capture) {
                size_t count = *offset - begin;
                if (count > tasks.parked_capacity) {
                    uintptr_t *roots = realloc(tasks.parked_roots, storage_size(count, sizeof *roots, 0));
                    if (roots) {
                        tasks.parked_roots = roots;
                        tasks.parked_capacity = count;
                    }
                }
                if (count <= tasks.parked_capacity) {
                    if (count) memcpy(tasks.parked_roots, gc.snapshot + begin, count * sizeof *gc.snapshot);
                    tasks.parked_count = count;
                    tasks.parked_state = PARKED_CACHED;
                } else {
                    // The normal snapshot already contains every suspended root.
                    tasks.parked_state = PARKED_UNCACHED;
                }
            } else if (group && snapshot && tasks.parked_state == PARKED_CHANGED) {
                tasks.parked_state = PARKED_SEEN;
            }
        }
        if (minor) {
            // At minor entry, newly allocated handles precede every promoted handle in spawn order.
            for (TaskFiber *fiber = tasks.all; fiber && fiber->handle.as.p->generation == gc.generation; fiber = fiber->next)
                shade(fiber->handle, true);
            return;
        }
        // Earlier handles are owned by the snapshot. Later ones were born in this mark.
        if (gc.snapshot_task_count) return;
        if (snapshot) {
            memcpy(gc.snapshot + *offset, tasks.handles, tasks.count * sizeof *tasks.handles);
            *offset += tasks.count;
            gc.snapshot_task_count = tasks.count;
        } else {
            for (size_t i = 0; i < tasks.count; i++)
                shade((NaValue){NA_REF, {.p = (NaObj *)tasks.handles[i]}}, false);
        }
        return;
    }
    for (TaskFiber *fiber = tasks.all; fiber; fiber = fiber->next) {
        shade(fiber->handle, minor);
        if (fiber != tasks.active) mark_frames(fiber->frames, fiber->locals, minor, snapshot, offset);
    }
}

// One child in its first nursery cycle is enough to retain the entire card.
static inline NaValue mark_edges(NaObj *obj, size_t start, size_t end, bool minor) {
    bool table = obj->kind == MAP || obj->kind == SET;
    bool remember = minor && obj->generation != gc.generation;
    NaValue young = na_nil();
    if (obj->kind == OBJECT && start < end) {
        // Mark slices and remembered cards both start at a 64-field boundary.
        const NaType *type = obj->data.type;
        uint64_t refs = type && type->references ? type->references[start / 64] : UINT64_MAX;
        if (end - start < 64) refs &= (UINT64_C(1) << (end - start)) - 1;
        while (refs) {
            size_t i = start + (unsigned)__builtin_ctzll(refs);
            refs &= refs - 1;
            NaValue *slot = &((NaValue *)(obj + 1))[i];
            if (slot->tag != NA_REF) continue;
            NaValue value = {NA_REF, {.p = __atomic_load_n(&slot->as.p, __ATOMIC_ACQUIRE)}};
            shade(value, minor);
            if (remember && value.as.p->generation == gc.generation && !value.as.p->state->survived)
                young = value;
        }
        return young;
    }
    for (size_t i = start; i < end; i++) {
        NaValue value;
        if (table) {
            Entry entry = obj->data.entries[i];
            if (!entry.hash) continue;
            NaValue key = {entry.key_tag, entry.key};
            shade(key, minor);
            if (remember && key.tag == NA_REF && key.as.p->generation == gc.generation &&
                    !key.as.p->state->survived) young = key;
            value = (NaValue){entry.value_tag, entry.value};
        } else if (obj->kind == ARRAY) {
            if (obj->element_tags[i] != NA_REF) continue;
            value = (NaValue){NA_REF, obj->data.elements[i]};
        } else value = obj->data.values[i];
        shade(value, minor);
        if (remember && value.tag == NA_REF && value.as.p->generation == gc.generation &&
                !value.as.p->state->survived) young = value;
    }
    return young;
}

static void mark_slice(bool minor) {
    if (gc.snapshot_count) {
        if (gc.snapshot_count == gc.snapshot_gap_end) gc.snapshot_count = gc.snapshot_gap_begin;
        size_t initial = gc.snapshot_count;
        size_t end = initial > 64 ? initial - 64 : 0;
        if (initial > gc.snapshot_gap_end && end < gc.snapshot_gap_end) end = gc.snapshot_gap_end;
        while (gc.snapshot_count > end) {
            uintptr_t pointer = gc.snapshot[gc.snapshot_count - 1];
            if (_Alignof(max_align_t) < 8 || !(pointer & 7)) {
                gc.snapshot_count--;
                shade((NaValue){NA_REF, {.p = (NaObj *)pointer}}, false);
                continue;
            }
            if (gc.snapshot_count != initial) break;
            gc.snapshot_count--;
            uintptr_t start = pointer & ~(uintptr_t)7;
            uintptr_t step = (pointer & 7) == 7 ? ((NaObj *)start)->page->stride : (uintptr_t)32 << (pointer & 7);
            for (size_t i = 64; i; i--)
                shade((NaValue){NA_REF, {.p = (NaObj *)(start + (i - 1) * step)}}, false);
            break;
        }
        return;
    }
    Page *p = gc.gray;
    unsigned slot = (unsigned)__builtin_ctzll(p->pending);
    NaObj *obj = (NaObj *)((char *)p->storage + slot * p->stride);
    bool locked = !minor && !gc.mutator_stopped && (obj->kind == ARRAY || obj->kind == OBJECT);
    if (locked) pthread_mutex_lock(edges_of(obj));
    size_t size = (obj->kind == MAP || obj->kind == SET) ? obj->capacity : obj->length;
    size_t start = p->metadata[slot].cursor;
    if (obj->kind == OBJECT && size > 64 && obj->data.type && obj->data.type->references) {
        const uint64_t *refs = obj->data.type->references;
        // Bound each slice even for a large instance with no pointers.
        for (unsigned words = 0; words < 8 && start < size && !refs[start / 64]; words++)
            start += size - start < 64 ? size - start : 64;
    }
    size_t end = size - start > 64 ? start + 64 : size;
    if (end != size) p->metadata[slot].cursor = end;
    else {
        p->pending &= p->pending - 1;
        if (!p->pending) {
            gc.gray = p->gray_next;
            if (!gc.gray) gc.gray_tail = NULL;
        }
    }
    if (minor) {
        // A queued second-cycle survivor is live. Trace its children as a mature owner.
        if (obj->state->survived) obj->generation = gc.generation - 1;
        NaValue young = mark_edges(obj, start, end, true);
        if (young.tag == NA_REF) remember_edge(obj, start, young);
    } else mark_edges(obj, start, end, false);
    if (locked) pthread_mutex_unlock(edges_of(obj));
}

// The caller holds gc.allocation for both the cursor and all reclaimed slots.
static void sweep_page(void) {
    Page *p = gc.sweep_page;
    if (!p) {
        gc.stats.major_cycles++;
        gc.major_target = gc.stats.bytes > gc.threshold * 4 ? gc.stats.bytes : gc.threshold * 4;
        gc.phase = IDLE;
        pthread_cond_broadcast(&gc.changed);
        return;
    }
    uint64_t live = p->epoch == gc.mark_epoch ? (uint64_t)p->marked : 0;
    // New slots may reuse an existing size class throughout marking or sweeping.
    if (p->birth_epoch == gc.mark_epoch) live |= p->births;
    uint64_t dead = p->occupied & ~live;
    Page *next = p->next;
    for (unsigned n = 0; dead && n < 8; n++) {
        unsigned slot = (unsigned)__builtin_ctzll(dead);
        dead &= dead - 1;
        release((NaObj *)((char *)p->storage + slot * p->stride));
    }
    if (!dead) gc.sweep_page = next;
}

// A synchronous nursery cycle may hand the remaining heap to the concurrent
// collector at any point. Major tracing starts a fresh mark epoch. Objects
// released so far were already proven unreachable, and all remaining pages
// stay allocated until the major sweep. Unfinished gray work is conservative.
static bool collect_minor(uint64_t deadline) {
    if (!gc.young) {
        gc.stats.minor_cycles++;
        gc.debt = 0;
        return true;
    }
    size_t batches = 0;
    gc.mark_epoch++;
    mark_roots(true, false);
    if (deadline && clock_ns(CLOCK_MONOTONIC) >= deadline) {
        if (gc.verbose) gc.minor_deadline_site = "roots";
        return false;
    }
    NaObj *remembered = gc.remembered;
    gc.remembered = NULL;
    gc.remembered_epoch++;
    gc.remembered_work = 0;
    while (remembered) {
        NaObj *r = remembered;
        remembered = r->state->remembered_next;
        if (deadline && (++batches & 31) == 0 && clock_ns(CLOCK_MONOTONIC) >= deadline) {
            if (gc.verbose) gc.minor_deadline_site = "remembered-objects";
            return false;
        }
        size_t end = (r->kind == MAP || r->kind == SET) ? r->capacity : r->length;
        size_t words = r->state->card_words ? r->state->card_words : 1;
        for (size_t j = 0; j < words; j++) {
            uint64_t bits = r->state->card_words ? r->state->dirty_cards[j] : 1;
            if (r->state->card_words) r->state->dirty_cards[j] = 0;
            while (bits) {
                if (deadline && (++batches & 31) == 0 && clock_ns(CLOCK_MONOTONIC) >= deadline) {
                    if (gc.verbose) gc.minor_deadline_site = "remembered-cards";
                    return false;
                }
                size_t start = (j * 64 + (unsigned)__builtin_ctzll(bits)) * 64;
                if (start >= end) break;
                NaValue young = mark_edges(r, start, end - start < 64 ? end : start + 64, true);
                if (young.tag == NA_REF) remember_edge(r, start, young);
                bits &= bits - 1;
            }
        }
    }
    while (gc.gray) {
        if (deadline && (++batches & 31) == 0 && clock_ns(CLOCK_MONOTONIC) >= deadline) {
            if (gc.verbose) gc.minor_deadline_site = "gray";
            return false;
        }
        mark_slice(true);
    }
    NaObj *candidates = gc.young;
    gc.young = NULL;
    gc.nursery_objects = gc.nursery_edges = 0;
    while (candidates) {
        if (deadline && (++batches & 31) == 0 && clock_ns(CLOCK_MONOTONIC) >= deadline) {
            if (gc.verbose) gc.minor_deadline_site = "nursery-sweep";
            return false;
        }
        NaObj *obj = candidates;
        candidates = obj->state->next;
        Page *p = obj->page;
        // A full, unmarked run owns only inline values and has never aged or been reused.
        if (p->contiguous_nursery && obj->slot == 63 && p->occupied == UINT64_MAX &&
                (p->epoch != gc.mark_epoch || !p->marked)) {
            candidates = p->metadata[0].next;
            *p->prev = p->next;
            if (p->next) p->next->prev = p->prev;
            gc.stats.bytes -= 64 * (p->stride + sizeof(Slot));
            gc.stats.objects -= 64;
            gc.stats.collected += 64;
            free(p);
            continue;
        }
        p->contiguous_nursery = false;
        if (p->epoch != gc.mark_epoch || !(p->marked & (UINT64_C(1) << obj->slot))) release(obj);
        else if (!obj->state->survived) {
            gc.nursery_objects++;
            if (obj->kind != STRING && obj->kind != RANGE) gc.nursery_edges += obj->length;
            obj->state->survived = true;
            obj->state->next = gc.young;
            gc.young = obj;
        } else {
            obj->generation = gc.generation - 1;
            gc.major_debt += p->stride + sizeof(Slot);
            if (obj->kind == STRING && obj->data.bytes != (char *)(obj + 1))
                gc.major_debt += obj->string_page ? obj->string_page->stride : obj->length + 1;
            if (obj->kind == ARRAY) gc.major_debt += obj->capacity * (sizeof(NaPayload) + 1);
            if (obj->kind == MAP || obj->kind == SET) gc.major_debt += obj->capacity * sizeof(Entry);
        }
    }
    gc.stats.minor_cycles++;
    gc.debt = 0;
    return true;
}

static bool begin_collection(bool major, uint64_t deadline) {
    uint64_t cpu_start = major && gc.verbose ? clock_ns(CLOCK_THREAD_CPUTIME_ID) : 0;
    uint64_t start = major ? clock_ns(CLOCK_MONOTONIC) : 0;
    if (major && gc.minor_deadline_site) {
        gc.major_entry_ns = start;
        gc.major_entry_cpu_ns = cpu_start;
    }
    // Reuse cycle numbers only with the mutator stopped, no active major and gc.lock held.
    if (gc.generation >= UINT64_MAX - 1 || gc.mark_epoch == UINT64_MAX || gc.remembered_epoch == UINT64_MAX) {
        for (Page *page = gc.pages; page; page = page->next) {
            page->epoch = page->birth_epoch = 0;
            for (uint64_t bits = page->occupied; bits; bits &= bits - 1) {
                unsigned slot = (unsigned)__builtin_ctzll(bits);
                NaObj *obj = (NaObj *)((char *)page->storage + slot * page->stride);
                obj->generation = obj->generation == gc.generation;
                // Strings use the same storage for an atomic cursor lock.
                if (obj->kind != STRING) {
                    uint64_t epoch = obj->state->remembered_epoch;
                    obj->state->remembered_epoch = epoch == gc.remembered_epoch ? 2 : epoch >= gc.last_major_remembered_epoch;
                }
            }
        }
        for (TaskFiber *fiber = &tasks.main; fiber; fiber = fiber == &tasks.main ? tasks.all : fiber->next) {
            // The running fiber's saved locals may already have returned.
            NaLocalFrame *frame = !tasks.active || fiber == tasks.active ? gc.locals : fiber->locals;
            for (; frame; frame = frame->caller) frame->marked_epoch = 0;
        }
        gc.generation = gc.mark_epoch = gc.last_major_remembered_epoch = 1;
        gc.remembered_epoch = 2;
    }
    if (!major) return collect_minor(deadline);
    gc.mark_epoch++;
    gc.insert_count = 0;
    gc.unmarked_at_start = gc.stats.objects;
    gc.mark_generation = ++gc.generation;
    gc.phase = MARK;
    // Start helping once allocation during this phase is large relative to the managed heap.
    gc.assist_at = gc.threshold < 256 * 1024 ? gc.threshold : 256 * 1024;
    if (gc.stats.bytes / 16 > gc.assist_at) gc.assist_at = gc.stats.bytes / 16;
    gc.poll_at = gc.assist_at < gc.threshold ? gc.assist_at : gc.threshold;
    gc.major_debt = 0;
    gc.debt = 0;
    // A blocking caller keeps its frames alive and immutable until the worker finishes.
    // For small heaps, shading all reachable objects directly can finish before a large copy.
    gc.traced_snapshot_count = gc.snapshot_task_count = 0;
    gc.snapshot_gap_begin = gc.snapshot_gap_end = 0;
    bool many_roots = gc.root_slots > 256 || tasks.count > 256;
    if (gc.mutator_stopped && many_roots) gc.frozen_roots_pending = true;
    else mark_roots(false, many_roots && gc.unmarked_at_start > 64);
    gc.traced_snapshot_count = gc.snapshot_count - gc.snapshot_task_count;
    pthread_cond_signal(&gc.changed);
    uint64_t ns = clock_ns(CLOCK_MONOTONIC) - start;
    if (ns > gc.stats.max_mark_start_ns) {
        gc.stats.max_mark_start_ns = ns;
        if (gc.verbose) gc.cpu_at_worst_mark_start_ns = clock_ns(CLOCK_THREAD_CPUTIME_ID) - cpu_start;
    }
    return true;
}

static void finish_mark(bool rescan_roots) {
    uint64_t cpu_start = gc.verbose ? clock_ns(CLOCK_THREAD_CPUTIME_ID) : 0;
    uint64_t start = clock_ns(CLOCK_MONOTONIC);
    for (size_t i = 0; i < gc.insert_count; i++) shade(gc.insertions[i], false);
    gc.insert_count = 0;
    if (rescan_roots) mark_roots(false, false);
    gc.handshake = false;
    if (!gc.gray) {
        gc.mark_generation = 0;
        gc.phase = SWEEP;
        gc.assist_at = gc.threshold < 256 * 1024 ? gc.threshold : 256 * 1024;
        if (gc.stats.bytes / 16 > gc.assist_at) gc.assist_at = gc.stats.bytes / 16;
        gc.poll_at = gc.assist_at < gc.threshold ? gc.assist_at : gc.threshold;
        // A stopped mutator with every pre-existing object marked has nothing to reclaim.
        gc.sweep_page = gc.mutator_stopped && !gc.unmarked_at_start ? NULL : gc.pages;
        gc.young = NULL;
        gc.nursery_objects = gc.nursery_edges = 0;
        gc.remembered = NULL;
        gc.last_major_remembered_epoch = ++gc.remembered_epoch;
        gc.remembered_work = 0;
        gc.generation++;
        gc.debt = 0;
    }
    pthread_cond_broadcast(&gc.changed);
    uint64_t ns = clock_ns(CLOCK_MONOTONIC) - start;
    if (ns > gc.stats.max_mark_end_ns) {
        gc.stats.max_mark_end_ns = ns;
        if (gc.verbose) gc.cpu_at_worst_mark_end_ns = clock_ns(CLOCK_THREAD_CPUTIME_ID) - cpu_start;
    }
}

static void *gc_worker(void *unused) {
    (void)unused;
    pthread_mutex_lock(&gc.lock);
    gc.running = true;
    pthread_cond_signal(&gc.changed);
    while (!gc.stopping) {
        if (gc.copying_snapshot) {
            if (gc.snapshot_half) {
                NaFrame *frame = gc.snapshot_half;
                size_t offset = gc.snapshot_half_end;
                uint64_t start = clock_ns(CLOCK_MONOTONIC);
                pthread_mutex_unlock(&gc.lock);
                mark_frames(frame, NULL, false, true, &offset);
                pthread_mutex_lock(&gc.lock);
                gc.snapshot_half_end = offset;
                gc.stats.worker_gc_ns += clock_ns(CLOCK_MONOTONIC) - start;
                gc.snapshot_half = NULL;
                pthread_cond_broadcast(&gc.changed);
            }
            while (gc.copying_snapshot && !gc.snapshot_half) pthread_cond_wait(&gc.changed, &gc.lock);
            continue;
        }
        if (gc.frozen_roots_pending) {
            uint64_t start = clock_ns(CLOCK_MONOTONIC);
            mark_roots(false, false);
            gc.frozen_roots_pending = false;
            gc.stats.worker_gc_ns += clock_ns(CLOCK_MONOTONIC) - start;
        }
        if (gc.phase == MARK && !gc.gray && !gc.snapshot_count) {
            gc.handshake = true;
            pthread_cond_broadcast(&gc.changed);
        }
        if (gc.phase == IDLE || (gc.phase == MARK && !gc.gray && !gc.snapshot_count)) {
            pthread_cond_wait(&gc.changed, &gc.lock);
            continue;
        }
        uint64_t start = clock_ns(CLOCK_MONOTONIC);
        if (gc.phase == MARK) {
            for (unsigned i = 0; i < 32 && (gc.gray || gc.snapshot_count); i++) {
                mark_slice(false);
                if (gc.waiting || ((i & 7) == 7 && clock_ns(CLOCK_MONOTONIC) - start >= 10000)) break;
            }
        }
        else {
            for (unsigned i = 0; i < 16 && gc.phase == SWEEP; i++) {
                pthread_mutex_lock(&gc.allocation);
                if (gc.phase == SWEEP) sweep_page();
                pthread_mutex_unlock(&gc.allocation);
                if (gc.waiting || clock_ns(CLOCK_MONOTONIC) - start >= 10000) break;
            }
        }
        gc.stats.worker_gc_ns += clock_ns(CLOCK_MONOTONIC) - start;
        pthread_mutex_unlock(&gc.lock);
        while (gc.waiting) sched_yield();
        pthread_mutex_lock(&gc.lock);
    }
    pthread_mutex_unlock(&gc.lock);
    return NULL;
}

void na_init(void) {
    if (gc.running) return;
    gc.threshold = 1024 * 1024;
    const char *threshold = getenv("NAVIARY_GC_THRESHOLD");
    if (threshold && *threshold) {
        char *end;
        errno = 0;
        unsigned long long value = strtoull(threshold, &end, 10);
        size_t scale = 1;
        if (end != threshold && *end && !end[1]) {
            switch (toupper((unsigned char)*end)) {
            case 'K': scale = 1024; end++; break;
            case 'M': scale = 1024 * 1024; end++; break;
            case 'G': scale = 1024 * 1024 * 1024; end++; break;
            }
        }
        if (!isdigit((unsigned char)*threshold) || *end || errno || !value ||
            value > SIZE_MAX / 4 / scale) na_fail("invalid NAVIARY_GC_THRESHOLD");
        gc.threshold = (size_t)value * scale;
    }
    const char *first = getenv("NAVIARY_GC_FIRST");
    if (!first || !*first) gc.first_collection = FIRST_AUTO;
    else if (!strcmp(first, "minor")) gc.first_collection = FIRST_MINOR;
    else if (!strcmp(first, "major")) gc.first_collection = FIRST_MAJOR;
    else na_fail("invalid NAVIARY_GC_FIRST");
    gc.poll_at = gc.assist_at = gc.threshold;
    gc.major_target = gc.threshold * 4;
    gc.stopping = false;
    gc.generation = gc.mark_epoch = gc.remembered_epoch = 1;
    gc.phase = IDLE;
    gc.mark_generation = 0;
    gc.handshake = false;
    gc.debt = gc.major_debt = gc.nursery_objects = gc.nursery_edges = gc.remembered_work = 0;
    gc.last_major_remembered_epoch = 1;
    gc.stats = (NaStats){0};
    gc.cpu_at_worst_mark_start_ns = gc.cpu_at_worst_mark_end_ns = 0;
    gc.wall_at_max_pause_cpu_ns = 0;
    gc.path_at_max_pause_cpu = gc.path_at_max_pause = gc.minor_deadline_site = NULL;
    memset(&gc.slowest_escalation, 0, sizeof gc.slowest_escalation);
    const char *verbose = getenv("NAVIARY_GC_VERBOSE");
    gc.verbose = verbose && strcmp(verbose, "0") != 0;
#ifdef NAVIARY_MACOS_X86_64
    translated_cpu_clock = false;
    if (gc.verbose) {
        int translated = 0;
        size_t size = sizeof translated;
        // A missing key denotes native Intel. When detection is restricted, Mach works on either CPU.
        if (sysctlbyname("sysctl.proc_translated", &translated, &size, NULL, 0) == 0)
            translated_cpu_clock = size != sizeof translated || translated != 0;
        else translated_cpu_clock = errno != ENOENT;
    }
#endif
    for (size_t i = 0; i < 128; i++) pthread_mutex_init(&gc.edges[i], NULL);
    // An idle worker must be waiting before the mutator can enter its first safepoint.
    pthread_mutex_lock(&gc.lock);
    if (pthread_create(&gc.worker, NULL, gc_worker, NULL)) na_fail("cannot start GC thread");
    while (!gc.running) pthread_cond_wait(&gc.changed, &gc.lock);
    pthread_mutex_unlock(&gc.lock);
}

void na_enter(NaFrame *frame, NaValue *slots, size_t count, const uint64_t *bitmap) {
    *frame = (NaFrame){gc.frames, slots, count, bitmap};
    gc.frames = frame;
    gc.root_slots += count;
}
void na_enter_local(NaLocalFrame *frame, NaValue *slots, size_t count, const uint64_t *bitmap) {
    frame->caller = gc.locals;
    frame->marked_epoch = 0;
    frame->tenured = false;
    gc.locals = frame;
    na_enter(&frame->frame, slots, count, bitmap);
}

void na_leave(NaFrame *frame) {
    if (gc.frames != frame) na_fail("unbalanced stack map");
    gc.root_slots -= frame->count;
    if (gc.locals && &gc.locals->frame == frame) gc.locals = gc.locals->caller;
    gc.frames = frame->previous;
    if (gc.locals && &gc.locals->frame == gc.frames) {
        gc.locals->marked_epoch = 0;
        if (gc.locals->tenured) gc.tenured_root_slots -= gc.locals->frame.count;
        gc.locals->tenured = false;
    }
}

static void record_pause(uint64_t start, uint64_t cpu_start, bool minor, const char *path) {
    uint64_t ns = clock_ns(CLOCK_MONOTONIC) - start;
    uint64_t cpu = gc.verbose ? clock_ns(CLOCK_THREAD_CPUTIME_ID) - cpu_start : 0;
    // The first sample owns a tie, including a CPU clock that has not advanced.
    if (gc.verbose && (!gc.path_at_max_pause_cpu || cpu > gc.stats.max_pause_cpu_ns)) {
        gc.stats.max_pause_cpu_ns = cpu;
        gc.wall_at_max_pause_cpu_ns = ns;
        gc.path_at_max_pause_cpu = path;
    }
    if (gc.minor_deadline_site) {
        if (!gc.slowest_escalation.site || cpu > gc.slowest_escalation.cpu_ns) {
            gc.slowest_escalation.site = gc.minor_deadline_site;
            gc.slowest_escalation.wall_ns = ns;
            gc.slowest_escalation.cpu_ns = cpu;
            gc.slowest_escalation.before_major_ns = gc.major_entry_ns - start;
            gc.slowest_escalation.before_major_cpu_ns = gc.major_entry_cpu_ns - cpu_start;
        }
        gc.minor_deadline_site = NULL;
    }
    gc.stats.mutator_gc_ns += ns;
    if (ns > gc.stats.max_pause_ns || (gc.verbose && !gc.path_at_max_pause)) {
        gc.path_at_max_pause = path;
        gc.stats.max_pause_ns = ns;
        gc.stats.cpu_at_worst_pause_ns = cpu;
    }
    uint64_t *peak = minor ? &gc.stats.max_minor_ns : &gc.stats.max_major_pause_ns;
    if (ns > *peak) *peak = ns;
}

// Debt, ready tasks and pending files belong to the mutator. The marker can request a handshake.
#define NA_SAFEPOINT_PENDING (gc.debt >= gc.poll_at || tasks.first || files.pending || (gc.mark_generation && gc.handshake))

void na_safepoint(void) {
    if (files.pending && atomic_load_explicit(&files.available,memory_order_acquire)) resume_file_tasks(false);
    if (tasks.first && ++tasks.slice >= 64) {
        TaskFiber *current=tasks.active;
        tasks.last->next_ready=current;
        tasks.last=current;
        transfer_task(false);
    }
    bool handshake = gc.mark_generation && gc.handshake;
    if (!handshake && gc.debt < gc.poll_at) return;
    int phase = gc.phase;
    if (!handshake && phase == IDLE) {
        gc.poll_at = gc.threshold;
        if (gc.debt < gc.threshold) return;
        if (gc.first_collection != FIRST_AUTO) {
            bool major = gc.first_collection == FIRST_MAJOR;
            gc.first_collection = FIRST_AUTO;
            na_collect(major);
            return;
        }
    }
    if (!handshake && phase != IDLE && gc.debt < gc.assist_at) return;
    uint64_t start = clock_ns(CLOCK_MONOTONIC);
    uint64_t cpu_start = gc.verbose ? clock_ns(CLOCK_THREAD_CPUTIME_ID) : 0;
    if (!handshake && phase != IDLE) {
        gc.assist_at = gc.debt + 8 * 1024;
        gc.poll_at = gc.assist_at < gc.threshold ? gc.assist_at : gc.threshold;
        // Sweeps own the allocation lock. Marking owns the collector lock before any edge lock.
        pthread_mutex_t *lock = phase == SWEEP ? &gc.allocation : &gc.lock;
        if (pthread_mutex_trylock(lock) != 0) return;
        const char *path = "assist-phase-changed";
        for (unsigned i = 0; i < 16 && gc.phase == phase; i++) {
            if (phase == SWEEP) {
                path = "sweep-assist";
                sweep_page();
            } else if (gc.gray || gc.snapshot_count) {
                path = "mark-assist";
                mark_slice(false);
            } else {
                if (!i) path = "mark-assist-handshake";
                gc.handshake = true;
                break;
            }
            if (clock_ns(CLOCK_MONOTONIC) - start >= UINT64_C(16000)) break;
        }
        pthread_mutex_unlock(lock);
        record_pause(start, cpu_start, false, path);
        return;
    }
    if (pthread_mutex_trylock(&gc.lock) != 0) return;
    bool minor = false;
    const char *path = "safepoint-no-work";
    if (gc.phase == IDLE && gc.debt >= gc.threshold) {
        size_t task_roots = tasks.count;
        // For a large queue, only young handles and the suffix with started tasks need a nursery scan.
        if (tasks.count > 256 && gc.nursery_objects < tasks.count - tasks.frame_root_count)
            task_roots = gc.nursery_objects + tasks.frame_root_count;
        // A long interval without a safepoint or a large live pointer array can overwhelm a minor pause.
        if (gc.major_debt >= gc.major_target || gc.debt > gc.threshold * 2 ||
            (task_roots > 32768 || gc.root_slots - gc.tenured_root_slots > 32768 - task_roots) ||
            gc.nursery_edges > 16384 || gc.nursery_objects > 16384 || gc.remembered_work > 16384) {
            path = "safepoint-major-start";
            begin_collection(true, 0);
        } else {
            // Reserve time for the snapshot and operating-system scheduling.
            minor = begin_collection(false, start + UINT64_C(150000));
            path = minor ? "safepoint-minor" : "minor-to-major";
            if (!minor) {
                gc.stats.escalated_minor_cycles++;
                begin_collection(true, 0);
            }
        }
    } else if (gc.phase == MARK && gc.handshake) {
        path = "safepoint-mark-handshake";
        finish_mark(true);
    }
    record_pause(start, cpu_start, minor, path);
    pthread_mutex_unlock(&gc.lock);
}

void na_request_major(void) {
    uint64_t start = clock_ns(CLOCK_MONOTONIC);
    uint64_t cpu_start = gc.verbose ? clock_ns(CLOCK_THREAD_CPUTIME_ID) : 0;
    pthread_mutex_lock(&gc.lock);
    bool idle = gc.phase == IDLE;
    if (idle) begin_collection(true, 0);
    record_pause(start, cpu_start, false, idle ? "request-major-start" : "request-already-active");
    pthread_mutex_unlock(&gc.lock);
}

void na_gc_threshold(size_t bytes) {
    if (!bytes || bytes > SIZE_MAX / 4) na_fail("invalid GC threshold");
    pthread_mutex_lock(&gc.lock);
    gc.threshold = bytes;
    gc.poll_at = gc.phase != IDLE && gc.assist_at < bytes ? gc.assist_at : bytes;
    gc.major_target = gc.stats.bytes > bytes * 4 ? gc.stats.bytes : bytes * 4;
    pthread_mutex_unlock(&gc.lock);
}

void na_collect(bool major) {
    uint64_t requested = clock_ns(CLOCK_MONOTONIC);
    pthread_mutex_lock(&gc.lock);
    // Only this application thread mutates fields. It stays here until the worker is idle.
    gc.mutator_stopped = true;
    bool rescan_roots = gc.phase == MARK;
    // An earlier asynchronous cycle still needs the roots as they stand at this call.
    if (rescan_roots && (gc.root_slots > 256 || tasks.count > 256)) {
        gc.frozen_roots_pending = true;
        gc.handshake = false;
        pthread_cond_signal(&gc.changed);
        rescan_roots = false;
    }
    bool started = false;
    for (;;) {
        while (gc.phase != IDLE) {
            if (gc.phase == MARK && !gc.gray && !gc.snapshot_count && !gc.frozen_roots_pending) {
                uint64_t start = clock_ns(CLOCK_MONOTONIC);
                uint64_t cpu_start = gc.verbose ? clock_ns(CLOCK_THREAD_CPUTIME_ID) : 0;
                finish_mark(rescan_roots);
                record_pause(start, cpu_start, false, rescan_roots ? "collect-mark-finish-rescan" : "collect-mark-finish");
                rescan_roots = false;
            } else pthread_cond_wait(&gc.changed, &gc.lock);
        }
        if (started) break;
        uint64_t start = clock_ns(CLOCK_MONOTONIC);
        uint64_t cpu_start = gc.verbose ? clock_ns(CLOCK_THREAD_CPUTIME_ID) : 0;
        begin_collection(major, 0);
        record_pause(start, cpu_start, !major, major ? "collect-major-start" : "collect-minor");
        started = true;
    }
    uint64_t elapsed = clock_ns(CLOCK_MONOTONIC) - requested;
    if (elapsed > gc.stats.max_forced_collect_ns) gc.stats.max_forced_collect_ns = elapsed;
    gc.mutator_stopped = false;
    pthread_mutex_unlock(&gc.lock);
}

size_t na_string_pool_capacity(void) { return gc.string_pool_capacity; }

NaStats na_stats(void) {
    pthread_mutex_lock(&gc.lock);
    NaStats stats = gc.stats;
    pthread_mutex_unlock(&gc.lock);
    return stats;
}

void na_shutdown(void) {
    if (!gc.running) return;
    // A file worker owns ordinary memory and file descriptors only. Join it before
    // releasing the suspended stack or unloading code from an embedded library.
    for (TaskFiber *f=tasks.all; f; f=f->next) if (f->io) {
#ifdef _WIN32
        atomic_store(&f->io->cancelled,true);
#else
        pthread_cancel(f->io->thread);
#endif
    }
    for (TaskFiber *f=tasks.all; f; f=f->next) if (f->io) {
        FileWork *work=f->io;
#ifdef _WIN32
        // A cancellation may race with the worker entering its next blocking OS call.
        HANDLE worker=pthread_gethandle(work->thread);
        while (WaitForSingleObject(worker,0)==WAIT_TIMEOUT) {
            CancelSynchronousIo(worker);
            if (WaitForSingleObject(worker,10)!=WAIT_TIMEOUT) break;
        }
#endif
        pthread_join(work->thread,NULL);
        if (work->fd>=0) close(work->fd);
        free(work->path);
        free(work->bytes);
        free(work);
        f->io=NULL;
    }
    files.pending=0;
    files.completed=NULL;
    atomic_store(&files.available,false);
    pthread_mutex_lock(&gc.lock);
    gc.stopping = true;
    pthread_cond_signal(&gc.changed);
    pthread_mutex_unlock(&gc.lock);
    pthread_join(gc.worker, NULL);
    while (tasks.all) {
        TaskFiber *f=tasks.all;
        tasks.all=f->next;
#ifdef _WIN32
        if (f->stack) DeleteFiber(f->stack);
#else
        if (f->stack) munmap(f->stack,f->stack_size);
#endif
        free(f);
    }
    free(tasks.handles);
    free(tasks.parked_roots);
    memset(&tasks,0,sizeof tasks);
    for (size_t i = 0; i < 128; i++) pthread_mutex_destroy(&gc.edges[i]);
    while (gc.pages) {
        Page *p = gc.pages;
        uint64_t occupied = p->occupied;
        while (occupied) {
            unsigned slot = (unsigned)__builtin_ctzll(occupied);
            occupied &= occupied - 1;
            release((NaObj *)((char *)p->storage + slot * p->stride));
        }
    }
    gc.sweep_page = NULL;
    gc.young = NULL;
    gc.frames = NULL;
    gc.locals = NULL;
    free(gc.snapshot);
    gc.snapshot = NULL;
    gc.root_slots = gc.tenured_root_slots = gc.snapshot_count = gc.snapshot_capacity = gc.snapshot_task_count = 0;
    gc.gray = gc.gray_tail = NULL;
    gc.remembered = NULL;
    gc.running = false;
    for (size_t i = 0; i < tokens.capacity; i++) {
        TypeToken *t = tokens.table[i];
        while (t) { TypeToken *next = t->next; free(t); t = next; }
    }
    free(tokens.table);
    free(tokens.by_id);
    tokens.by_id = tokens.table = NULL;
    tokens.capacity = tokens.length = 0;
    if (gc.verbose) fprintf(stderr,
        "Naviary GC: minor=%zu major=%zu peak_bytes=%zu live_bytes=%zu max_pause_us=%.1f max_minor_us=%.1f max_major_pause_us=%.1f max_heap_wait_us=%.1f max_pause_cpu_us=%.1f cpu_at_worst_pause_us=%.1f max_mark_start_us=%.3f max_mark_end_us=%.3f cpu_at_worst_mark_start_us=%.3f cpu_at_worst_mark_end_us=%.3f wall_at_max_pause_cpu_us=%.3f path_at_max_pause_cpu=%s path_at_max_pause=%s max_escalation_cpu_us=%.3f wall_at_max_escalation_cpu_us=%.3f before_major_wall_us=%.3f before_major_cpu_us=%.3f minor_deadline_site=%s escalated_minor=%zu major_in_progress=%d\n",
        gc.stats.minor_cycles, gc.stats.major_cycles, gc.stats.peak_bytes, gc.stats.bytes,
        gc.stats.max_pause_ns / 1000., gc.stats.max_minor_ns / 1000., gc.stats.max_major_pause_ns / 1000., gc.stats.max_heap_wait_ns / 1000.,
        gc.stats.max_pause_cpu_ns / 1000., gc.stats.cpu_at_worst_pause_ns / 1000.,
        gc.stats.max_mark_start_ns / 1000., gc.stats.max_mark_end_ns / 1000.,
        gc.cpu_at_worst_mark_start_ns / 1000., gc.cpu_at_worst_mark_end_ns / 1000.,
        gc.wall_at_max_pause_cpu_ns / 1000., gc.path_at_max_pause_cpu ? gc.path_at_max_pause_cpu : "none",
        gc.path_at_max_pause ? gc.path_at_max_pause : "none",
        gc.slowest_escalation.cpu_ns / 1000., gc.slowest_escalation.wall_ns / 1000.,
        gc.slowest_escalation.before_major_ns / 1000., gc.slowest_escalation.before_major_cpu_ns / 1000.,
        gc.slowest_escalation.site ? gc.slowest_escalation.site : "none",
        gc.stats.escalated_minor_cycles, gc.phase != IDLE);
}

// Only the mutator starts a cycle; an idle worker cannot access the heap.
static bool lock_allocation(void) {
    if (gc.phase != SWEEP) return false;
    mutator_lock(&gc.allocation);
    return true;
}

static NaObj *require_kind(NaValue v, enum Kind kind) {
    if (v.tag != NA_REF || v.as.p->kind != kind) na_fail("unexpected value type");
    return v.as.p;
}

static const char *string_bytes(NaValue v) { return require_kind(v, STRING)->data.bytes; }

const char *na_string_cstr(NaValue value) {
    NaObj *obj = require_kind(value, STRING);
    if (memchr(obj->data.bytes, 0, obj->length)) na_fail("embedded NUL cannot cross the C string ABI");
    return obj->data.bytes;
}

NaValue na_string_from_c(const char *text) {
    if (!text) na_fail("C returned a null string");
    return na_string(text, strlen(text));
}

char *na_string_copy_c(NaValue value) {
    char *copy = strdup(na_string_cstr(value));
    if (!copy) na_fail("out of memory");
    return copy;
}

static unsigned utf8_read(const unsigned char *s, size_t n, uint32_t *codepoint) {
    if (!n) return 0;
    if (s[0] < 0x80) { *codepoint = s[0]; return 1; }
    unsigned count = s[0] >= 0xc2 && s[0] <= 0xdf ? 2 :
        s[0] >= 0xe0 && s[0] <= 0xef ? 3 : s[0] >= 0xf0 && s[0] <= 0xf4 ? 4 : 0;
    if (!count || count > n) return 0;
    uint32_t ch = s[0] & (0x7fU >> count);
    for (unsigned i = 1; i < count; i++) {
        if ((s[i] & 0xc0) != 0x80) return 0;
        ch = (ch << 6) | (s[i] & 0x3f);
    }
    if ((count == 3 && ch < 0x800) || (count == 4 && ch < 0x10000) ||
        ch > 0x10ffff || (ch >= 0xd800 && ch <= 0xdfff)) return 0;
    *codepoint = ch;
    return count;
}

static NaValue string_from_utf8(const char *bytes, size_t length) {
    size_t scalars = 0;
    for (size_t i = 0; i < length;) {
        size_t start = i;
        while (length - i >= sizeof(uint64_t)) {
            uint64_t word;
            memcpy(&word, bytes + i, sizeof word);
            if (word & UINT64_C(0x8080808080808080)) break;
            i += sizeof word;
        }
        while (i < length && (unsigned char)bytes[i] < 0x80) i++;
        scalars += i - start;
        while (i < length && (unsigned char)bytes[i] >= 0x80) {
            uint32_t cp;
            unsigned width = utf8_read((const unsigned char *)bytes + i, length - i, &cp);
            if (!width) return na_nil();
            i += width;
            scalars++;
        }
    }
    size_t size = storage_size(length, 1, 1);
    bool locked = lock_allocation();
    NaObj *obj = allocate(STRING, size);
    char *data = obj->data.bytes;
    obj->capacity = scalars;
    if (locked) pthread_mutex_unlock(&gc.allocation);
    if (length) memcpy(data, bytes, length);
    data[length] = 0;
    return (NaValue){NA_REF, {.p = obj}};
}

NaValue na_string(const char *bytes, size_t length) {
    NaValue result = string_from_utf8(bytes, length);
    if (result.tag == NA_NIL) na_fail("invalid UTF-8 string");
    return result;
}

static NaValue allocate_instance(const NaMethod *vtable, size_t nmethods, size_t nfields, const NaType *type, const NaValue *values) {
    bool locked = lock_allocation();
    NaObj *obj = allocate(OBJECT, storage_size(nfields, sizeof(NaValue), 0));
    obj->length = nfields;
    gc.nursery_edges += nfields;
    obj->data.type = type;
    NaValue *fields = (NaValue *)(obj + 1);
    if (values) {
        memcpy(fields, values, nfields * sizeof(NaValue));
        if (gc.mark_generation != 0)
            for (size_t i = 0; i < nfields; i++) publish_edge(values[i]);
    } else memset(fields, 0, nfields * sizeof(NaValue));
    obj->vtable = vtable;
    obj->nmethods = nmethods;
    if (locked) pthread_mutex_unlock(&gc.allocation);
    return (NaValue){NA_REF, {.p = obj}};
}

NaValue na_closure(const NaMethod *entry, const NaValue *captures, size_t count) {
    return allocate_instance(entry, 1, count, NULL, captures);
}

NaValue na_invoke(NaValue closure, const NaValue *args) {
    return na_method(closure, 0)(closure, args);
}

NaValue na_instance(const NaMethod *vtable, size_t nmethods, const NaType *type, const NaValue *values) {
    if (values && type->references) {
        storage_size(type->nfields, sizeof *values, sizeof(NaObj));
        for (size_t i = 0; i < type->nfields; i++) {
            if (!(type->references[i / 64] & (UINT64_C(1) << (i % 64))) && values[i].tag == NA_REF)
                na_fail("reference assigned to a scalar field");
        }
    }
    return allocate_instance(vtable, nmethods, type->nfields, type, values);
}

NaValue na_object(const NaMethod *vtable, size_t nmethods, size_t nfields) {
    return allocate_instance(vtable, nmethods, nfields, NULL, NULL);
}

NaMethod na_method(NaValue self, size_t slot) {
    NaObj *obj = require_kind(self, OBJECT);
    if (slot >= obj->nmethods || !obj->vtable[slot]) na_fail("method has no implementation");
    return obj->vtable[slot];
}

const NaType *na_class_of(NaValue self) {
    return self.tag == NA_REF && self.as.p->kind == OBJECT ? self.as.p->data.type : NULL;
}

NaValue na_typed_field(NaValue self, size_t index) {
    if (self.tag != NA_REF) na_fail("unexpected value type");
    return ((NaValue *)(self.as.p + 1))[index];
}

NaValue na_field(NaValue self, size_t index) {
    NaObj *obj = require_kind(self, OBJECT);
    if (index >= obj->length) na_fail("invalid field");
    return na_typed_field(self, index);
}

NaValue na_typed_field_length(NaValue self, size_t index) {
    if (self.tag != NA_REF) na_fail("unexpected value type");
    NaObj *obj = self.as.p;
    if (index < UINT16_MAX && obj->cached_field == index + 1) return na_int(obj->cached_length);
    NaValue field = ((NaValue *)(obj + 1))[index];
    NaValue length = na_length(field);
    // Only the mutator uses this cache. Keep its first string through reads of other fields.
    if (!obj->cached_field && field.as.p->kind == STRING && index < UINT16_MAX &&
            (uint64_t)length.as.i <= UINT32_MAX) {
        obj->cached_length = (uint32_t)length.as.i;
        obj->cached_field = (uint16_t)(index + 1);
    }
    return length;
}

NaValue na_field_length(NaValue self, size_t index) {
    NaObj *obj = require_kind(self, OBJECT);
    if (index >= obj->length) na_fail("invalid field");
    return na_typed_field_length(self, index);
}

NaValue na_typed_set_field(NaValue self, size_t index, NaValue value, bool traced) {
    if (self.tag != NA_REF) na_fail("unexpected value type");
    NaObj *obj = self.as.p;
    if (traced && index < UINT16_MAX && obj->cached_field == index + 1) {
        if (value.tag == NA_REF && value.as.p->kind == STRING && value.as.p->capacity <= UINT32_MAX)
            obj->cached_length = (uint32_t)value.as.p->capacity;
        else obj->cached_field = 0;
    }
    NaValue *slot = &((NaValue *)(obj + 1))[index];
    if (!traced && value.tag == NA_REF) na_fail("reference assigned to a scalar field");
    // Keep plain stores inline. Marking can race the marker even when a reference is removed.
    if (traced && (gc.mark_generation || (value.tag == NA_REF &&
            obj->generation != gc.generation && value.as.p->generation == gc.generation)))
        store_edge(obj, index, slot, value);
    else *slot = value;
    return na_nil();
}

NaValue na_set_field(NaValue self, size_t index, NaValue value) {
    NaObj *obj = require_kind(self, OBJECT);
    if (index >= obj->length) na_fail("invalid field");
    const NaType *type = obj->data.type;
    bool traced = !type || !type->references || (type->references[index / 64] & (UINT64_C(1) << (index % 64)));
    return na_typed_set_field(self, index, value, traced);
}

NaValue na_array_slice(NaValue array, size_t first, size_t last) {
    NaObj *obj = require_kind(array, ARRAY);
    if (first > last || last > obj->length) na_fail("invalid array slice");
    size_t count = last - first;
    NaValue result = na_array(NULL, count);
    if (!count) return result;
    NaObj *copy = result.as.p;
    memcpy(copy->data.elements, obj->data.elements + first, count * sizeof(NaPayload));
    memcpy(copy->element_tags, obj->element_tags + first, count);
    if (!atomic_load_explicit(&obj->collection_has_refs, memory_order_relaxed)) return result;
    const uint8_t *first_ref = memchr(copy->element_tags, NA_REF, count);
    if (!first_ref) return result;
    atomic_store_explicit(&copy->collection_has_refs, true, memory_order_relaxed);
    if (gc.mark_generation != 0) {
        for (size_t i = (size_t)(first_ref - copy->element_tags); i < count; i++)
            if (copy->element_tags[i] == NA_REF) publish_edge((NaValue){NA_REF, copy->data.elements[i]});
    }
    return result;
}

NaValue na_array(const NaValue *items, size_t count) {
    size_t bytes = storage_size(count, sizeof(NaPayload) + 1, 0);
    NaPayload *copy = count ? malloc(bytes) : NULL;
    if (count && !copy) na_fail("out of memory");
    uint8_t *tags = count ? (uint8_t *)(copy + count) : NULL;
    bool references = false;
    if (items) {
        for (size_t i = 0; i < count; i++) {
            if ((uint64_t)items[i].tag > NA_REF) na_fail("invalid value tag");
            references |= items[i].tag == NA_REF;
            tags[i] = (uint8_t)items[i].tag;
            copy[i] = items[i].as;
        }
    } else if (count) memset(copy, 0, bytes);
    bool locked = lock_allocation();
    NaObj *obj = allocate(ARRAY, 0);
    atomic_init(&obj->collection_has_refs, references);
    obj->length = count;
    obj->capacity = count;
    gc.nursery_edges += count;
    obj->data.elements = copy;
    obj->element_tags = tags;
    account(bytes);
    if (items && gc.mark_generation != 0) {
        for (size_t i = 0; i < count; i++) publish_edge(items[i]);
    }
    if (locked) pthread_mutex_unlock(&gc.allocation);
    return (NaValue){NA_REF, {.p = obj}};
}

NaValue na_append(NaValue array, NaValue value) {
    NaObj *obj = require_kind(array, ARRAY);
    publish_edge(value);
    size_t length = atomic_load_explicit(&obj->length, memory_order_relaxed);
    bool grow = length == obj->capacity;
    // Readers acquire the published length. Only replacement of the backing storage needs exclusion.
    pthread_mutex_t *edge = grow && gc.mark_generation != 0 ? edges_of(obj) : NULL;
    if (edge) mutator_lock(edge);
    bool locked = grow && lock_allocation();
    if (grow) {
        size_t cap = obj->capacity ? storage_size(obj->capacity, 2, 0) : 4;
        NaPayload *data = realloc(obj->data.elements, storage_size(cap, sizeof(NaPayload) + 1, 0));
        if (!data) na_fail("out of memory");
        uint8_t *tags = (uint8_t *)(data + cap);
        if (length) memmove(tags, data + obj->capacity, length);
        account((cap - obj->capacity) * (sizeof(NaPayload) + 1));
        obj->data.elements = data;
        obj->element_tags = tags;
        obj->capacity = cap;
    }
    if (obj->generation == gc.generation) gc.nursery_edges++;
    if ((uint64_t)value.tag > NA_REF) na_fail("invalid value tag");
    if (value.tag == NA_REF && !atomic_load_explicit(&obj->collection_has_refs, memory_order_relaxed))
        atomic_store_explicit(&obj->collection_has_refs, true, memory_order_relaxed);
    obj->element_tags[length] = (uint8_t)value.tag;
    obj->data.elements[length] = value.as;
    atomic_store_explicit(&obj->length, length + 1, memory_order_release);
    remember_edge(obj, length, value);
    if (locked) pthread_mutex_unlock(&gc.allocation);
    if (edge) pthread_mutex_unlock(edge);
    return na_nil();
}

NaValue na_spread_arguments(NaValue array, size_t fixed, bool variadic) {
    NaObj *values = require_kind(array, ARRAY);
    size_t length = values->length;
    if (length < fixed || (!variadic && length != fixed)) na_fail("incorrect number of spread arguments");
    if (!variadic) return na_nil();
    return na_array_slice(array, fixed, length);
}

NaValue na_extend(NaValue array, NaValue values) {
    int64_t length = na_length(values).as.i;
    for (int64_t i = 0; i < length; ++i) na_append(array, na_index(values, na_int(i)));
    return array;
}

size_t na_record_id(NaValue value) {
    return value.tag == NA_REF && value.as.p->kind == MAP ? value.as.p->record_shape : SIZE_MAX;
}

NaValue na_record(size_t shape) {
    bool locked = lock_allocation();
    NaObj *obj = allocate(MAP, 0);
    atomic_init(&obj->collection_has_refs, false);
    obj->record_shape = shape;
    if (locked) pthread_mutex_unlock(&gc.allocation);
    return (NaValue){NA_REF, {.p = obj}};
}

NaValue na_map(void) { return na_record(SIZE_MAX); }

NaValue na_set(void) {
    bool locked = lock_allocation();
    NaObj *obj = allocate(SET, 0);
    atomic_init(&obj->collection_has_refs, false);
    if (locked) pthread_mutex_unlock(&gc.allocation);
    return (NaValue){NA_REF, {.p = obj}};
}

NaValue na_range(NaValue start, NaValue end, bool inclusive) {
    if (start.tag != NA_INT || end.tag != NA_INT) na_fail("invalid range endpoints");
    uint64_t n = end.as.i < start.as.i ? 0 : (uint64_t)end.as.i - (uint64_t)start.as.i;
    if (n > INTPTR_MAX || (inclusive && n == INTPTR_MAX)) na_fail("range length exceeds int");
    if (inclusive && end.as.i >= start.as.i) n++;
    bool locked = lock_allocation();
    NaObj *obj = allocate(RANGE, 0);
    obj->data.start = start.as.i;
    obj->length = (size_t)n;
    if (locked) pthread_mutex_unlock(&gc.allocation);
    return (NaValue){NA_REF, {.p = obj}};
}

NaValue na_length(NaValue value) {
    if (value.tag != NA_REF) na_fail("expected a collection");
    NaObj *obj = value.as.p;
    switch (obj->kind) {
    case STRING: return na_int((int64_t)obj->capacity);
    case MAP: case SET: case ARRAY: case RANGE: return na_int((int64_t)obj->length);
    default: na_fail("expected a collection");
    }
}

static double number(NaValue v) {
    if (v.tag == NA_INT) return (double)v.as.i;
    if (v.tag == NA_FLOAT) return v.as.f;
    na_fail("expected a number");
}

bool na_equal(NaValue a, NaValue b) {
    if (a.tag != b.tag) {
        if ((a.tag == NA_INT && b.tag == NA_FLOAT) || (a.tag == NA_FLOAT && b.tag == NA_INT)) {
            double f = a.tag == NA_FLOAT ? a.as.f : b.as.f;
            int64_t i = a.tag == NA_INT ? a.as.i : b.as.i;
            return f >= -0x1p63 && f < 0x1p63 && trunc(f) == f && (int64_t)f == i;
        }
        return false;
    }
    switch (a.tag) {
    case NA_NIL: return true;
    case NA_INT: case NA_BOOL: return a.as.i == b.as.i;
    case NA_FLOAT: return a.as.f == b.as.f;
    case NA_REF:
        if (a.as.p == b.as.p) return true;
        return a.as.p->kind == STRING && b.as.p->kind == STRING &&
            a.as.p->length == b.as.p->length && !memcmp(a.as.p->data.bytes, b.as.p->data.bytes, a.as.p->length);
    default: na_fail("invalid value tag");
    }
}

static uint64_t hash_key(NaValue key) {
    uint64_t h = 0;
    if (key.tag == NA_REF && key.as.p->kind == STRING) {
        const unsigned char *s = (const unsigned char *)key.as.p->data.bytes;
        h = UINT64_C(14695981039346656037);
        for (size_t i = 0; i < key.as.p->length; i++)
            h = (h ^ s[i]) * UINT64_C(1099511628211);
    } else {
        if (key.tag == NA_FLOAT) {
            if (isnan(key.as.f)) na_fail("NaN cannot be a map key");
            if (key.as.f >= -0x1p63 && key.as.f < 0x1p63 && trunc(key.as.f) == key.as.f)
                h = (uint64_t)(int64_t)key.as.f;
            else memcpy(&h, &key.as.f, sizeof h);
        } else if (key.tag == NA_REF) h = (uintptr_t)key.as.p;
        else if (key.tag != NA_NIL) h = (uint64_t)key.as.i;
        h ^= h >> 30;
        h *= UINT64_C(0xbf58476d1ce4e5b9);
        h ^= h >> 27;
        h *= UINT64_C(0x94d049bb133111eb);
        h ^= h >> 31;
    }
    return h ? h : UINT64_MAX;
}

static Entry *probe(Entry *table, size_t capacity, uint64_t hash, NaValue key) {
    if (!capacity) return NULL;
    size_t index = hash & (capacity - 1);
    while (table[index].hash && (table[index].hash != hash || !na_equal((NaValue){table[index].key_tag, table[index].key}, key)))
        index = (index + 1) & (capacity - 1);
    return &table[index];
}

NaValue na_typed_array_at(NaValue container, NaValue key) {
    NaObj *obj = require_kind(container, ARRAY);
    size_t length = atomic_load_explicit(&obj->length, memory_order_relaxed);
    if (key.tag != NA_INT || key.as.i < 0 || (uint64_t)key.as.i >= length) na_fail("index out of bounds");
    size_t i = (size_t)key.as.i;
    return (NaValue){obj->element_tags[i], obj->data.elements[i]};
}

NaValue na_index(NaValue container, NaValue key) {
    if (container.tag != NA_REF) na_fail("value cannot be indexed");
    NaObj *obj = container.as.p;
    if (obj->kind == MAP) {
        Entry *entry = probe(obj->data.entries, obj->capacity, hash_key(key), key);
        return entry && entry->hash ? (NaValue){entry->value_tag, entry->value} : na_nil();
    }
    if (key.tag != NA_INT || key.as.i < 0 || key.as.i >= na_length(container).as.i)
        na_fail("index out of bounds");
    size_t i = (size_t)key.as.i;
    if (obj->kind == ARRAY) return (NaValue){obj->element_tags[i], obj->data.elements[i]};
    if (obj->kind == RANGE) return na_int(obj->data.start + key.as.i);
    if (obj->kind == STRING) {
        if (obj->capacity == 1) return container;
        const char *s = obj->data.bytes;
        if (obj->capacity == obj->length) return na_string(s + i, 1);
        size_t index = 0, offset = 0;
        if (obj->capacity - i < i) { index = obj->capacity; offset = obj->length; }
        // The input has already been validated. Start at the nearest known scalar boundary.
        bool cached = !atomic_exchange_explicit(&obj->state->string_cursor_busy, true, memory_order_acquire);
        if (cached) {
            size_t saved = obj->state->string_index;
            if ((saved < i ? i - saved : saved - i) < (index < i ? i - index : index - i)) {
                index = saved;
                offset = obj->state->string_offset;
            }
        }
        // A lead byte counts one scalar. Skip full words for distant forward and backward seeks.
        while ((index < i ? i - index : index - i) >= 32) {
            bool forward = index < i;
            size_t block = forward ? offset : offset - 32;
            unsigned starts = 32;
            for (size_t j = 0; j < 32; j += sizeof(uint64_t)) {
                uint64_t word;
                memcpy(&word, s + block + j, sizeof word);
                starts -= (unsigned)__builtin_popcountll(word & ~(word << 1) & UINT64_C(0x8080808080808080));
            }
            index = forward ? index + starts : index - starts;
            offset = forward ? block + 32 : block;
            while (((unsigned char)s[offset] & 0xc0) == 0x80) offset++;
        }
        while (index < i) {
            unsigned lead = (unsigned char)s[offset];
            offset += 1 + (lead >= 0xc0) + (lead >= 0xe0) + (lead >= 0xf0);
            index++;
        }
        while (index > i) {
            do { offset--; } while (((unsigned char)s[offset] & 0xc0) == 0x80);
            index--;
        }
        unsigned lead = (unsigned char)s[offset];
        size_t width = 1 + (lead >= 0xc0) + (lead >= 0xe0) + (lead >= 0xf0);
        if (cached) {
            obj->state->string_index = i;
            obj->state->string_offset = offset;
            atomic_store_explicit(&obj->state->string_cursor_busy, false, memory_order_release);
        }
        return na_string(s + offset, width);
    }
    na_fail("value cannot be indexed");
}

NaValue na_set_index(NaValue container, NaValue key, NaValue value) {
    if (container.tag != NA_REF) na_fail("expected an array, map or set");
    NaObj *obj = container.as.p;
    if (obj->kind == ARRAY) {
        if (key.tag != NA_INT || key.as.i < 0 || (uint64_t)key.as.i >= obj->length)
            na_fail("index out of bounds");
        size_t index = (size_t)key.as.i;
        store_edge(obj, index, NULL, value);
        return na_nil();
    }
    bool marking = gc.mark_generation != 0;
    if (marking) mutator_lock(&gc.lock);
    bool locked = lock_allocation();
    size_t index;
    if (obj->kind == MAP || obj->kind == SET) {
        if ((uint64_t)key.tag > NA_REF || (uint64_t)value.tag > NA_REF) na_fail("invalid value tag");
        uint64_t hash = hash_key(key);
        Entry *entry = probe(obj->data.entries, obj->capacity, hash, key);
        if (!entry || (!entry->hash && obj->length + 1 > obj->capacity - obj->capacity / 4)) {
            size_t cap = obj->capacity ? storage_size(obj->capacity, 2, 0) : 8;
            Entry *table = calloc(cap, sizeof(Entry));
            if (!table) na_fail("out of memory");
            for (size_t i = 0; i < obj->capacity; i++) {
                Entry e = obj->data.entries[i];
                if (e.hash) *probe(table, cap, e.hash, (NaValue){e.key_tag, e.key}) = e;
            }
            account(storage_size(cap - obj->capacity, sizeof(Entry), 0));
            free(obj->data.entries);
            obj->data.entries = table;
            obj->capacity = cap;
            if (obj->state->remembered_epoch == gc.remembered_epoch && cap > 64) {
                size_t words = 1 + (cap - 1) / 4096;
                uint64_t *cards = realloc(obj->state->dirty_cards, words * sizeof *cards);
                if (!cards) na_fail("out of memory");
                obj->state->dirty_cards = cards;
                obj->state->card_words = words;
                memset(cards, 0xff, words * sizeof *cards);
                gc.remembered_work += cap;
            }
            // Rehashing can move unvisited keys behind the concurrent marker's cursor.
            obj->state->cursor = 0;
            entry = probe(table, cap, hash, key);
        }
        if (!entry->hash) {
            obj->length++;
            if (obj->generation == gc.generation) gc.nursery_edges += 2;
        }
        if ((key.tag == NA_REF || value.tag == NA_REF) &&
                !atomic_load_explicit(&obj->collection_has_refs, memory_order_relaxed))
            atomic_store_explicit(&obj->collection_has_refs, true, memory_order_relaxed);
        *entry = (Entry){.hash=hash, .key=key.as, .value=value.as, .key_tag=key.tag, .value_tag=value.tag};
        index = (size_t)(entry - obj->data.entries);
        write_barrier(obj, index, key);
    } else na_fail("value cannot be updated by index");
    write_barrier(obj, index, value);
    if (locked) pthread_mutex_unlock(&gc.allocation);
    if (marking) pthread_mutex_unlock(&gc.lock);
    return na_nil();
}

NaValue na_result(bool ok, NaValue value) {
    bool locked = lock_allocation();
    NaObj *obj = allocate(RESULT, sizeof(NaValue));
    obj->nmethods = ok;
    obj->length = 1;
    obj->data.values = (NaValue *)(obj + 1);
    *obj->data.values = value;
    publish_edge(value);
    if (locked) pthread_mutex_unlock(&gc.allocation);
    return (NaValue){NA_REF, {.p = obj}};
}

bool na_is_ok(NaValue value) { return require_kind(value, RESULT)->nmethods != 0; }
NaValue na_payload(NaValue value) { return require_kind(value, RESULT)->data.values[0]; }

NaValue na_text(NaValue v) {
    char buf[96];
    int length;
    switch (v.tag) {
    case NA_NIL: return na_string("nil", 3);
    case NA_INT: length = snprintf(buf, sizeof buf, "%" PRId64, v.as.i); break;
    case NA_FLOAT: length = snprintf(buf, sizeof buf, "%.17g", v.as.f); break;
    case NA_BOOL: return v.as.i ? na_string("true", 4) : na_string("false", 5);
    case NA_REF:
        if (v.as.p->kind == STRING) return v;
        if (v.as.p->kind == RESULT) return na_string(na_is_ok(v) ? "Ok" : "Error", na_is_ok(v) ? 2 : 5);
        {
            const char *names[] = {"string", "object", "array", "Map", "Set", "Result", "range"};
            const char *name = names[v.as.p->kind];
            return na_string(name, strlen(name));
        }
    default: na_fail("invalid value tag");
    }
    return na_string(buf, (size_t)length);
}

NaValue na_print(NaValue value) {
    NaValue s = na_text(value);
#ifdef _WIN32
    HANDLE console=(HANDLE)_get_osfhandle(_fileno(stdout));
    DWORD mode;
    if (GetConsoleMode(console,&mode)) {
        const char *bytes=string_bytes(s);
        size_t length=s.as.p->length;
        WCHAR text[1024];
        DWORD written;
        for (size_t offset=0; offset<length;) {
            size_t end=length-offset<1024 ? length : offset+1024;
            while (end<length && ((unsigned char)bytes[end]&0xc0)==0x80) end--;
            int n=MultiByteToWideChar(CP_UTF8,MB_ERR_INVALID_CHARS,bytes+offset,(int)(end-offset),text,1024);
            if (!n || !WriteConsoleW(console,text,(DWORD)n,&written,NULL) || written!=(DWORD)n) na_fail("console output failed");
            offset=end;
        }
        if (!WriteConsoleW(console,L"\r\n",2,&written,NULL) || written!=2) na_fail("console output failed");
        return na_nil();
    }
#endif
    if (fwrite(string_bytes(s), 1, s.as.p->length, stdout) != s.as.p->length || putchar('\n') == EOF)
        na_fail("output failed");
    return na_nil();
}

NaValue na_unary(const char *op, NaValue value) {
    if (!strcmp(op, "!") && value.tag == NA_BOOL) return na_bool(!value.as.i);
    if (!strcmp(op, "+") && (value.tag == NA_INT || value.tag == NA_FLOAT)) return value;
    if (!strcmp(op, "-")) {
        if (value.tag == NA_INT) return na_int((int64_t)(UINT64_C(0) - (uint64_t)value.as.i));
        if (value.tag == NA_FLOAT) return na_float(-value.as.f);
    }
    if (!strcmp(op, "~") && value.tag == NA_INT) return na_int(~value.as.i);
    na_fail("invalid unary operation");
}

NaValue na_has_decorator(NaValue value, NaValue name, const NaAnnotation *annotations, size_t count) {
    NaObj *key = require_kind(name, STRING);
    const NaType *type = na_class_of(value);
    for (size_t i = 0; i < count; i++) {
        if (annotations[i].type == type && annotations[i].length == key->length &&
            !memcmp(annotations[i].name, key->data.bytes, key->length)) return na_bool(true);
    }
    return na_bool(false);
}

NaValue na_checked_cast(NaValue value, bool matches) {
    if (!matches) na_fail("invalid type cast");
    return value;
}

NaValue na_number_cast(NaValue value, int width) {
    if (width != -32 && width != -64 && width != 8 && width != 16 && width != 32 && width != 64)
        na_fail("invalid numeric width");
    if (value.tag == NA_NIL) return value;
    if (width < 0) {
        // A binary64 intermediate can round an i64 onto a binary32 midpoint.
        if (width == -32 && value.tag == NA_INT) return na_float((float)value.as.i);
        double n = number(value);
        return na_float(width == -32 ? (double)(float)n : n);
    }
    int64_t n;
    if (value.tag == NA_FLOAT) {
        double limit = ldexp(1., width - 1);
        double truncated = trunc(value.as.f);
        if (!isfinite(truncated) || truncated < -limit || truncated >= limit) na_fail("floating value exceeds integer range");
        n = (int64_t)truncated;
    } else if (value.tag == NA_INT) n = value.as.i;
    else na_fail("numeric conversion requires a number");
    switch (width) {
    case 8: return na_int((int8_t)n);
    case 16: return na_int((int16_t)n);
    case 32: return na_int((int32_t)n);
    case 64: return na_int(n);
    default: na_fail("invalid numeric width");
    }
}

NaValue na_shift_width(const char *op, NaValue a, NaValue b, unsigned width) {
    if (a.tag != NA_INT || b.tag != NA_INT || (width != 8 && width != 16 && width != 32 && width != 64))
        na_fail("invalid integer shift");
    uint64_t count = (uint64_t)b.as.i;
    if (count >= width) na_fail("shift count out of range");
    uint64_t bits = (uint64_t)a.as.i & (UINT64_MAX >> (64 - width));
    if (!strcmp(op, ">>>")) return na_int((int64_t)(bits >> count));
    return na_binary(op, a, b);
}

NaValue na_binary(const char *op, NaValue a, NaValue b) {
    if (!strcmp(op, "==")) return na_bool(na_equal(a,b));
    if (!strcmp(op, "!=")) return na_bool(!na_equal(a,b));
    if (!strcmp(op, "??")) return a.tag == NA_NIL ? b : a;
    if (a.tag == NA_BOOL && b.tag == NA_BOOL) {
        if (!strcmp(op, "&&")) return na_bool(a.as.i && b.as.i);
        if (!strcmp(op, "||")) return na_bool(a.as.i || b.as.i);
    }
    if (a.tag == NA_REF && a.as.p->kind == STRING && b.tag == NA_REF && b.as.p->kind == STRING) {
        size_t x = a.as.p->length, y = b.as.p->length;
        if (!strcmp(op, "+")) {
            if (!x) return b;
            if (!y) return a;
            size_t length = storage_size(x, 1, y);
            bool locked = lock_allocation();
            NaObj *obj = allocate(STRING, storage_size(length, 1, 1));
            obj->capacity = a.as.p->capacity + b.as.p->capacity;
            if (locked) pthread_mutex_unlock(&gc.allocation);
            memcpy(obj->data.bytes, a.as.p->data.bytes, x);
            memcpy(obj->data.bytes + x, b.as.p->data.bytes, y + 1);
            return (NaValue){NA_REF, {.p = obj}};
        }
        int cmp = memcmp(a.as.p->data.bytes, b.as.p->data.bytes, x < y ? x : y);
        if (!cmp) cmp = (x > y) - (x < y);
        if (!strcmp(op, "<")) return na_bool(cmp < 0);
        if (!strcmp(op, "<=")) return na_bool(cmp <= 0);
        if (!strcmp(op, ">")) return na_bool(cmp > 0);
        if (!strcmp(op, ">=")) return na_bool(cmp >= 0);
    }
    if (a.tag == NA_INT && b.tag == NA_INT) {
        int64_t x = a.as.i, y = b.as.i;
        uint64_t u = (uint64_t)x, v = (uint64_t)y;
        if (!strcmp(op, "<")) return na_bool(x < y);
        if (!strcmp(op, "<=")) return na_bool(x <= y);
        if (!strcmp(op, ">")) return na_bool(x > y);
        if (!strcmp(op, ">=")) return na_bool(x >= y);
        if (!strcmp(op, "+")) return na_int((int64_t)(u + v));
        if (!strcmp(op, "-")) return na_int((int64_t)(u - v));
        if (!strcmp(op, "*")) return na_int((int64_t)(u * v));
        if (!strcmp(op, "%") || !strcmp(op, "/")) {
            if (!y) na_fail("division by zero");
            if (x == INT64_MIN && y == -1) return na_int(*op == '%' ? 0 : x);
            return na_int(*op == '%' ? x % y : x / y);
        }
        if (!strcmp(op, "**")) {
            if (y < 0) na_fail("negative integer exponent");
            uint64_t n = 1;
            while (v) { if (v & 1) n *= u; u *= u; v >>= 1; }
            return na_int((int64_t)n);
        }
        if (!strcmp(op, "&")) return na_int(x & y);
        if (!strcmp(op, "|")) return na_int(x | y);
        if (!strcmp(op, "^")) return na_int(x ^ y);
        if (!strcmp(op, "<<") || !strcmp(op, ">>") || !strcmp(op, ">>>")) {
            if (v >= 64) na_fail("shift count out of range");
            if (*op == '<') return na_int((int64_t)(u << v));
            return na_int(!strcmp(op, ">>>") ? (int64_t)(u >> v) : x >> v);
        }
    }
    double x = number(a), y = number(b);
    if (!strcmp(op, "+")) return na_float(x + y);
    if (!strcmp(op, "-")) return na_float(x - y);
    if (!strcmp(op, "*")) return na_float(x * y);
    if (!strcmp(op, "/")) return na_float(x / y);
    if (!strcmp(op, "**")) return na_float(pow(x, y));
    if (!strcmp(op, "%")) return na_float(fmod(x, y));
    // Distinct integers can round to the same double beyond its exact integer range.
    if (a.tag != b.tag && x == y && fabs(x) >= 0x1p53) {
        int64_t integer = a.tag == NA_INT ? a.as.i : b.as.i;
        int order = -1;
        // INT64_MAX may round up to 2^63, which cannot be converted back to int64_t.
        if (x < 0x1p63) {
            int64_t rounded = (int64_t)x;
            order = (integer > rounded) - (integer < rounded);
        }
        x = a.tag == NA_INT ? order : -order;
        y = 0;
    }
    if (!strcmp(op, "<")) return na_bool(x < y);
    if (!strcmp(op, "<=")) return na_bool(x <= y);
    if (!strcmp(op, ">")) return na_bool(x > y);
    if (!strcmp(op, ">=")) return na_bool(x >= y);
    na_fail("unknown binary operation");
}

static size_t find_bytes(const char *s, size_t n, const char *needle, size_t m) {
    if (!m) return 0;
    if (m == 1) {
        const char *at = memchr(s, (unsigned char)needle[0], n);
        return at ? (size_t)(at - s) : SIZE_MAX;
    }
    if (n >= m) {
        for (size_t i = 0; i <= n - m; i++)
            if (s[i] == needle[0] && !memcmp(s + i, needle, m)) return i;
    }
    return SIZE_MAX;
}

static NaValue string_transform(NaValue value, const char *op) {
    const char *s = string_bytes(value);
    size_t n = value.as.p->length;
    if (!strcmp(op, "trim")) {
        size_t first = 0, last = n;
        for (unsigned side = 0; side < 2; side++) {
            while (first < last) {
                size_t at = first;
                if (side) {
                    at = last - 1;
                    while (((unsigned char)s[at] & 0xc0) == 0x80) at--;
                }
                uint32_t cp;
                unsigned width = utf8_read((const unsigned char *)s + at, last - at, &cp);
                bool space = cp == ' ' || (cp >= 9 && cp <= 13);
                if (cp >= 128) {
                    for (size_t j = 0; j < sizeof white_space / sizeof *white_space; j++) {
                        if (cp < white_space[j][0]) break;
                        if (cp <= white_space[j][1]) { space = true; break; }
                    }
                }
                if (!space) break;
                if (side) last = at;
                else first += width;
            }
        }
        return first == 0 && last == n ? value : na_string(s + first, last - first);
    }
    bool upper = !strcmp(op, "toUpper");
    unsigned first_letter = upper ? 'a' : 'A';
    bool ascii = value.as.p->capacity == n;
    size_t prefix = 0, used = 0;
    char *out = NULL;
    if (ascii) {
        while (prefix < n && (unsigned)(unsigned char)s[prefix] - first_letter >= 26) prefix++;
        if (prefix == n) return value;
        used = n;
    } else {
        const uint8_t *pages = upper ? upper_case_pages : lower_case_pages;
        size_t count = upper ? sizeof upper_case_pages : sizeof lower_case_pages;
        for (size_t i = 0; i < n;) {
            size_t start = i;
            uint32_t scalar;
            i += utf8_read((const unsigned char *)s + i, n - i, &scalar);
            uint32_t ch = scalar;
            unsigned page = scalar >> 8;
            if (page < count && pages[page])
                ch = (uint32_t)((int32_t)scalar + case_deltas[case_blocks[pages[page] - 1][scalar & 255]]);
            if (!out) {
                if (ch == scalar) continue;
                out = malloc(storage_size(value.as.p->capacity, 4, 1));
                if (!out) na_fail("out of memory");
                memcpy(out, s, start);
                used = start;
            }
            if (ch < 0x80) out[used++] = (char)ch;
            else {
                unsigned w = ch < 0x800 ? 2 : ch < 0x10000 ? 3 : 4;
                for (unsigned j = w - 1; j > 0; j--) {
                    out[used + j] = (char)(0x80 | (ch & 0x3f));
                    ch >>= 6;
                }
                out[used] = (char)((0xff << (8 - w)) | ch);
                used += w;
            }
        }
        if (!out) return value;
    }
    bool locked = lock_allocation();
    NaObj *obj = allocate(STRING, storage_size(used, 1, 1));
    obj->capacity = value.as.p->capacity;
    if (locked) pthread_mutex_unlock(&gc.allocation);
    char *data = obj->data.bytes;
    if (ascii) {
        memcpy(data, s, prefix);
        for (size_t i = prefix; i < n; i++) {
            unsigned byte = (unsigned char)s[i];
            data[i] = (char)(byte - first_letter < 26 ? byte ^ 32 : byte);
        }
    } else {
        memcpy(data, out, used);
        free(out);
    }
    data[used] = 0;
    return (NaValue){NA_REF, {.p = obj}};
}

// Tasks share the mutator. Suspended native stacks retain their own precise root frames.
static const uint64_t task_refs = 3;
static const NaType task_type = {"Task", 2, &task_refs};

static void enqueue_task(TaskFiber *fiber) {
    fiber->next_ready = NULL;
    if (tasks.last) tasks.last->next_ready = fiber;
    else tasks.first = fiber;
    tasks.last = fiber;
}

NaValue na_spawn(NaValue thunk) {
    NaValue handle = na_instance(NULL, 0, &task_type, (NaValue[]){thunk,na_nil()});
    if (thunk.tag == NA_NIL) return handle;
    if (!tasks.active) tasks.active = &tasks.main;
    TaskFiber *fiber = calloc(1, sizeof *fiber);
    if (!fiber) na_fail("out of memory creating task");
    fiber->handle = handle;
    fiber->handle.as.p->task = fiber;
    fiber->next = tasks.all;
    fiber->prev = &tasks.all;
    if (tasks.all) tasks.all->prev = &fiber->next;
    tasks.all = fiber;
    if (tasks.handles || tasks.count == 256) {
        if (tasks.count == tasks.capacity || !tasks.handles) {
            size_t capacity=storage_size(tasks.count,2,0);
            bool initialize=tasks.handles==NULL;
            uintptr_t *handles=realloc(tasks.handles,storage_size(capacity,sizeof *handles,0));
            if (!handles) na_fail("out of memory creating task");
            if (initialize) {
                size_t i=0;
                for (TaskFiber *f=fiber->next;f;f=f->next) {
                    f->handle_index=i;
                    handles[i++]=(uintptr_t)f->handle.as.p;
                }
            }
            tasks.handles=handles;
            tasks.capacity=capacity;
        }
        fiber->handle_index=tasks.count;
        tasks.handles[tasks.count]=(uintptr_t)handle.as.p;
    }
    tasks.count++;
    enqueue_task(fiber);
    return fiber->handle;
}

// A finished task can release its native stack only after another stack has resumed.
static void reap_task(void) {
    TaskFiber *fiber=tasks.retired;
    if (fiber) {
#ifdef _WIN32
        DeleteFiber(fiber->stack);
#else
        munmap(fiber->stack,fiber->stack_size);
#endif
        free(fiber);
        tasks.retired=NULL;
    }
}

#ifdef _WIN32
static VOID WINAPI task_entry(void *argument) {
    (void)argument;
#else
static void task_entry(void) {
#endif
#ifdef NAVIARY_ASAN_FIBERS
    __sanitizer_finish_switch_fiber(NULL, &tasks.switched_from->stack_bottom, &tasks.switched_from->usable_size);
#endif
    reap_task();
    TaskFiber *self=tasks.active;
    NaValue handle=self->handle;
    NaValue result=na_invoke(na_field(handle,0),NULL);
    na_set_field(handle,1,result);
    na_set_field(handle,0,na_nil());
    handle.as.p->task=NULL;
    while (self->waiters) {
        TaskFiber *next=self->waiters;
        self->waiters=next->next_waiter;
        enqueue_task(next);
    }
    if (tasks.frame_roots == self) tasks.frame_roots = self->next;
    tasks.count--;
    tasks.frame_root_count--;
    if (tasks.frame_root_count == 256 && tasks.parked_roots) {
        free(tasks.parked_roots);
        tasks.parked_roots=NULL;
        tasks.parked_capacity=tasks.parked_count=0;
        tasks.parked_state=PARKED_CHANGED;
    }
    if (tasks.handles && self->handle_index < tasks.count) {
        uintptr_t moved=tasks.handles[tasks.count];
        ((NaObj *)moved)->task->handle_index=self->handle_index;
        tasks.handles[self->handle_index]=moved;
    }
    if (tasks.handles && !tasks.count) {
        free(tasks.handles);
        tasks.handles=NULL;
        tasks.capacity=0;
    }
    *self->prev=self->next;
    if (self->next) self->next->prev=self->prev;
    transfer_task(true);
    na_fail("finished task resumed");
}

#if defined(__APPLE__) && defined(__clang__)
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
#endif
static void transfer_task(bool finished) {
    if (files.pending) resume_file_tasks(!tasks.first);
    TaskFiber *from=tasks.active, *to=tasks.first;
    if (!to) na_fail("deadlock while awaiting a task");
    tasks.first=to->next_ready;
    if (!tasks.first) tasks.last=NULL;
    to->next_ready=NULL;
    if (to==from) return; /* Its I/O could finish before the task yielded. */
#ifdef _WIN32
    bool converted=false;
    if (from==&tasks.main) {
        converted=!IsThreadAFiber();
        from->stack=converted ? ConvertThreadToFiberEx(NULL,FIBER_FLAG_FLOAT_SWITCH) : GetCurrentFiber();
        if (!from->stack) na_fail("cannot initialize main fiber");
    }
#endif
    if (to != &tasks.main && !to->stack) {
        // New tasks normally start FIFO. A different dispatch order includes the whole list.
        if (to->next == tasks.frame_roots) {
            tasks.frame_roots = to;
            tasks.frame_root_count++;
        } else {
            tasks.frame_roots = tasks.all;
            tasks.frame_root_count = tasks.count;
        }
#ifdef _WIN32
        to->stack=CreateFiberEx(0,1024*1024,FIBER_FLAG_FLOAT_SWITCH,task_entry,NULL);
        if (!to->stack) na_fail("cannot allocate task fiber");
#else
        size_t page=(size_t)sysconf(_SC_PAGESIZE);
        size_t usable=1024*1024;
        to->stack_size=usable+page;
        to->stack=mmap(NULL,to->stack_size,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANON,-1,0);
        if (to->stack==MAP_FAILED || mprotect(to->stack,page,PROT_NONE)) na_fail("cannot allocate task stack");
        if (getcontext(&to->context)) na_fail("cannot initialize task context");
        to->context.uc_stack.ss_sp=(char *)to->stack+page;
        to->context.uc_stack.ss_size=usable;
        to->context.uc_stack.ss_flags=0;
        to->context.uc_link=NULL;
#ifdef NAVIARY_ASAN_FIBERS
        to->stack_bottom=to->context.uc_stack.ss_sp;
        to->usable_size=usable;
#endif
        makecontext(&to->context,task_entry,0);
#endif
    }
    from->frames=gc.frames;
    from->locals=gc.locals;
    gc.frames=to->frames;
    gc.locals=to->locals;
    if (gc.locals && &gc.locals->frame == gc.frames) {
        gc.locals->marked_epoch = 0;
        if (gc.locals->tenured) gc.tenured_root_slots -= gc.locals->frame.count;
        gc.locals->tenured = false;
    }
    if (tasks.parked_state != PARKED_CHANGED) tasks.parked_state=PARKED_CHANGED;
    tasks.active=to;
    tasks.slice=0;
#ifdef NAVIARY_ASAN_FIBERS
    tasks.switched_from=from;
    __sanitizer_start_switch_fiber(finished ? NULL : &from->fake_stack, to->stack_bottom, to->usable_size);
#endif
#ifdef _WIN32
    if (finished) tasks.retired=from;
    SwitchToFiber(to->stack);
    if (converted && !ConvertFiberToThread()) na_fail("cannot restore main thread");
#else
    if (finished) {
        tasks.retired=from;
        setcontext(&to->context);
        na_fail("cannot resume task");
    }
    if (swapcontext(&from->context,&to->context)) na_fail("cannot switch tasks");
#endif
#ifdef NAVIARY_ASAN_FIBERS
    __sanitizer_finish_switch_fiber(from->fake_stack, &tasks.switched_from->stack_bottom, &tasks.switched_from->usable_size);
#endif
    reap_task();
}
#if defined(__APPLE__) && defined(__clang__)
#pragma clang diagnostic pop
#endif

NaValue na_await(NaValue task) {
    NaObj *obj=require_kind(task,OBJECT);
    if (obj->data.type!=&task_type) na_fail("await requires a task");
    if (obj->task) {
        TaskFiber *self=tasks.active;
        self->next_waiter=obj->task->waiters;
        obj->task->waiters=self;
        transfer_task(false);
    }
    return na_field(task,1);
}

static NaValue io_error(const char *reason) {
    return na_result(false, na_string(reason, strlen(reason)));
}

// Only the mutator changes fiber state. Workers publish finished operations without
// reading or writing any managed values, root frames, stack memory, or task handles.
static void resume_file_tasks(bool wait) {
    if (!wait && !atomic_load_explicit(&files.available,memory_order_acquire)) return;
    pthread_mutex_lock(&files.lock);
    while (wait && !files.completed) pthread_cond_wait(&files.changed,&files.lock);
    FileWork *completed=files.completed;
    files.completed=NULL;
    atomic_store_explicit(&files.available,false,memory_order_release);
    pthread_mutex_unlock(&files.lock);
    while (completed) {
        FileWork *work=completed;
        completed=work->next;
        files.pending--;
        enqueue_task(work->owner);
    }
}

static void *file_worker(void *argument) {
    FileWork *work=argument;
    int flags=work->writing ? O_WRONLY|O_CREAT|O_TRUNC : O_RDONLY;
#ifdef _WIN32
    int units=MultiByteToWideChar(CP_UTF8,MB_ERR_INVALID_CHARS,work->path,-1,NULL,0);
    wchar_t *path=units ? malloc(storage_size((size_t)units+8,sizeof *path,0)) : NULL;
    if (!units) work->error=EINVAL;
    else if (!path) work->error=ENOMEM;
    else if (!MultiByteToWideChar(CP_UTF8,MB_ERR_INVALID_CHARS,work->path,-1,path,units)) work->error=EINVAL;
    else if (atomic_load(&work->cancelled)) work->error=ECANCELED;
    else {
        for (wchar_t *ch=path; *ch; ++ch) if (*ch==L'/') *ch=L'\\';
        if (units>=MAX_PATH && path[1]==L':' && path[2]==L'\\') {
            memmove(path+4,path,(size_t)units*sizeof *path);
            memcpy(path,L"\\\\?\\",4*sizeof *path);
        } else if (units>=MAX_PATH && !wcsncmp(path,L"\\\\",2) && wcsncmp(path,L"\\\\?\\",4)) {
            memmove(path+8,path+2,(size_t)(units-2)*sizeof *path);
            memcpy(path,L"\\\\?\\UNC\\",8*sizeof *path);
        }
        work->fd=_wopen(path,flags|_O_BINARY|_O_NOINHERIT,_S_IREAD|_S_IWRITE);
        if (work->fd<0) work->error=errno;
    }
    free(path);
#else
    sigset_t pipe_signal, prior_mask, pending;
    bool pipe_pending=false;
    if (work->writing) {
        sigemptyset(&pipe_signal);
        sigaddset(&pipe_signal,SIGPIPE);
        pthread_sigmask(SIG_BLOCK,&pipe_signal,&prior_mask);
        sigpending(&pending);
        pipe_pending=sigismember(&pending,SIGPIPE)==1;
    }
    do {work->fd=open(work->path,flags|O_CLOEXEC,0666);} while (work->fd<0 && errno==EINTR);
    if (work->fd<0) work->error=errno;
#endif
    size_t written=0, capacity=0;
    char chunk[16384];
    while (!work->error) {
        ssize_t n;
#ifdef _WIN32
        if (atomic_load(&work->cancelled)) {work->error=ECANCELED; break;}
#endif
        if (work->writing) {
            if (written==work->size) break;
            size_t remaining=work->size-written;
            n=write(work->fd,work->bytes+written,remaining>INT_MAX ? INT_MAX : (unsigned)remaining);
        } else {
            n=read(work->fd,chunk,sizeof chunk);
        }
        if (n<0 && errno==EINTR) continue;
        if (n<0) {work->error=errno; break;}
        if (!n) {if (work->writing) work->error=EIO; break;}
        if (work->writing) {written+=(size_t)n; continue;}
        if ((size_t)n > SIZE_MAX - work->size) {work->error=EFBIG; break;}
        size_t required=work->size+(size_t)n;
        if (required>capacity) {
            capacity=capacity<=SIZE_MAX/2 ? capacity*2 : SIZE_MAX;
            if (capacity<required) capacity=required<sizeof chunk ? sizeof chunk : required;
            char *grown=realloc(work->bytes,capacity);
            if (!grown) {work->error=ENOMEM; break;}
            work->bytes=grown;
        }
        memcpy(work->bytes+work->size,chunk,(size_t)n);
        work->size=required;
    }
    // Preserve single ownership of the descriptor even when close is a cancellation point.
#ifndef _WIN32
    int old_state;
    pthread_setcancelstate(PTHREAD_CANCEL_DISABLE,&old_state);
#endif
    if (work->fd>=0 && close(work->fd)<0 && !work->error) work->error=errno;
    work->fd=-1;
#ifndef _WIN32
    if (work->writing) {
        if (work->error==EPIPE && !pipe_pending) {
            sigpending(&pending);
            if (sigismember(&pending,SIGPIPE)==1) {int signal; sigwait(&pipe_signal,&signal);}
        }
        pthread_sigmask(SIG_SETMASK,&prior_mask,NULL);
    }
#endif
    if (work->owner) {
        pthread_mutex_lock(&files.lock);
        work->next=files.completed;
        files.completed=work;
        atomic_store_explicit(&files.available,true,memory_order_release);
        pthread_cond_signal(&files.changed);
        pthread_mutex_unlock(&files.lock);
    }
#ifndef _WIN32
    pthread_setcancelstate(old_state,NULL);
#endif
    return NULL;
}

static NaValue file_io(NaValue filename, const NaValue *content) {
    const char *path=string_bytes(filename);
    if (memchr(path,0,filename.as.p->length)) return io_error("path contains a null byte");
    FileWork direct={.fd=-1,.path=(char *)path,.writing=content!=NULL};
    if (content) {
        direct.size=content->as.p->length;
        direct.bytes=(char *)string_bytes(*content);
    }
    FileWork *work=&direct;
    if (tasks.all) {
        work=calloc(1,sizeof *work);
        if (!work) return io_error(strerror(ENOMEM));
        work->owner=tasks.active;
        work->fd=-1;
        work->path=strdup(path);
        work->writing=direct.writing;
        work->size=direct.size;
        if (!work->path) work->error=ENOMEM;
        if (!work->error && work->size) {
            work->bytes=malloc(work->size);
            if (work->bytes) memcpy(work->bytes,direct.bytes,work->size);
            else work->error=ENOMEM;
        }
        if (!work->error) {
            int status=pthread_create(&work->thread,NULL,file_worker,work);
            if (status) work->error=status;
            else {
                work->owner->io=work;
                files.pending++;
                transfer_task(false);
                pthread_join(work->thread,NULL);
                work->owner->io=NULL;
            }
        }
    } else {
        file_worker(work);
    }
    NaValue result;
    if (work->error) result=io_error(strerror(work->error));
    else if (work->writing) result=na_result(true,na_bool(true));
    else {
        NaValue text = string_from_utf8(work->bytes, work->size);
        result = text.tag == NA_NIL ? io_error("file contains invalid UTF-8") : na_result(true, text);
    }
    if (work!=&direct || !work->writing) free(work->bytes);
    if (work!=&direct) {free(work->path); free(work);}
    return result;
}

NaValue na_builtin(const char *name, const NaValue *args, size_t argc) {
    if (argc == 1 && !strncmp(name, "record:", 7) && !strchr(name + 7, '.')) {
        // A read-only map probe compares the bytes and never retains its lookup key.
        NaObj field = {.kind=STRING, .length=strlen(name + 7), .data.bytes=(char *)(name + 7)};
        return na_index(args[0], (NaValue){NA_REF, {.p=&field}});
    }
    if (!strcmp(name, "std.bootstrap.resolvePath") && argc == 3) {
        const char *base = string_bytes(args[0]), *part = string_bytes(args[1]);
        size_t prefix = args[0].as.p->length, length = args[1].as.p->length;
        int64_t kind = args[2].as.i;
        if (!length || memchr(base, 0, prefix) || memchr(part, 0, length)) return na_string("",0);
#ifdef _WIN32
        bool separator = part[0] == '/' || part[0] == '\\';
        if (length > 1 && part[1] == ':') prefix = 0;
        else if (separator && length > 1 && (part[1] == '/' || part[1] == '\\')) prefix = 0;
        else if (separator) {
            // A rooted component retains the declaring path's drive or UNC server and share.
            if (prefix>1 && base[1]==':') prefix=2;
            else if (prefix>2 && (base[0]=='/' || base[0]=='\\') && (base[1]=='/' || base[1]=='\\')) {
                unsigned separators=0;
                for (size_t i=2; i<prefix; ++i) {
                    if ((base[i]=='/' || base[i]=='\\') && ++separators==2) {prefix=i;break;}
                }
            } else prefix=0;
            if (prefix) {++part;--length;}
        }
#else
        if (part[0] == '/') prefix = 0;
#endif
        char *joined = malloc(storage_size(prefix,1,storage_size(length,1,2)));
        if (!joined) na_fail("out of memory");
        memcpy(joined,base,prefix);
        if (prefix && base[prefix-1] != '/') joined[prefix++] = '/';
        memcpy(joined+prefix,part,length+1);
        char *resolved = NULL;
#ifdef _WIN32
        int units = MultiByteToWideChar(CP_UTF8,MB_ERR_INVALID_CHARS,joined,-1,NULL,0);
        wchar_t *path = units ? malloc(storage_size((size_t)units,sizeof *path,0)) : NULL;
        if (units && !path) na_fail("out of memory");
        if (path && MultiByteToWideChar(CP_UTF8,MB_ERR_INVALID_CHARS,joined,-1,path,units)) {
            for (wchar_t *ch=path; *ch; ++ch) if (*ch==L'/') *ch=L'\\';
            // Resolve dot components before passing the absolute path to the wide, extended-length API.
            DWORD count=GetFullPathNameW(path,0,NULL,NULL);
            wchar_t *full=count ? malloc(storage_size((size_t)count+8,sizeof *full,0)) : NULL;
            if (count && !full) na_fail("out of memory");
            DWORD written=full ? GetFullPathNameW(path,count,full+8,NULL) : 0;
            if (written && written<count) {
                wchar_t *native=full+8;
                if (!wcsncmp(native,L"\\\\",2) && wcsncmp(native,L"\\\\?\\",4)) {
                    native-=6;memcpy(native,L"\\\\?\\UNC\\",8*sizeof *native);
                } else if (native[1]==L':') {
                    native-=4;memcpy(native,L"\\\\?\\",4*sizeof *native);
                }
                HANDLE file=CreateFileW(native,FILE_READ_ATTRIBUTES,FILE_SHARE_READ|FILE_SHARE_WRITE|FILE_SHARE_DELETE,
                                        NULL,OPEN_EXISTING,FILE_FLAG_BACKUP_SEMANTICS,NULL);
                BY_HANDLE_FILE_INFORMATION info;
                if (file!=INVALID_HANDLE_VALUE && GetFileInformationByHandle(file,&info)
                    && (kind==2 || !!(info.dwFileAttributes&FILE_ATTRIBUTE_DIRECTORY)==(kind==1))) {
                    DWORD needed=GetFinalPathNameByHandleW(file,NULL,0,FILE_NAME_NORMALIZED);
                    wchar_t *target=needed ? malloc(storage_size((size_t)needed,sizeof *target,0)) : NULL;
                    if (needed && !target) na_fail("out of memory");
                    DWORD size=target ? GetFinalPathNameByHandleW(file,target,needed,FILE_NAME_NORMALIZED) : 0;
                    if (size && size<needed) {
                        wchar_t *start=target;
                        if (!wcsncmp(start,L"\\\\?\\UNC\\",8)) {start+=6;start[0]=L'\\';}
                        else if (!wcsncmp(start,L"\\\\?\\",4)) start+=4;
                        int bytes=WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,start,-1,NULL,0,NULL,NULL);
                        if (bytes) {
                            resolved=malloc((size_t)bytes);
                            if (!resolved) na_fail("out of memory");
                            if (!WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,start,-1,resolved,bytes,NULL,NULL)) {free(resolved);resolved=NULL;}
                            else for (char *ch=resolved; *ch; ++ch) if (*ch=='\\') *ch='/';
                        }
                    }
                    free(target);
                }
                if (file!=INVALID_HANDLE_VALUE) CloseHandle(file);
            }
            free(full);
        }
        free(path);
#else
        struct stat info;
        if (stat(joined,&info)==0 && (kind==2 || (kind==1 ? S_ISDIR(info.st_mode) : S_ISREG(info.st_mode))))
            resolved=realpath(joined,NULL);
#endif
        free(joined);
        NaValue result=resolved ? na_string(resolved,strlen(resolved)) : na_string("",0);
        free(resolved);
        return result;
    }
    if (!strcmp(name, "std.bootstrap.input") && argc == 0) {
        size_t used = 0, capacity = 8192;
        char *text = malloc(capacity);
        if (!text) na_fail("out of memory");
        for (;;) {
            used += fread(text + used, 1, capacity - used, stdin);
            if (ferror(stdin)) {
                free(text);
                na_fail("could not read source input");
            }
            if (feof(stdin)) break;
            if (used == capacity) {
                if (capacity > SIZE_MAX / 2) {
                    free(text);
                    na_fail("source input too large");
                }
                capacity *= 2;
                char *next = realloc(text, capacity);
                if (!next) {
                    free(text);
                    na_fail("out of memory");
                }
                text = next;
            }
        }
        NaValue input = string_from_utf8(text, used);
        free(text);
        if (input.tag == NA_NIL) {
            fputs("Naviary panic: invalid UTF-8 source\n", stderr);
            exit(1);
        }
        return input;
    }
    if (!strcmp(name, "std.bootstrap.character") && argc == 1) {
        const unsigned char *text = (const unsigned char *)string_bytes(args[0]);
        size_t length = args[0].as.p->length;
        uint32_t scalar;
        if (!length || utf8_read(text, length, &scalar) != length)
            na_fail("expected one Unicode scalar");
        uint8_t page = identifier_pages[scalar >> 8];
        return na_int((int64_t)scalar * 8 + identifier_blocks[page][scalar & 255]);
    }
    if (!strncmp(name, "Array.", 6)) {
        const char *op = name + 6;
        bool map = !strcmp(op, "map"), filter = !strcmp(op, "filter"), each = !strcmp(op, "forEach");
        bool reduce = !strcmp(op, "reduce"), single = !strcmp(op, "sumF32");
        bool sum_float = single || !strcmp(op, "sumFloat");
        bool sum = sum_float || !strcmp(op, "sum");
        if (map || filter || each || reduce || sum) {
            if (argc != (sum ? 1u : reduce ? 3u : 2u)) na_fail("invalid collection call");
            NaValue slots[] = {args[0], sum ? na_nil() : args[1], reduce ? args[2] : na_nil(), na_nil(), na_nil()};
            NaFrame frame;
            na_enter(&frame, slots, 5, NULL);
            if (map || filter) slots[2] = na_array(NULL, 0);
            if (sum) slots[2] = sum_float ? na_float(0) : na_int(0);
            int64_t count = na_length(slots[0]).as.i;
            for (int64_t i = 0; i < count; ++i) {
                na_safepoint();
                slots[3] = na_index(slots[0], na_int(i));
                if (sum) {
                    slots[2] = na_binary("+", slots[2], slots[3]);
                    if (single) slots[2].as.f = (double)(float)slots[2].as.f;
                }
                else if (reduce) slots[2] = na_invoke(slots[1], &slots[2]);
                else {
                    slots[4] = na_invoke(slots[1], &slots[3]);
                    if (map || (filter && slots[4].as.i)) na_append(slots[2], map ? slots[4] : slots[3]);
                }
            }
            na_leave(&frame);
            return slots[2];
        }
    }
    if (argc == 0) {
        if (!strcmp(name, "Map.new")) return na_map();
        if (!strcmp(name, "Set.new")) return na_set();
        if (!strcmp(name, "List.new")) return na_array(NULL, 0);
    }
    const char *last = strrchr(name, '.');
    const char *op = last ? last + 1 : name;
    if (argc == 1) {
        NaValue a = args[0];
        if (!strcmp(name, "Task.await")) return na_await(a);
        if (!strcmp(op, "print")) return na_print(a);
        if (!strcmp(op, "Ok") || !strcmp(op, "Error") || !strcmp(op, "Err")) return na_result(!strcmp(op, "Ok"), a);
        if (!strcmp(name, "Array.enumerate")) {
            size_t len = (size_t)na_length(a).as.i;
            NaValue roots[] = {a, na_array(NULL, 0)};
            NaFrame frame;
            na_enter(&frame, roots, 2, NULL);
            for (size_t i = 0; i < len; i++) {
                NaValue pair[] = {na_index(a,na_int((int64_t)i)),na_int((int64_t)i)};
                na_append(roots[1],na_array(pair,2));
                if (!(i % 64)) na_safepoint();
            }
            na_leave(&frame);
            return roots[1];
        }
        if (!strcmp(op, "length")) return na_length(a);
        if (!strcmp(op, "readFile")) return file_io(a, NULL);
        if (!strcmp(op, "trim") || !strcmp(op, "toUpper") || !strcmp(op, "toLower"))
            return string_transform(a, op);
        if (!strcmp(op, "toString")) return na_text(a);
        if (!strcmp(op, "sin")) return na_float(sin(number(a)));
        if (!strcmp(op, "cos")) return na_float(cos(number(a)));
        if (!strcmp(op, "sqrt")) return na_float(sqrt(number(a)));
        if (!strcmp(op, "floor")) return na_float(floor(number(a)));
        if (!strcmp(op, "ceil")) return na_float(ceil(number(a)));
        if (!strcmp(op, "abs")) {
            if (a.tag == NA_INT) {
                if (a.as.i == INT64_MIN) na_fail("absolute value exceeds int");
                return na_int(a.as.i < 0 ? -a.as.i : a.as.i);
            }
            return na_float(fabs(number(a)));
        }
        if (!strcmp(op, "panic")) {
            const char *s = string_bytes(a);
            fputs("Naviary panic: ", stderr);
            fwrite(s, 1, a.as.p->length, stderr);
            fputc('\n', stderr);
            exit(EXIT_FAILURE);
        }
    } else if (argc == 2) {
        NaValue a = args[0], b = args[1];
        if (!strcmp(op, "require")) {
            NaObj *map = require_kind(a, MAP);
            Entry *entry = probe(map->data.entries, map->capacity, hash_key(b), b);
            return entry && entry->hash ? na_result(true,(NaValue){entry->value_tag, entry->value}) : io_error("map key not found");
        }
        if (!strcmp(op, "join")) {
            NaObj *list = require_kind(a, ARRAY), *separator = require_kind(b, STRING);
            size_t count = list->length;
            size_t len = count && separator->length ? storage_size(count - 1, separator->length, 0) : 0;
            for (size_t i=0; i<count; i++) len = storage_size(require_kind((NaValue){list->element_tags[i], list->data.elements[i]}, STRING)->length, 1, len);
            char *buffer = malloc(len ? len : 1);
            if (!buffer) na_fail("out of memory");
            size_t at=0;
            for (size_t i=0; i<count; i++) {
                NaObj *item=list->data.elements[i].p;
                if (i) { memcpy(buffer+at, separator->data.bytes, separator->length); at+=separator->length; }
                memcpy(buffer+at, item->data.bytes, item->length); at+=item->length;
            }
            NaValue result=na_string(buffer,len);
            free(buffer);
            return result;
        }
        if (!strcmp(name,"string.at")) return na_index(a,b);
        if (!strcmp(op, "writeFile")) return file_io(a, &b);
        if (!strcmp(op, "append")) return na_append(a, b);
        if (!strcmp(op, "add")) { require_kind(a, SET); return na_set_index(a, b, na_bool(true)); }
        if (!strcmp(op, "get")) {
            if (a.tag == NA_REF && a.as.p->kind == ARRAY &&
                (b.tag != NA_INT || b.as.i < 0 || (uint64_t)b.as.i >= a.as.p->length)) return na_nil();
            return na_index(a, b);
        }
        if (!strcmp(op, "pow")) return na_float(pow(number(a), number(b)));
        if (!strcmp(op, "min") || !strcmp(op, "max")) {
            if (a.tag == NA_INT && b.tag == NA_INT) return (op[1] == 'i' ?
                a.as.i < b.as.i : a.as.i > b.as.i) ? a : b;
            double x = number(a), y = number(b);
            bool minimum = op[1] == 'i';
            // libm implementations differ on the sign of equal zeros.
            if (x == 0.0 && y == 0.0) return na_float((minimum ? signbit(x) : !signbit(x)) ? x : y);
            return na_float(minimum ? fmin(x, y) : fmax(x, y));
        }
        if (!strcmp(op, "contains") && a.tag == NA_REF && (a.as.p->kind == MAP || a.as.p->kind == SET)) {
            Entry *entry = probe(a.as.p->data.entries, a.as.p->capacity, hash_key(b), b);
            return na_bool(entry && entry->hash);
        }
        if (!strcmp(op, "contains") || !strcmp(op, "split")) {
            const char *s = string_bytes(a), *sep = string_bytes(b);
            size_t n = a.as.p->length, m = b.as.p->length;
            if (!strcmp(op, "contains")) return na_bool(find_bytes(s, n, sep, m) != SIZE_MAX);
            NaValue list = na_array(NULL, 0);
            if (m == 0) {
                for (size_t i = 0; i < n;) {
                    uint32_t cp;
                    unsigned w = utf8_read((const unsigned char *)s + i, n - i, &cp);
                    na_append(list, na_string(s + i, w));
                    i += w;
                }
            } else {
                size_t i = 0;
                for (;;) {
                    size_t pos = find_bytes(s + i, n - i, sep, m);
                    na_append(list, !i && pos == SIZE_MAX ? a : na_string(s + i, pos == SIZE_MAX ? n - i : pos));
                    if (pos == SIZE_MAX) break;
                    i += pos + m;
                }
            }
            return list;
        }
    } else if (argc == 3 && !strcmp(op, "set")) return na_set_index(args[0], args[1], args[2]);
    na_fail("unknown builtin or wrong argument count");
}
