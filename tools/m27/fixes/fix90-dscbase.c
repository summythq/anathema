// print the dyld shared cache base and size of this boot (same for every process), so a frozen guest's user
// return addresses can be mapped to cache offsets
#include <stdio.h>
#include <stddef.h>
extern const void *_dyld_get_shared_cache_range(size_t *length);
int main(void) { size_t n = 0; const void *b = _dyld_get_shared_cache_range(&n); printf("%p %zx\n", b, n); return 0; }
