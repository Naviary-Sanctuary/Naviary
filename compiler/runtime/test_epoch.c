// Include the private state to reach the 64-bit boundary in a finite test.
#include "naviary.c"
#include <assert.h>

int main(void) {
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
    na_shutdown();
    return 0;
}
