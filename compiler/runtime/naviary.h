#ifndef NAVIARY_RUNTIME_H
#define NAVIARY_RUNTIME_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef enum { NA_NIL, NA_INT, NA_FLOAT, NA_BOOL, NA_REF } NaTag;
typedef union { int64_t i; double f; struct NaObj *p; } NaPayload;
typedef struct {
    int64_t tag;
    NaPayload as;
} NaValue;
typedef struct { const char *name; size_t nfields; const uint64_t *references; } NaType;
typedef struct { const NaType *type; const char *name; size_t length; } NaAnnotation;
NaValue na_has_decorator(NaValue value, NaValue name, const NaAnnotation *annotations, size_t count);
typedef NaValue (*NaMethod)(NaValue self, const NaValue *args);
typedef struct NaFrame {
    struct NaFrame *previous;
    NaValue *slots;
    size_t count;
    const uint64_t *bitmap;
} NaFrame;
/* Generated functions own their root slots exclusively while active. Native
 * embedders can continue using NaFrame for slots that may change in a callee. */
typedef struct NaLocalFrame {
    NaFrame frame;
    struct NaLocalFrame *caller;
    uint64_t marked_epoch;
    bool tenured;
} NaLocalFrame;
typedef struct {
    size_t bytes, peak_bytes, objects, minor_cycles, major_cycles, collected;
    uint64_t max_pause_ns, max_minor_ns, max_major_pause_ns, max_mark_start_ns, max_mark_end_ns, max_heap_wait_ns;
    uint64_t mutator_gc_ns, worker_gc_ns, max_forced_collect_ns;
    /* Thread CPU measurements are available with NAVIARY_GC_VERBOSE=1. */
    uint64_t max_pause_cpu_ns, cpu_at_worst_pause_ns;
    size_t escalated_minor_cycles;
} NaStats;

static inline NaValue na_nil(void) { return (NaValue){0}; }
static inline NaValue na_int(int64_t i) { return (NaValue){NA_INT, {.i = i}}; }
static inline NaValue na_float(double f) { return (NaValue){NA_FLOAT, {.f = f}}; }
static inline NaValue na_bool(bool b) { return (NaValue){NA_BOOL, {.i = b}}; }

void na_init(void);
void na_shutdown(void);
void na_enter(NaFrame *frame, NaValue *slots, size_t count, const uint64_t *bitmap);
void na_enter_local(NaLocalFrame *frame, NaValue *slots, size_t count, const uint64_t *bitmap);
void na_leave(NaFrame *frame);
void na_safepoint(void);
void na_collect(bool major);
void na_gc_threshold(size_t bytes);
void na_request_major(void);
NaStats na_stats(void);
/* Payload capacity of medium-string pages, including slots available for reuse. */
size_t na_string_pool_capacity(void);

NaValue na_string(const char *bytes, size_t length);
const char *na_string_cstr(NaValue value);
NaValue na_string_from_c(const char *text);
char *na_string_copy_c(NaValue value);
NaValue na_text(NaValue value);
NaValue na_print(NaValue value);
NaValue na_instance(const NaMethod *vtable, size_t nmethods, const NaType *type, const NaValue *values);
NaValue na_object(const NaMethod *vtable, size_t nmethods, size_t nfields);
NaMethod na_method(NaValue self, size_t slot);
/* A closure runs as a task. A nil thunk returns an already-completed task with a nil result. */
NaValue na_spawn(NaValue thunk);
NaValue na_await(NaValue task);
NaValue na_closure(const NaMethod *entry, const NaValue *captures, size_t count);
NaValue na_invoke(NaValue closure, const NaValue *args);
const NaType *na_class_of(NaValue self);
NaValue na_type_token(size_t constructor, const NaValue *arguments, size_t count);
NaValue na_type_inner(NaValue type, size_t constructor);
size_t na_type_constructor(NaValue token);
NaValue na_type_argument(NaValue token, size_t index);
NaValue na_field(NaValue self, size_t index);
NaValue na_field_length(NaValue self, size_t index);
NaValue na_set_field(NaValue self, size_t index, NaValue value);
NaValue na_array_slice(NaValue array, size_t first, size_t last);
NaValue na_array(const NaValue *items, size_t count);
NaValue na_append(NaValue array, NaValue value);
NaValue na_extend(NaValue array, NaValue values);
NaValue na_spread_arguments(NaValue array, size_t fixed, bool variadic);
NaValue na_map(void);
NaValue na_record(size_t shape);
size_t na_record_id(NaValue value);
NaValue na_set(void);
NaValue na_range(NaValue start, NaValue end, bool inclusive);
NaValue na_length(NaValue value);
NaValue na_index(NaValue container, NaValue key);
NaValue na_typed_array_at(NaValue container, NaValue key);
NaValue na_set_index(NaValue container, NaValue key, NaValue value);
NaValue na_result(bool ok, NaValue value);
bool na_is_ok(NaValue value);
NaValue na_payload(NaValue value);
NaValue na_unary(const char *op, NaValue value);
NaValue na_checked_cast(NaValue value, bool matches);
NaValue na_number_cast(NaValue value, int width);
NaValue na_shift_width(const char *op, NaValue a, NaValue b, unsigned width);
NaValue na_binary(const char *op, NaValue left, NaValue right);
bool na_equal(NaValue left, NaValue right);
NaValue na_builtin(const char *name, const NaValue *args, size_t argc);
#endif

/* A generated library includes this header again after declaring its program globals.
   The lock and root frame belong to that library, including when several are loaded. */
#if defined(NA_LIBRARY_ROOTS) && !defined(NA_LIBRARY_STATE_DEFINED)
#define NA_LIBRARY_STATE_DEFINED
#include <stdlib.h>
#include <string.h>
static NaFrame na_embedding_globals;
#ifdef _WIN32
#include <windows.h>
#define NA_EXPORT __attribute__((dllexport))
static SRWLOCK na_embedding_lock = SRWLOCK_INIT;
static _Thread_local unsigned na_embedding_depth;
static HMODULE na_embedding_module;
static void na_embedding_start(void) {
    if (!na_embedding_depth++) AcquireSRWLockExclusive(&na_embedding_lock);
    if (na_embedding_module) return;
    if (!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, (LPCWSTR)&na_embedding_globals, &na_embedding_module)) abort();
    na_init();
    na_enter(&na_embedding_globals, NA_LIBRARY_ROOTS, NA_LIBRARY_ROOT_COUNT, NULL);
    NA_LIBRARY_INITIALIZE();
}
#define NA_LIBRARY_ENTER() na_embedding_start()
#define NA_LIBRARY_LEAVE() do { if (!--na_embedding_depth) ReleaseSRWLockExclusive(&na_embedding_lock); } while (0)
NA_EXPORT bool na_library_shutdown(void) {
    if (na_embedding_depth) return false;
    AcquireSRWLockExclusive(&na_embedding_lock);
    HMODULE module = na_embedding_module;
    if (module) {
        na_leave(&na_embedding_globals);
        na_shutdown();
        memset(NA_LIBRARY_ROOTS, 0, sizeof NA_LIBRARY_ROOTS);
        memset(NA_LIBRARY_GLOBAL_STATE, 0, sizeof NA_LIBRARY_GLOBAL_STATE);
        na_embedding_module = NULL;
    }
    ReleaseSRWLockExclusive(&na_embedding_lock);
    if (module) FreeLibrary(module);
    return true;
}
#else
#include <pthread.h>
#define NA_EXPORT __attribute__((visibility("default")))
static pthread_mutex_t na_embedding_lock;
#define NA_LIBRARY_ENTER() pthread_mutex_lock(&na_embedding_lock)
#define NA_LIBRARY_LEAVE() pthread_mutex_unlock(&na_embedding_lock)
__attribute__((constructor)) static void na_embedding_start(void) {
    pthread_mutexattr_t attr;
    pthread_mutexattr_init(&attr);
    pthread_mutexattr_settype(&attr, PTHREAD_MUTEX_RECURSIVE);
    pthread_mutex_init(&na_embedding_lock, &attr);
    pthread_mutexattr_destroy(&attr);
    na_init();
    na_enter(&na_embedding_globals, NA_LIBRARY_ROOTS, NA_LIBRARY_ROOT_COUNT, NULL);
    NA_LIBRARY_INITIALIZE();
}
__attribute__((destructor)) static void na_embedding_stop(void) {
    na_leave(&na_embedding_globals);
    na_shutdown();
    pthread_mutex_destroy(&na_embedding_lock);
}
#endif

/* GNU ld on i686 looks up the decorated COFF symbol for the undecorated
   export name. GCC's dllexport repeats the prefix when the C declaration
   has an explicit assembler label. */
#if defined(_WIN32) && defined(__i386__) && defined(__GNUC__) && !defined(__clang__)
#define NA_NAMED_EXPORT(name) ; __asm__(".section .drectve\n.ascii \" -export:" name "\"\n.text")
#else
#define NA_NAMED_EXPORT(name) NA_EXPORT
#endif
#endif
