#ifndef SCRIPT_BENCH_NATIVE_SCHEME_H
#define SCRIPT_BENCH_NATIVE_SCHEME_H

#include <stddef.h>
#include <stdint.h>

/* The CLI calls these on one thread. A successful load owns a rooted entry. */
void *sb_load(const char *source, int events, char *error, size_t error_size);
int sb_call(void *entry, int32_t n, const int32_t *items, size_t count, int events,
            int32_t *result, char *error, size_t error_size);
void sb_release(void *entry);
int32_t sb_host_step(int32_t value, int32_t index);
int32_t sb_host_authorize(int32_t sender, int32_t proposed);
int32_t sb_host_audit(int32_t index, int32_t balance);

#endif
