#define _POSIX_C_SOURCE 200809L
#include "naviary.h"
#include <assert.h>
#include <locale.h>
#include <math.h>
#include <sched.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#ifdef _WIN32
#include <fcntl.h>
#include <windows.h>
#endif

// Embedding clients pass this 16-byte value by value across the C ABI.
_Static_assert(offsetof(NaValue, tag) == 0 && offsetof(NaValue, as) == 8 &&
               sizeof(NaValue) == 16, "NaValue ABI changed");

static NaValue first_field(NaValue self, const NaValue *args) {
    (void)args;
    return na_field(self, 0);
}

int main(int argc, char **argv) {
#ifdef _WIN32
    _setmode(_fileno(stdout),_O_BINARY);
    _setmode(_fileno(stderr),_O_BINARY);
#endif
    assert(setlocale(LC_CTYPE, "C"));
    na_init();
    if (argc == 2 && !strcmp(argv[1], "first-collection")) {
        const char *first = getenv("NAVIARY_GC_FIRST");
        assert(first && (!strcmp(first, "minor") || !strcmp(first, "major")));
        bool major = !strcmp(first, "major");
        for (unsigned run = 0; run < 2; run++) {
            na_gc_threshold(1);
            NaValue value = na_string("survivor", 8);
            NaFrame frame;
            na_enter(&frame, &value, 1, NULL);
            na_safepoint();
            NaStats first = na_stats();
            assert(first.major_cycles == (size_t)major && first.minor_cycles == (size_t)!major);
            assert(!strcmp(na_string_cstr(value), "survivor"));
            na_string("discard", 7);
            na_safepoint();
            NaStats next = na_stats();
            assert(next.minor_cycles == first.minor_cycles && next.major_cycles == first.major_cycles);
            na_leave(&frame);
            na_shutdown();
            if (!run) na_init();
        }
        return 0;
    }
    if (argc == 2 && !strcmp(argv[1], "invalid-task-entry")) {
        na_await(na_spawn(na_int(7)));
        return 0;
    }
    if (argc == 2 && !strcmp(argv[1], "invalid-initial-field")) {
        const uint64_t refs[] = {UINT64_MAX, 0};
        const NaType type = {"ScalarAt64", 65, refs};
        NaValue values[65] = {0};
        values[64] = na_string("invalid", 7);
        na_instance(NULL, 0, &type, values);
        na_shutdown();
        return 0;
    }
    assert(!strcmp(setlocale(LC_CTYPE, NULL), "C"));
    NaFrame frame;
    NaValue root[67] = {0};
    const uint64_t bitmap[] = {0x7f, 2};
    na_enter(&frame, root, 67, bitmap);
    root[0] = na_spawn(na_nil());
    for (unsigned i = 0; i < 3; i++) {
        na_collect(i == 2);
        assert(na_await(root[0]).tag == NA_NIL);
    }
    root[0] = na_nil();
    na_collect(true);
    assert(na_stats().objects == 0 && na_stats().bytes == 0);
    root[0] = na_map();
    root[1] = na_string("새", sizeof("새") - 1);
    na_set_index(root[0], root[1], na_int(37));
    root[1] = na_nil();
    na_collect(true);
    na_set_index(root[0], na_string("length", 6), na_int(7));
    assert(na_builtin("record.length", &root[0], 1).as.i == 2);
    assert(na_builtin("record:group.length", &root[0], 1).as.i == 2);
    assert(na_builtin("record:length", &root[0], 1).as.i == 7);
    NaStats before_reads = na_stats();
    NaValue name_value = na_builtin("record:새", &root[0], 1);
    assert(name_value.tag == NA_INT && name_value.as.i == 37);
    assert(na_builtin("record:absent", &root[0], 1).tag == NA_NIL);
    assert(na_stats().objects == before_reads.objects && na_stats().bytes == before_reads.bytes);
    root[0] = na_nil();
    na_collect(true);
    assert(na_stats().bytes == 0);
    // A table can acquire its first reference after surviving as a scalar-only collection.
    root[0] = na_map();
    root[1] = na_map();
    root[2] = na_set();
    for (int i = 0; i < 128; i++) {
        na_set_index(root[0], na_int(i), na_int(i));
        na_set_index(root[1], na_int(i), na_int(i));
        na_builtin("Set.add", (NaValue[]){root[2], na_int(i)}, 2);
    }
    const char key[] = "table key with an embedded\0byte";
    root[3] = na_string(key, sizeof key - 1);
    root[4] = na_string("only in value", 13);
    root[5] = na_string("only in set", 11);
    na_collect(true);
    na_request_major();
    na_set_index(root[0], root[3], na_int(17));
    na_set_index(root[1], na_int(0), root[4]);
    na_builtin("Set.add", (NaValue[]){root[2], root[5]}, 2);
    root[3] = root[4] = root[5] = na_nil();
    na_collect(true);
    na_collect(true);
    assert(na_stats().objects == 6);
    assert(na_index(root[0], na_string(key, sizeof key - 1)).as.i == 17);
    assert(na_equal(na_index(root[1], na_int(0)), na_string("only in value", 13)));
    assert(na_builtin("Set.contains", (NaValue[]){root[2], na_string("only in set", 11)}, 2).as.i);
    root[0] = root[1] = root[2] = na_nil();
    na_collect(true);
    assert(na_stats().bytes == 0);
    const NaMethod vtable[] = {first_field};
    // The scheduler is the only root for these handles until the collection finishes.
    NaValue pending[513];
    for (unsigned batch = 0; batch < 2; batch++) {
        size_t count = batch ? 513 : 257;
        for (size_t i = 0; i < count; i++) {
            NaValue box = na_object(NULL, 0, 1);
            na_set_field(box, 0, na_int((int64_t)i));
            pending[i] = na_spawn(na_closure(vtable, &box, 1));
        }
        if (!batch) na_request_major();
        na_collect(false);
        if (!batch) assert(na_stats().objects == 3 * count);

        // Complete the original queue and populate its replacement within the same mark.
        if (!batch) na_request_major();
        NaFrame awaiting;
        na_enter(&awaiting, pending, count, NULL);
        for (size_t i = 0; i < count; i++) {
            NaValue result = na_field(na_await(pending[i]), 0);
            assert(result.tag == NA_INT && result.as.i == (int64_t)i);
        }
        na_leave(&awaiting);
    }
    na_collect(true);
    assert(na_stats().objects == 0 && na_stats().bytes == 0);

    root[0] = na_object(vtable, 1, 2);
    root[65] = na_string("앵무새", 9);
    root[66] = na_string("ignored by stack map", 20);
    na_set_field(root[0], 0, root[65]);
    na_collect(false);
    assert(na_stats().objects == 2);
    assert(na_equal(na_method(root[0], 0)(root[0], NULL), root[65]));
    assert(na_length(root[65]).as.i == 3);

    root[1] = na_array(NULL, 0);
    root[2] = na_map();
    root[3] = na_set();
    root[4] = na_result(true, root[2]);
    na_set_field(root[0], 1, root[1]);
    na_collect(false);
    na_set_index(root[2], na_float(-1.0), na_int(17));
    for (int i = 0; i < 5000; i++) {
        char text[48];
        int n = snprintf(text, sizeof text, "bird-%d", i);
        root[5] = na_string(text, (size_t)n);
        na_append(root[1], root[5]);
        na_set_index(root[2], na_int(i), root[5]);
        na_builtin("Set.add", (NaValue[]){root[3], root[5]}, 2);
        root[5] = na_nil();
        if (i == 2500) na_request_major();
        if (i % 13 == 0) na_safepoint();
    }
    na_collect(false);
    for (int i = 0; i < 5000; i++) {
        NaValue key = na_index(root[1], na_int(i));
        assert(na_equal(na_index(na_payload(root[4]), na_int(i)), key));
        assert(na_builtin("Set.contains", (NaValue[]){root[3], key}, 2).as.i);
    }
    assert(na_length(root[3]).as.i == 5000);
    // Rehashing preserves equivalent keys even when the caller supplies a different representation.
    assert(na_equal(na_index(root[2], na_int(-1)), na_int(17)));
    assert(na_builtin("Set.contains", (NaValue[]){root[3], na_string("bird-0", 6)}, 2).as.i);
    na_set_index(root[2], na_float(42.0), na_nil());
    assert(na_index(root[2], na_int(42)).tag == NA_NIL && na_length(root[2]).as.i == 5001);
    assert(na_builtin("Map.contains", (NaValue[]){root[2], na_int(42)}, 2).as.i);
    assert(na_builtin("List.get", (NaValue[]){root[1], na_int(-1)}, 2).tag == NA_NIL);
    assert(na_index(na_range(na_int(41), na_int(42), true), na_int(1)).as.i == 42);
    assert(na_binary("**", na_int(2), na_int(10)).as.i == 1024);
    assert(!na_equal(na_int(9007199254740993LL), na_float(9007199254740992.0)));
    const struct { int64_t integer; double floating; int order; } comparisons[] = {
        {9007199254740993LL, 0x1p53, 1}, {-9007199254740993LL, -0x1p53, -1},
        {INT64_MAX, 0x1p63, -1}, {INT64_MIN, -0x1p63, 0}, {INT64_MIN + 1, -0x1p63, 1},
        {INT64_MIN, nextafter(-0x1p63, -INFINITY), 1}, {INT64_MAX, nextafter(0x1p63, 0), 1},
        {0, -0.25, 1}, {-1, 0.25, -1}, {0, -0.0, 0},
        {INT64_MAX, INFINITY, -1}, {INT64_MIN, -INFINITY, 1}, {3, NAN, 2},
    };
    for (size_t j = 0; j < sizeof comparisons / sizeof *comparisons; ++j) {
        NaValue i = na_int(comparisons[j].integer), f = na_float(comparisons[j].floating);
        int order = comparisons[j].order;
        bool less = order == -1, same = order == 0, greater = order == 1;
        assert(na_equal(i, f) == same && na_equal(f, i) == same);
        assert(na_binary("<", i, f).as.i == less && na_binary(">", f, i).as.i == less);
        assert(na_binary(">", i, f).as.i == greater && na_binary("<", f, i).as.i == greater);
        assert(na_binary("<=", i, f).as.i == (less || same) && na_binary(">=", f, i).as.i == (less || same));
        assert(na_binary(">=", i, f).as.i == (greater || same) && na_binary("<=", f, i).as.i == (greater || same));
    }
    assert(na_unary("!", na_bool(false)).as.i);
    assert(na_builtin("std.math.sqrt", (NaValue[]){na_float(9)}, 1).as.f == 3);
    NaValue s = na_string(" \tAb鸟 ", 8);
    NaValue trimmed = na_builtin("trim", &s, 1);
    assert(na_equal(na_builtin("toLower", &trimmed, 1), na_string("ab鸟", 5)));
    NaValue accent = na_string("É", 2);
    assert(na_equal(na_builtin("toLower", &accent, 1), na_string("é", 2)));
    NaValue dotted = na_string_from_c("İ𐐀Ⱥ");
    assert(na_equal(na_builtin("toLower", &dotted, 1), na_string_from_c("i𐐨ⱥ")));
    NaValue blanks = na_string("\xC2\xA0\0\xE2\x80\xAF", 6);
    assert(na_equal(na_builtin("trim", &blanks, 1), na_string("\0", 1)));
    NaValue sep = na_string(":", 1);
    NaValue pieces = na_builtin("split", (NaValue[]){na_string("鸟::", 5), sep}, 2);
    assert(na_length(pieces).as.i == 3);
    assert(na_equal(na_index(pieces, na_int(0)), na_string("鸟", 3)));

#ifdef _WIN32
    wchar_t temp[MAX_PATH], wide_path[MAX_PATH];
    char path[MAX_PATH*4];
    DWORD size=GetTempPathW(MAX_PATH,temp);
    assert(size && size<MAX_PATH && GetTempFileNameW(temp,L"nav",0,wide_path));
    assert(WideCharToMultiByte(CP_UTF8,0,wide_path,-1,path,sizeof path,NULL,NULL)>0);
    int fd=_wopen(wide_path,_O_WRONLY|_O_BINARY);
#else
    char path[] = "/tmp/naviary-runtime-XXXXXX";
    int fd = mkstemp(path);
#endif
    assert(fd >= 0);
    const char invalid_utf8[] = "long ASCII prefix" "\xE0\x80\x80";
    assert(write(fd, invalid_utf8, sizeof invalid_utf8 - 1) == (ssize_t)(sizeof invalid_utf8 - 1));
    close(fd);
    NaValue filename = na_string(path, strlen(path));
    assert(!na_is_ok(na_builtin("readFile", &filename, 1)));
    NaValue contents = na_string("x\0y", 3);
    assert(na_is_ok(na_builtin("writeFile", (NaValue[]){filename, contents}, 2)));
    assert(na_equal(na_payload(na_builtin("readFile", &filename, 1)), contents));
#ifdef _WIN32
    assert(_wunlink(wide_path) == 0);
#else
    assert(unlink(path) == 0);
#endif
    assert(!na_is_ok(na_builtin("readFile", &filename, 1)));

    na_set_field(root[0], 0, root[0]);
    memset(root, 0, sizeof root);
    na_collect(true);
    NaStats stats = na_stats();
    assert(stats.objects == 0 && stats.bytes == 0 && stats.collected >= 5000);
    // Unused high bits in the last descriptor word may be set by a C caller.
    const uint64_t field_words[] = {0, UINT64_MAX};
    const NaType empty = {"Empty", 0, field_words + 2};
    const NaType scalar = {"Scalar", 1, field_words};
    const NaType unknown = {"Unknown", 1, NULL};
    const NaType wide = {"Wide", 65, field_words};
    root[0] = na_instance(NULL, 0, &empty, NULL);
    root[1] = na_instance(NULL, 0, &scalar, (NaValue[]){na_int(42)});
    root[2] = na_instance(NULL, 0, &unknown, NULL);
    NaValue initial[65] = {na_int(9)};
    initial[64] = na_string("initial", 7);
    root[3] = na_instance(NULL, 0, &wide, initial);
    na_collect(false);
    assert(na_field(root[3], 0).as.i == 9);
    assert(!strcmp(na_string_cstr(na_field(root[3], 64)), "initial"));
    // Both children remain young when their parents promote and rebuild their old-to-young edges.
    na_set_field(root[2], 0, na_string("unknown", 7));
    na_set_field(root[3], 64, na_string("last", 4));
    na_collect(false);
    na_collect(false);
    na_collect(true);
    assert(na_stats().objects == 6);
    assert(na_field(root[1], 0).as.i == 42);
    assert(na_equal(na_field(root[2], 0), na_string("unknown", 7)));
    assert(na_equal(na_field(root[3], 64), na_string("last", 4)));
    memset(root, 0, sizeof root);
    na_collect(true);
    assert(na_stats().objects == 0);
    const uint64_t sparse_fields[19] = {[8] = (UINT64_C(1) << 63) | (UINT64_C(1) << 6) | 1, [18] = UINT64_MAX};
    const NaType sparse = {"Sparse", 1153, sparse_fields};
    root[0] = na_instance(NULL, 0, &sparse, NULL);
    na_set_field(root[0], 512, na_string("start", 5));
    na_set_field(root[0], 518, na_string("middle", 6));
    na_set_field(root[0], 575, na_string("first", 5));
    na_collect(false);
    na_set_field(root[0], 1152, na_string("last", 4));
    na_collect(false);
    na_collect(false);
    na_request_major();
    na_collect(false);
    assert(na_stats().objects == 5);
    assert(!strcmp(na_string_cstr(na_field(root[0], 512)), "start"));
    assert(!strcmp(na_string_cstr(na_field(root[0], 518)), "middle"));
    assert(!strcmp(na_string_cstr(na_field(root[0], 575)), "first"));
    assert(!strcmp(na_string_cstr(na_field(root[0], 1152)), "last"));
    root[0] = na_nil();
    na_collect(true);
    assert(na_stats().objects == 0 && na_stats().bytes == 0);
    // A promoting map can retain a newborn key in one entry and a newborn value in another.
    root[0] = na_map();
    root[1] = na_string("older key", 9);
    root[2] = na_string("older value", 11);
    na_collect(false);
    na_set_index(root[0], root[1], na_string("new value", 9));
    na_set_index(root[0], na_string("new key", 7), root[2]);
    root[1] = root[2] = na_nil();
    na_collect(false);
    na_collect(false);
    assert(na_stats().objects == 5);
    assert(!strcmp(na_string_cstr(na_index(root[0], na_string("older key", 9))), "new value"));
    assert(!strcmp(na_string_cstr(na_index(root[0], na_string("new key", 7))), "older value"));
    root[0] = na_nil();
    na_collect(true);
    assert(na_stats().objects == 0 && na_stats().bytes == 0);
    // Entire young pages die between partial pages containing different surviving slots.
    size_t collected = na_stats().collected;
    for (int i = 0; i < 512; i++) {
        NaValue item = na_instance(NULL, 0, &scalar, (NaValue[]){na_int(i)});
        if (i == 0) root[0] = item;
        if (i == 137) root[1] = item;
        if (i == 511) root[2] = item;
    }
    na_collect(false);
    assert(na_stats().objects == 3 && na_stats().collected == collected + 509);
    assert(na_field(root[0], 0).as.i == 0 && na_field(root[1], 0).as.i == 137 && na_field(root[2], 0).as.i == 511);
    memset(root, 0, sizeof root);
    na_collect(true);
    assert(na_stats().objects == 0 && na_stats().bytes == 0);
    root[0] = na_object(NULL, 0, 5);
    na_set_field(root[0], 3, na_string("앵무새", 9));
    na_set_field(root[0], 1, na_string("🦜", 4));
    assert(na_field_length(root[0], 3).as.i == 3 && na_field_length(root[0], 1).as.i == 1);
    root[2] = root[0];
    na_set_field(root[2], 3, na_string("A🦜", 5));
    assert(na_field_length(root[0], 3).as.i == 2 && na_field_length(root[0], 1).as.i == 1);
    na_set_field(root[0], 3, na_string("", 0));
    assert(na_field_length(root[0], 3).as.i == 0);
    na_set_field(root[0], 3, na_array(NULL, 0));
    assert(na_field_length(root[0], 3).as.i == 0);
    na_append(na_field(root[0], 3), na_bool(true));
    assert(na_field_length(root[0], 3).as.i == 1);
    root[1] = na_object(NULL, 0, 65537);
    na_set_field(root[1], 65536, na_string("ok", 2));
    assert(na_field_length(root[1], 65536).as.i == 2);
    memset(root, 0, sizeof root);
    na_collect(true);
    assert(na_stats().objects == 0 && na_stats().bytes == 0);
    // Typed array reads preserve every tag after writes into a previously promoted array.
    root[0] = na_array(NULL, 0);
    root[1] = na_array(NULL, 0);
    root[2] = na_string("앵무새", 9);
    const size_t elements = 32769;
    for (size_t i = 0; i < elements; i++) {
        na_append(root[0], i % 2 ? root[2] : na_int((int64_t)i));
        na_append(root[1], i % 3 ? na_nil() : root[2]);
    }
    na_collect(true);
    na_request_major();
    for (size_t i = 0; i < 4096; i++) {
        NaValue array = root[(i / 17) % 2];
        NaValue index = na_int((int64_t)((i * 8191) % elements));
        if (i % 16 == 0) na_set_index(array, index, na_string("bird", 4));
        assert(na_equal(na_typed_array_at(array, index), na_index(array, index)));
        na_safepoint();
    }
    memset(root, 0, sizeof root);
    na_collect(true);
    assert(na_stats().objects == 0 && na_stats().bytes == 0);
    char long_key[4097];
    memset(long_key, 'a', sizeof long_key);
    long_key[97] = 0;
    memcpy(long_key + 4093, "새!", 4);
    root[0] = na_map();
    root[1] = na_string(long_key, 4096);
    na_set_index(root[0], root[1], na_int(42));
    root[1] = na_nil();
    na_collect(false);
    na_collect(false);
    na_collect(true);
    assert(na_stats().bytes >= 4097);
    root[1] = na_string(long_key, 4096);
    assert(na_index(root[0], root[1]).as.i == 42);
    assert(na_length(root[1]).as.i == 4094);
    assert(na_equal(na_index(root[1], na_int(4093)), na_string("새", 3)));
    root[2] = na_binary("+", root[1], na_string("!", 1));
    assert(na_equal(root[2], na_string(long_key, sizeof long_key)));
    assert(na_length(root[2]).as.i == 4095);
    assert(na_equal(na_binary("+", na_string("", 0), root[1]), root[1]));
    assert(na_equal(na_binary("+", root[1], na_string("", 0)), root[1]));
    assert(na_binary("<", root[1], root[2]).as.i);
    memset(root, 0, sizeof root);
    na_collect(true);
    assert(na_stats().objects == 0 && na_stats().bytes == 0);

    root[0] = na_string("🦜", 4);
    size_t before_scalar = na_stats().objects;
    root[2] = na_index(root[0], na_int(0));
    assert(na_stats().objects == before_scalar && na_equal(root[0], root[2]));
    root[1] = na_string("\0", 1);
    size_t before_split = na_stats().objects;
    root[2] = na_builtin("split", root, 2);
    assert(na_stats().objects == before_split + 1 && na_length(root[2]).as.i == 1);
    root[0] = root[1] = na_nil();
    na_collect(true);
    assert(na_equal(na_index(root[2], na_int(0)), na_string("🦜", 4)));
    root[0] = na_string("a\0b", 3);
    root[1] = na_string("\0", 1);
    assert(na_builtin("contains", root, 2).as.i);
    root[2] = na_builtin("split", root, 2);
    assert(na_length(root[2]).as.i == 2);
    assert(na_equal(na_index(root[2], na_int(0)), na_string("a", 1)));
    assert(na_equal(na_index(root[2], na_int(1)), na_string("b", 1)));
    memset(root, 0, sizeof root);
    na_collect(true);
    assert(na_stats().objects == 0 && na_stats().bytes == 0);

    // Partially occupied string pages keep their live contents and reuse the vacant slots.
    char medium[16384];
    memset(medium, 'b', sizeof medium);
    root[0] = na_array(NULL, 0);
    root[1] = na_string(medium, 4096);
    size_t page_capacity = na_string_pool_capacity();
    size_t slot_size = ((4096 + 1 + 63) / 64) * 64;
    size_t string_count = 3 * (page_capacity / slot_size);
    root[1] = na_nil();
    na_collect(true);
    for (size_t i = 0; i < string_count; i++) {
        medium[0] = (char)('A' + i % 26);
        na_append(root[0], na_string(medium, 4096));
    }
    size_t capacity = na_string_pool_capacity();
    assert(capacity == 3 * page_capacity && capacity == string_count * slot_size);
    for (size_t i = 0; i < string_count; i += 2) na_set_index(root[0], na_int(i), na_nil());
    na_collect(true);
    for (size_t i = 0; i < string_count; i++) {
        if (i % 2 == 0) na_set_index(root[0], na_int(i), na_string(medium, 4096));
        else {
            char initial = (char)('A' + i % 26);
            assert(na_equal(na_index(na_index(root[0], na_int(i)), na_int(0)), na_string(&initial, 1)));
        }
    }
    assert(na_string_pool_capacity() == capacity);
    root[1] = na_string(medium, sizeof medium - 1);
    size_t reserved = na_string_pool_capacity();
    root[2] = na_string(medium, sizeof medium);
    assert(reserved > capacity && na_string_pool_capacity() == reserved);
    root[3] = na_binary("+", root[1], na_string("🦜", 4));
    assert(na_length(root[3]).as.i == 16384);
    assert(na_equal(na_index(root[3], na_int(16383)), na_string("🦜", 4)));
    na_collect(false);
    assert(na_length(root[1]).as.i == 16383 && na_length(root[2]).as.i == 16384);
    memset(root, 0, sizeof root);
    na_collect(true);
    assert(na_string_pool_capacity() == 0 && na_stats().bytes == 0);

    // Seek in both directions across UTF-8 continuation bytes and the embedded NUL.
    const char alphabet[] = "A¢새🦜\0";
    const unsigned boundaries[] = {0, 1, 3, 6, 10, 11};
    char repeated[11 * 127];
    for (size_t i = 0; i < 127; i++) memcpy(repeated + i * 11, alphabet, 11);
    root[0] = na_string(repeated, sizeof repeated);
    na_request_major();
    for (size_t i = 0; i < 5 * 127; i++) {
        size_t positions[] = {i, 5 * 127 - 1 - i, i * 137 % (5 * 127)};
        for (size_t j = 0; j < 3; j++) {
            size_t pos = positions[j] % 5;
            root[1] = na_index(root[0], na_int((int64_t)positions[j]));
            assert(na_equal(root[1], na_string(alphabet + boundaries[pos], boundaries[pos + 1] - boundaries[pos])));
        }
        if (!(i % 32)) na_safepoint();
    }
    memset(root, 0, sizeof root);
    na_collect(true);
    assert(na_stats().bytes == 0);

    // Native frames can change after an asynchronous request, including their storage and bitmap.
    for (int pop_before_finish = 0; pop_before_finish <= 1; pop_before_finish++) {
        size_t count = 256 * 1024 + 3, words = (count + 63) / 64;
        NaValue *outer = calloc(count, sizeof *outer), *inner = calloc(count, sizeof *inner);
        uint64_t *bits = malloc(words * sizeof *bits);
        assert(outer && inner && bits);
        memset(bits, 0xff, words * sizeof *bits);
        NaValue original[128];
        for (size_t i = 0; i < 128; i++) original[i] = na_object(NULL, 0, 0);
        // Empty slots before the split leave a gap, and full blocks may encode contiguous addresses.
        for (size_t i = count / 4; i < count; i++) inner[i] = original[i % 128];
        for (size_t i = count / 2; i < count; i++) outer[i] = original[i % 128];
        inner[0] = na_object(NULL, 0, 0);
        bits[0] &= ~UINT64_C(1);
        NaValue hidden = na_object(NULL, 0, 1), child = na_string("inner", 5), extra = na_string("outer", 5);
        na_set_field(hidden, 0, child);
        NaFrame outside, inside;
        NaLocalFrame between;
        na_enter(&outside, outer, count, NULL);
        na_enter_local(&between, original, 1, NULL);
        na_enter(&inside, inner, count, bits);
        size_t cycle = na_stats().major_cycles;
        na_request_major();
        inner[count - 1] = hidden;
        outer[1] = extra;
        if (!pop_before_finish) {
            while (na_stats().major_cycles == cycle) { na_safepoint(); sched_yield(); }
            assert(na_stats().objects == 131);
        }
        root[0] = hidden;
        root[1] = extra;
        na_leave(&inside);
        na_leave(&between.frame);
        na_leave(&outside);
        free(inner);
        free(outer);
        free(bits);
        if (pop_before_finish) {
            while (na_stats().major_cycles == cycle) { na_safepoint(); sched_yield(); }
            assert(na_stats().objects == 131);
        }
        assert(!strcmp(na_string_cstr(na_field(root[0], 0)), "inner"));
        assert(!strcmp(na_string_cstr(root[1]), "outer"));
        na_collect(true);
        assert(na_stats().objects == 3);
        root[0] = root[1] = na_nil();
        na_collect(true);
        assert(na_stats().bytes == 0);
    }

    // Measure the first reserved capacity at the next growth, independently of the growth policy.
    root[0] = na_array(NULL, 0);
    size_t empty_bytes = na_stats().bytes;
    na_append(root[0], na_nil());
    size_t backing_bytes = na_stats().bytes - empty_bytes;
    for (size_t used = 1; na_stats().bytes == empty_bytes + backing_bytes; used++) {
        assert(used <= backing_bytes);
        na_append(root[0], na_nil());
    }
    size_t first_capacity = (size_t)na_length(root[0]).as.i - 1;
    assert(backing_bytes == first_capacity * (sizeof(root[0].as) + sizeof(uint8_t)));
    root[0] = na_nil();
    na_collect(true);

    // During MARK the new slice is already black. It must publish the old object's only reference.
    NaValue values[] = {na_nil(), na_bool(true), na_int(INT64_MIN), na_float(-0.0), na_object(NULL, 0, 1)};
    na_set_field(values[4], 0, na_int(789));
    NaValue source = na_array(values, 5);
    na_request_major();
    root[0] = na_array_slice(source, 0, 5);
    na_collect(false);
    assert(na_stats().objects == 2 && na_field(values[4], 0).as.i == 789);
    for (int pass = 0; pass < 3; pass++) na_extend(root[0], root[0]);
    root[1] = na_spread_arguments(root[0], 3, true);
    assert(na_length(root[1]).as.i == 37);
    for (int64_t i = 0; i < 37; i++) {
        NaValue expected = values[(i + 3) % 5], actual = na_typed_array_at(root[1], na_int(i));
        assert(actual.tag == expected.tag);
        if (actual.tag == NA_FLOAT) assert(actual.as.f == 0.0 && signbit(actual.as.f));
        else if (actual.tag == NA_REF) assert(actual.as.p == expected.as.p);
        else assert(na_equal(actual, expected));
    }
    root[0] = root[1] = na_nil();
    na_collect(true);
    assert(na_stats().bytes == 0);

    // A mature array can retain a young edge before it grows enough to need cards.
    root[0] = na_array(NULL, 0);
    root[1] = na_range(na_int(7), na_int(9), true);
    na_collect(true);
    na_append(root[0], na_string("first", 5));
    for (size_t i = 1; i <= 65536; i++)
        na_append(root[0], i % 2 ? root[1] : na_int((int64_t)i));
    root[1] = na_nil();
    na_collect(false);
    assert(na_stats().objects == 3);
    assert(!strcmp(na_string_cstr(na_index(root[0], na_int(0))), "first"));
    na_set_index(root[0], na_int(64), na_string("next card", 9));
    na_set_index(root[0], na_int(65536), na_string("last card", 9));
    na_collect(false);
    assert(!strcmp(na_string_cstr(na_index(root[0], na_int(0))), "first"));
    assert(!strcmp(na_string_cstr(na_index(root[0], na_int(64))), "next card"));
    assert(!strcmp(na_string_cstr(na_index(root[0], na_int(65536))), "last card"));
    assert(na_index(na_index(root[0], na_int(1)), na_int(2)).as.i == 9);
    root[0] = na_nil();
    na_collect(true);
    assert(na_stats().objects == 0);

    // Dense, empty and partial bitmap words share a snapshot with scalar slots.
    NaValue mixed[257] = {0};
    const uint64_t mixed_map[] = {UINT64_MAX, 0, UINT64_MAX, 0, 1};
    NaFrame mixed_frame;
    na_enter(&mixed_frame, mixed, 257, mixed_map);
    for (size_t i = 0; i < 257; i++)
        mixed[i] = i % 4 == 0 ? na_range(na_int((int64_t)i), na_int((int64_t)i), true)
                               : i % 4 == 1 ? na_nil() : na_int(INT64_MAX);
    na_collect(true);
    assert(na_stats().objects == 33);
    for (size_t i = 0; i < 257; i += 4)
        if (mixed_map[i / 64] & (UINT64_C(1) << (i % 64)))
            assert(na_index(mixed[i], na_int(0)).as.i == (int64_t)i);
    NaValue late = na_range(na_int(789), na_int(789), true);
    size_t minor_before_join = na_stats().minor_cycles;
    na_request_major();
    mixed[0] = na_nil();
    mixed[1] = late;
    na_collect(false);
    NaStats joined = na_stats();
    assert(joined.objects == 34 && joined.minor_cycles == minor_before_join + 1);
    assert(joined.max_pause_ns >= joined.max_mark_end_ns);
    assert(na_index(mixed[1], na_int(0)).as.i == 789);
    na_leave(&mixed_frame);
    na_collect(true);
    assert(na_stats().objects == 0);

    // Alternate live and dead slots on each page, then refill while a major cycle runs.
    root[0] = na_array(NULL, 0);
    for (int i = 0; i < 4096; i++) {
        NaValue item = na_object(NULL, 0, 1);
        na_set_field(item, 0, na_int(i));
        na_append(root[0], item);
    }
    na_collect(true);
    for (int i = 0; i < 4096; i += 2) na_set_index(root[0], na_int(i), na_nil());
    na_request_major();
    for (int i = 0; i < 4096; i += 2) {
        NaValue item = na_object(NULL, 0, 1);
        na_set_field(item, 0, na_int(-i));
        na_set_index(root[0], na_int(i), item);
        na_append(root[0], item);
        na_safepoint();
    }
    na_collect(false);
    na_collect(true);
    assert(na_stats().objects == 4097 && na_length(root[0]).as.i == 6144);
    for (int i = 0; i < 4096; i++) {
        NaValue item = na_index(root[0], na_int(i));
        assert(na_field(item, 0).as.i == (i % 2 ? i : -i));
        if (i % 2 == 0) assert(na_equal(item, na_index(root[0], na_int(4096 + i / 2))));
    }

    // The marker reaches the destination before the intervening graph and the source.
    // Moving sole edges in both directions exercises insertion into already-traced parents.
    root[0] = na_array(NULL, 0);
    root[1] = na_array(NULL, 0);
    root[2] = na_array(NULL, 0);
    // Each child is reachable through just one mutable slot, alternating array and object fields.
    root[3] = na_object(NULL, 0, 512);
    root[4] = na_object(NULL, 0, 512);
    root[5] = na_object(NULL, 0, 0);
    uintptr_t identities[512];
    for (size_t i = 0; i < 512; i++) {
        NaValue bird = na_object(NULL, 0, 1);
        na_set_field(bird, 0, na_int((int64_t)i));
        identities[i] = (uintptr_t)bird.as.p;
        na_append(root[0], i % 2 ? na_nil() : bird);
        na_append(root[2], na_nil());
        if (i % 2) {
            na_set_field(root[3], i, bird);
            na_set_field(root[4], i, root[5]);
        }
    }
    for (int i = 0; i < 20000; i++) na_append(root[1], na_object(NULL, 0, 0));
    na_collect(true);
    for (int pass = 0; pass < 12; pass++) {
        size_t last = na_stats().major_cycles;
        na_request_major();
        for (int i = 0; i < 8; i++) sched_yield();
        NaValue src = root[pass % 2 == 0 ? 0 : 2], dst = root[pass % 2 == 0 ? 2 : 0];
        NaValue source_fields = root[3 + pass % 2], dest_fields = root[4 - pass % 2];
        for (size_t i = 0; i < 512; i++) {
            NaValue index = na_int((int64_t)i);
            if (i % 2) {
                na_set_field(dest_fields, i, na_field(source_fields, i));
                na_set_field(source_fields, i, i % 4 == 1 ? root[5] : na_nil());
            } else {
                na_set_index(dst, index, na_index(src, index));
                na_set_index(src, index, na_nil());
            }
            na_safepoint();
        }
        while (na_stats().major_cycles == last) { na_safepoint(); sched_yield(); }
        for (size_t i = 0; i < 512; i++) {
            NaValue bird = i % 2 ? na_field(dest_fields, i) : na_index(dst, na_int((int64_t)i));
            assert((uintptr_t)bird.as.p == identities[i] && na_field(bird, 0).as.i == (int64_t)i);
        }
    }
    memset(root, 0, sizeof root);
    na_collect(true);
    assert(na_stats().objects == 0);
    // An async request can finish inside a later explicit collection. The native caller
    // publishes this return value after the request and before the finishing handshake.
    NaValue returned = na_object(NULL, 0, 0);
    na_request_major();
    root[0] = returned;
    na_collect(false);
    assert(na_stats().objects == 1);
    root[0] = na_nil();
    na_collect(true);
    assert(na_stats().objects == 0);

    // Compiler-owned callers may be skipped only while suspended. Runtime
    // clients may retain aliases to arbitrary root slots in older raw frames.
    enum { STACK_ROOTS = 4096 };
    NaValue *frozen = calloc(STACK_ROOTS, sizeof *frozen);
    NaValue *shared = calloc(STACK_ROOTS, sizeof *shared);
    assert(frozen && shared);
    NaFrame raw_frame;
    NaLocalFrame caller, callee;
    na_enter(&raw_frame, shared, STACK_ROOTS, NULL);
    // Snapshot dense runs from three small object layouts, then replace one original C root.
    for (size_t i = 0; i < STACK_ROOTS; i++) {
        shared[i] = na_object(NULL, 0, 1 + (i / 64) % 3);
        na_set_field(shared[i], 0, na_int((int64_t)i));
    }
    NaValue replacement = na_object(NULL, 0, 1);
    na_set_field(replacement, 0, na_int(-1));
    size_t dense_cycle = na_stats().major_cycles;
    na_request_major();
    shared[STACK_ROOTS / 2] = replacement;
    while (na_stats().major_cycles == dense_cycle) { na_safepoint(); sched_yield(); }
    assert(na_stats().objects == STACK_ROOTS + 1);
    for (size_t i = 0; i < STACK_ROOTS; i++)
        assert(na_field(shared[i], 0).as.i == (i == STACK_ROOTS / 2 ? -1 : (int64_t)i));
    memset(shared, 0, STACK_ROOTS * sizeof *shared);
    na_collect(true);
    assert(na_stats().bytes == 0);

    // During an async-to-sync handoff the only surviving root moves into a raw frame.
    // The explicit major cycle must also discard every reference from the previous snapshot.
    for (int pass = 0; pass < 3; pass++) {
        NaValue old = na_object(NULL, 0, 0);
        for (size_t i = 0; i < STACK_ROOTS; i++) shared[i] = old;
        NaValue parent = na_object(NULL, 0, 1);
        NaValue child = na_object(NULL, 0, 1);
        na_set_field(child, 0, na_int(pass));
        na_set_field(parent, 0, child);
        na_request_major();
        memset(shared, 0, STACK_ROOTS * sizeof *shared);
        shared[STACK_ROOTS - 1] = parent;
        na_collect(true);
        assert(na_stats().objects == 2);
        assert(na_field(na_field(shared[STACK_ROOTS - 1], 0), 0).as.i == pass);
    }
    memset(shared, 0, STACK_ROOTS * sizeof *shared);
    na_collect(true);
    assert(na_stats().objects == 0);
    // Mark-start can observe an empty heap. Allocations born during that cycle remain live.
    size_t completed = na_stats().major_cycles;
    na_request_major();
    shared[STACK_ROOTS - 1] = na_object(NULL, 0, 1);
    na_set_field(shared[STACK_ROOTS - 1], 0, na_int(789));
    while (na_stats().major_cycles == completed) { na_safepoint(); sched_yield(); }
    assert(na_stats().objects == 1);
    assert(na_field(shared[STACK_ROOTS - 1], 0).as.i == 789);
    shared[STACK_ROOTS - 1] = na_nil();
    na_enter_local(&caller, frozen, STACK_ROOTS, NULL);
    for (size_t i = 0; i < STACK_ROOTS; i++) {
        frozen[i] = na_object(NULL, 0, 1);
        na_set_field(frozen[i], 0, na_int((int64_t)i));
    }
    for (int pass = 0; pass < 3; pass++) {
        NaValue current[1] = {na_nil()};
        na_enter_local(&callee, current, 1, NULL);
        na_collect(false);
        na_collect(false);
        na_collect(false);
        na_request_major();
        for (size_t i = 0; i < STACK_ROOTS; i++) {
            // Move a sole edge into a mutable older frame during marking.
            current[0] = na_field(frozen[i], 0);
            shared[i] = current[0];
            na_set_field(frozen[i], 0, na_nil());
        }
        na_collect(true);
        na_leave(&callee.frame);
        for (size_t i = 0; i < STACK_ROOTS; i++) {
            if (pass) assert(na_field(shared[i], 0).as.i == (int64_t)i);
            else assert(shared[i].as.i == (int64_t)i);
            frozen[i] = na_object(NULL, 0, 1);
            NaValue child = na_object(NULL, 0, 1);
            na_set_field(child, 0, na_int((int64_t)i));
            na_set_field(frozen[i], 0, child);
            shared[i] = na_nil();
        }
    }
    na_leave(&caller.frame);
    na_leave(&raw_frame);
    free(frozen);
    free(shared);
    na_collect(true);
    assert(na_stats().objects == 0);
    na_leave(&frame);
    na_shutdown();
    na_init();
    na_collect(true);
    na_shutdown();
    puts("runtime checks passed");
}
