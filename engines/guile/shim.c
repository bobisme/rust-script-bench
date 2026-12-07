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

static SCM host_lookup(SCM worker, SCM field) {
    return scm_from_int32(sb_host_lookup(scm_to_int32(worker), scm_to_int32(field)));
}

static SCM host_command(SCM worker, SCM command) {
    return scm_from_int32(sb_host_command(scm_to_int32(worker), scm_to_int32(command)));
}

static void define_callback(SCM module, const char *name, scm_t_subr function) {
    SCM callback = scm_c_make_gsubr(name, 2, 0, 0, function);
    scm_module_define(module, scm_from_utf8_symbol(name), callback);
}

struct load_request {
    const char *source;
    int host;
};

static SCM load(void *data) {
    const struct load_request *request = data;
    SCM fresh_module = scm_c_public_ref("guile", "make-fresh-user-module");
    SCM module = scm_call_0(fresh_module);
    define_callback(module, "host-step", (scm_t_subr)host_step);
    if (request->host == SB_LEDGER || request->host == SB_METERED_LEDGER) {
        define_callback(module, "host-authorize", (scm_t_subr)host_authorize);
        define_callback(module, "host-audit", (scm_t_subr)host_audit);
    }
    if (request->host == SB_GAMEPLAY) {
        define_callback(module, "host-lookup", (scm_t_subr)host_lookup);
        define_callback(module, "host-command", (scm_t_subr)host_command);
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
    if (request->host == SB_METERED_LEDGER) {
        SCM limit = scm_c_public_ref("ice-9 sandbox", "call-with-time-limit");
        SCM wrapper = scm_c_eval_string(
            "(lambda (entry limit) "
            "  (lambda (n items) "
            "    (limit 0.002 (lambda () (entry n items)) "
            "      (lambda () (throw 'execution-budget)))))");
        entry = scm_call_2(wrapper, entry, limit);
    }
    return entry;
}

struct program {
    SCM entry;
};

void *sb_load(const char *source, int host, char *message, size_t size) {
    static int initialized;
    if (!initialized) {
        scm_init_guile();
        initialized = 1;
    }
    struct error_buffer error = { message, size };
    struct load_request request = { source, host };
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

struct text_call {
    SCM entry;
    int32_t n;
    const struct sb_row *rows;
    size_t count;
    sb_text_sink sink;
    void *context;
};

static SCM invoke_rows(void *data) {
    const struct text_call *call = data;
    SCM items = SCM_EOL;
    for (size_t i = call->count; i > 0; i--) {
        const struct sb_row *row = &call->rows[i - 1];
        SCM record = SCM_EOL;
        for (size_t field = row->count; field > 0; field--) {
            const struct sb_string *text = &row->fields[field - 1];
            record = scm_cons(scm_from_utf8_stringn(text->data, text->length), record);
        }
        items = scm_cons(record, items);
    }
    sb_input_ready();
    SCM rows = scm_call_2(call->entry, scm_from_int32(call->n), items);
    sb_output_ready();
    for (; scm_is_pair(rows); rows = scm_cdr(rows)) {
        call->sink(call->context, NULL, 0);
        SCM row = scm_car(rows);
        for (; scm_is_pair(row); row = scm_cdr(row)) {
            size_t length;
            char *text = scm_to_utf8_stringn(scm_car(row), &length);
            call->sink(call->context, text, length);
            free(text);
        }
        if (!scm_is_null(row)) scm_misc_error("run", "expected a text row", SCM_EOL);
    }
    if (!scm_is_null(rows)) scm_misc_error("run", "expected a list of text rows", SCM_EOL);
    return SCM_BOOL_T;
}

int sb_call_rows(void *entry, int32_t n, const struct sb_row *rows, size_t count,
                 sb_text_sink sink, void *context, char *message, size_t size) {
    struct text_call call = { ((struct program *)entry)->entry, n, rows, count, sink, context };
    struct error_buffer error = { message, size };
    return scm_is_true(scm_c_catch(SCM_BOOL_T, invoke_rows, &call, report_error, &error, NULL, NULL));
}

struct vector_call {
    SCM entry;
    int32_t n;
    const double (*rows)[6];
    size_t count;
    double (*result)[2];
};

static SCM invoke_vectors(void *data) {
    const struct vector_call *call = data;
    SCM items = SCM_EOL;
    for (size_t i = call->count; i > 0; i--) {
        SCM record = SCM_EOL;
        for (size_t field = 6; field > 0; field--) {
            record = scm_cons(scm_from_double(call->rows[i - 1][field - 1]), record);
        }
        items = scm_cons(record, items);
    }
    SCM rows = scm_call_2(call->entry, scm_from_int32(call->n), items);
    for (size_t i = 0; i < call->count; i++) {
        if (!scm_is_pair(rows)) scm_misc_error("run", "missing result vector", SCM_EOL);
        SCM row = scm_car(rows);
        for (size_t j = 0; j < 2; j++) {
            if (!scm_is_pair(row)) scm_misc_error("run", "missing vector component", SCM_EOL);
            call->result[i][j] = scm_to_double(scm_car(row));
            row = scm_cdr(row);
        }
        if (!scm_is_null(row)) scm_misc_error("run", "expected two vector components", SCM_EOL);
        rows = scm_cdr(rows);
    }
    if (!scm_is_null(rows)) scm_misc_error("run", "too many result vectors", SCM_EOL);
    return SCM_BOOL_T;
}

int sb_call_vectors(void *entry, int32_t n, const double (*rows)[6], size_t count,
                    double (*result)[2], char *message, size_t size) {
    struct vector_call call = { ((struct program *)entry)->entry, n, rows, count, result };
    struct error_buffer error = { message, size };
    return scm_is_true(scm_c_catch(SCM_BOOL_T, invoke_vectors, &call, report_error, &error, NULL, NULL));
}

void sb_release(void *entry) {
    struct program *program = entry;
    scm_gc_unprotect_object(program->entry);
    free(program);
}
