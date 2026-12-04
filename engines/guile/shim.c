#include "../native-scheme.h"
#include <libguile.h>
#include <stdio.h>
#include <stdlib.h>

struct error_buffer {
    char *data;
    size_t size;
};

static SCM report_error(void *data, SCM key, SCM arguments) {
    (void)arguments;
    struct error_buffer *error = data;
    char *name = scm_is_symbol(key)
        ? scm_to_utf8_string(scm_symbol_to_string(key))
        : NULL;
    snprintf(error->data, error->size, "Guile exception: %s", name ? name : "unknown");
    free(name);
    return SCM_BOOL_F;
}

static SCM host_step(SCM value, SCM index) {
    return scm_from_int32(sb_host_step(scm_to_int32(value), scm_to_int32(index)));
}

static SCM host_authorize(SCM sender, SCM proposed) {
    return scm_from_int32(sb_host_authorize(scm_to_int32(sender), scm_to_int32(proposed)));
}

static SCM host_audit(SCM index, SCM balance) {
    return scm_from_int32(sb_host_audit(scm_to_int32(index), scm_to_int32(balance)));
}

static void define_callback(SCM module, const char *name, scm_t_subr function) {
    SCM callback = scm_c_make_gsubr(name, 2, 0, 0, function);
    scm_module_define(module, scm_from_utf8_symbol(name), callback);
}

struct load_request {
    const char *source;
    int events;
};

static SCM load(void *data) {
    const struct load_request *request = data;
    SCM fresh_module = scm_c_public_ref("guile", "make-fresh-user-module");
    SCM module = scm_call_0(fresh_module);
    define_callback(module, "host-step", (scm_t_subr)host_step);
    if (request->events) {
        define_callback(module, "host-authorize", (scm_t_subr)host_authorize);
        define_callback(module, "host-audit", (scm_t_subr)host_audit);
    }

    SCM port = scm_open_input_string(scm_from_utf8_string(request->source));
    SCM form = scm_read(port);
    if (!scm_is_true(scm_eof_object_p(scm_read(port)))) {
        scm_misc_error("load", "extra input after script", SCM_EOL);
    }
    SCM compiler = scm_c_public_ref("system base compile", "compile");
    SCM entry = scm_call_3(compiler, form, scm_from_utf8_keyword("env"), module);
    if (!scm_is_true(scm_procedure_p(entry))) {
        scm_misc_error("load", "run must be a procedure", SCM_EOL);
    }
    return entry;
}

struct program {
    SCM entry;
};

void *sb_load(const char *source, int events, char *message, size_t size) {
    static int initialized;
    if (!initialized) {
        scm_init_guile();
        initialized = 1;
    }
    struct error_buffer error = { message, size };
    struct load_request request = { source, events };
    SCM entry = scm_c_catch(SCM_BOOL_T, load, &request, report_error, &error, NULL, NULL);
    if (scm_is_false(entry)) return NULL;

    struct program *program = malloc(sizeof(*program));
    if (!program) {
        snprintf(message, size, "could not allocate Guile program handle");
        return NULL;
    }
    program->entry = scm_gc_protect_object(entry);
    return program;
}

struct call {
    SCM entry;
    int32_t n;
    const int32_t *items;
    size_t count;
    int events;
    int32_t *result;
};

static SCM invoke(void *data) {
    const struct call *call = data;
    SCM list = SCM_EOL;
    if (call->events) {
        const int32_t (*events)[3] = (const int32_t (*)[3])call->items;
        for (size_t i = call->count; i > 0; i--) {
            const int32_t *row = events[i - 1];
            SCM record = scm_list_3(scm_from_int32(row[0]), scm_from_int32(row[1]), scm_from_int32(row[2]));
            list = scm_cons(record, list);
        }
    } else {
        for (size_t i = call->count; i > 0; i--) {
            list = scm_cons(scm_from_int32(call->items[i - 1]), list);
        }
    }
    SCM value = scm_call_2(call->entry, scm_from_int32(call->n), list);
    *call->result = scm_to_int32(value);
    return SCM_BOOL_T;
}

int sb_call(void *entry, int32_t n, const int32_t *items, size_t count, int events,
            int32_t *result, char *message, size_t size) {
    struct call call = { ((struct program *)entry)->entry, n, items, count, events, result };
    struct error_buffer error = { message, size };
    SCM ok = scm_c_catch(SCM_BOOL_T, invoke, &call, report_error, &error, NULL, NULL);
    return scm_is_true(ok);
}

void sb_release(void *entry) {
    struct program *program = entry;
    scm_gc_unprotect_object(program->entry);
    free(program);
}
