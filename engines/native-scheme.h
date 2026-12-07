#ifndef SCRIPT_BENCH_NATIVE_SCHEME_H
#define SCRIPT_BENCH_NATIVE_SCHEME_H

#include <stddef.h>
#include <stdint.h>

/* The CLI calls these on one thread. A successful load owns a rooted entry. */
enum sb_host_api { SB_BASIC = 0, SB_LEDGER = 1, SB_GAMEPLAY = 2, SB_METERED_LEDGER = 3 };
struct sb_string { const char *data; size_t length; };
struct sb_row { const struct sb_string *fields; size_t count; };
typedef void (*sb_text_sink)(void *context, const char *data, size_t length);

void *sb_load(const char *source, int host, char *error, size_t error_size);
int sb_call(void *entry, int32_t n, const int32_t *items, size_t count, int events,
            int32_t *result, char *error, size_t error_size);
/* The sink receives NULL at the start of each row, then one call per UTF-8 field. */
int sb_call_rows(void *entry, int32_t n, const struct sb_row *rows, size_t count,
                 sb_text_sink sink, void *context, char *error, size_t error_size);
int sb_call_vectors(void *entry, int32_t n, const double (*rows)[6], size_t count,
                    double (*result)[2], char *error, size_t error_size);
void sb_input_ready(void);
void sb_output_ready(void);
void sb_release(void *entry);
int32_t sb_host_step(int32_t value, int32_t index);
int32_t sb_host_authorize(int32_t sender, int32_t proposed);
int32_t sb_host_audit(int32_t index, int32_t balance);
int32_t sb_host_lookup(int32_t worker, int32_t field);
int32_t sb_host_command(int32_t worker, int32_t command);

#endif
