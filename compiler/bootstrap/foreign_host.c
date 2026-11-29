#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

extern int32_t bird_count(int32_t);
extern char *bird_label(const char *, const char *);
extern char *bird_root(void);
extern char *bird_embedded(void);
extern double bird_float(float);
extern bool bird_match(int64_t, int8_t);
extern void bird_clear(void);
#ifdef _WIN32
extern bool na_library_shutdown(void);
#endif

int main(int argc, char **argv) {
    if (argc == 2) {
        char *invalid = strcmp(argv[1], "null") == 0 ? bird_label(NULL, "") :
                        strcmp(argv[1], "utf8") == 0 ? bird_label("\xff", "") : bird_embedded();
        free(invalid);
        return 8;
    }
    const char expected[] = "Pip\xf0\x9f\xa6\x9c";
    char *owned = bird_label("Pip", "\xf0\x9f\xa6\x9c");
    char *saved = bird_root();
    bird_clear();
    if (strcmp(owned, expected) || strcmp(saved, expected) || owned == saved) return 1;
    free(owned);
    free(saved);
    if (bird_count(3) != 3 || bird_count(-1) != 2 || !bird_match(-128, -128) || bird_float(1.5f) != 2.0) return 2;
#ifdef _WIN32
    if (!na_library_shutdown() || !na_library_shutdown() || bird_count(1) != 1 || !na_library_shutdown()) return 3;
#endif
    return 0;
}
