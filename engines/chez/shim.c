#include "../native-scheme.h"
#include <scheme.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* Handle Scheme conditions in Scheme, before returning through the C/Rust ABI.
 * The loader and entry wrappers always return (success? . value-or-message). */
static const char loader_source[] =
    "(lambda (source host) "
    "  (define (failure c) "
    "    (cons #f (string->utf8 "
    "      (if (message-condition? c) (condition-message c) \"Scheme condition\")))) "
    "  (define (int32? n) (and (integer? n) (exact? n) (<= -2147483648 n 2147483647))) "
    "  (define (bind! env name callback) "
    "    (define-top-level-value name "
    "      (lambda (a b) "
    "        (unless (and (int32? a) (int32? b)) "
    "          (error name \"expected two 32-bit exact integers\")) "
    "        (callback a b)) env)) "
    "  (guard (c (else (failure c))) "
    "    (let* ((env (copy-environment (scheme-environment))) "
    "           (port (open-input-string source)) "
    "           (form (read port))) "
    "      (unless (eof-object? (read port)) (error 'load \"extra input after script\")) "
    "      (bind! env 'host-step (foreign-procedure \"sb_host_step\" (integer-32 integer-32) integer-32)) "
    "      (when (or (= host 1) (= host 3)) "
    "        (bind! env 'host-authorize (foreign-procedure \"sb_host_authorize\" (integer-32 integer-32) integer-32)) "
    "        (bind! env 'host-audit (foreign-procedure \"sb_host_audit\" (integer-32 integer-32) integer-32))) "
    "      (when (= host 2) "
    "        (bind! env 'host-lookup (foreign-procedure \"sb_host_lookup\" (integer-32 integer-32) integer-32)) "
    "        (bind! env 'host-command (foreign-procedure \"sb_host_command\" (integer-32 integer-32) integer-32))) "
    "      (let ((entry (eval form env))) "
    "        (unless (procedure? entry) (error 'load \"run must be a procedure\")) "
    "        (cons #t (lambda (n items text?) "
    "          (guard (c (else (failure c))) "
    "            (let ((value (if (= host 3) "
    "                ((make-engine (lambda () (entry n items))) 8000 "
    "                  (lambda (remaining answer) answer) "
    "                  (lambda (expired) (error 'run \"execution budget exhausted\"))) "
    "                (entry n items)))) "
    "              (if text? "
    "                  (cons #t value) "
    "                  (begin "
    "                    (unless (int32? value) (error 'run \"expected a 32-bit exact integer\")) "
    "                    (cons #t value)))))))))))";

static ptr loader;
static ptr encode_text;

static const char encode_text_source[] =
    "(lambda (rows) "
    "  (guard (c (else (cons #f (string->utf8 \"expected string rows\")))) "
    "    (cons #t (map (lambda (row) (map string->utf8 row)) rows))))";

static void initialize(void) {
    Sscheme_init(NULL);
    Sregister_boot_file(SB_PETITE_BOOT);
    Sregister_boot_file(SB_SCHEME_BOOT);
    Sbuild_heap(NULL, NULL);
    Sforeign_symbol("sb_host_step", (void *)sb_host_step);
    Sforeign_symbol("sb_host_authorize", (void *)sb_host_authorize);
    Sforeign_symbol("sb_host_audit", (void *)sb_host_audit);
    Sforeign_symbol("sb_host_lookup", (void *)sb_host_lookup);
    Sforeign_symbol("sb_host_command", (void *)sb_host_command);

    ptr eval = Stop_level_value(Sstring_to_symbol("eval"));
    ptr read = Stop_level_value(Sstring_to_symbol("read"));
    ptr open = Stop_level_value(Sstring_to_symbol("open-input-string"));
    ptr port = Scall1(open, Sstring(loader_source));
    ptr form = Scall1(read, port);
    loader = Scall1(eval, form);
    Slock_object(loader);
    port = Scall1(open, Sstring(encode_text_source));
    form = Scall1(read, port);
    encode_text = Scall1(eval, form);
    Slock_object(encode_text);
}

static int unwrap(ptr response, ptr *result, char *message, size_t size) {
    if (Spairp(response)) {
        ptr value = Scdr(response);
        if (Scar(response) == Strue) {
            *result = value;
            return 1;
        }
        if (Sbytevectorp(value) && Sbytevector_length(value) > 0) {
            size_t count = (size_t)Sbytevector_length(value);
            if (count >= size) count = size - 1;
            memcpy(message, Sbytevector_data(value), count);
            message[count] = '\0';
            return 0;
        }
    }
    snprintf(message, size, "Chez Scheme call failed");
    return 0;
}

struct program {
    ptr entry;
};

void *sb_load(const char *source, int host, char *message, size_t size) {
    if (!loader) {
        if (strcmp(Skernel_version(), VERSION) != 0) {
            snprintf(message, size, "Chez kernel version does not match scheme.h");
            return NULL;
        }
        initialize();
    }
    ptr entry;
    ptr response = Scall2(loader, Sstring_utf8(source, strlen(source)), Sinteger32(host));
    if (!unwrap(response, &entry, message, size)) return NULL;

    struct program *program = malloc(sizeof(*program));
    if (!program) {
        snprintf(message, size, "could not allocate Chez program handle");
        return NULL;
    }
    Slock_object(entry);
    program->entry = entry;
    return program;
}

int sb_call(void *entry, int32_t n, const int32_t *items, size_t count, int events,
            int32_t *result, char *message, size_t size) {
    /* Allocation here is on the active Chez thread. The runtime can collect
     * during the call, when the completed list is an argument on its stack. */
    ptr list = Snil;
    if (events) {
        const int32_t (*rows)[3] = (const int32_t (*)[3])items;
        for (size_t i = count; i > 0; i--) {
            const int32_t *row = rows[i - 1];
            ptr record = Snil;
            for (size_t field = 3; field > 0; field--) {
                record = Scons(Sinteger32(row[field - 1]), record);
            }
            list = Scons(record, list);
        }
    } else {
        for (size_t i = count; i > 0; i--) {
            list = Scons(Sinteger32(items[i - 1]), list);
        }
    }
    ptr value;
    ptr response = Scall3(((struct program *)entry)->entry, Sinteger32(n), list, Sfalse);
    if (!unwrap(response, &value, message, size)) return 0;
    *result = Sinteger32_value(value);
    return 1;
}

int sb_call_rows(void *entry, int32_t n, const struct sb_row *rows, size_t count,
                 sb_text_sink sink, void *context, char *message, size_t size) {
    ptr items = Snil;
    for (size_t i = count; i > 0; i--) {
        const struct sb_row *row = &rows[i - 1];
        ptr record = Snil;
        for (size_t field = row->count; field > 0; field--) {
            const struct sb_string *text = &row->fields[field - 1];
            record = Scons(Sstring_utf8(text->data, text->length), record);
        }
        items = Scons(record, items);
    }
    ptr output;
    sb_input_ready();
    ptr response = Scall3(((struct program *)entry)->entry, Sinteger32(n), items, Strue);
    sb_output_ready();
    if (!unwrap(response, &output, message, size)) return 0;
    response = Scall1(encode_text, output);
    if (!unwrap(response, &output, message, size)) return 0;
    for (; output != Snil; output = Scdr(output)) {
        sink(context, NULL, 0);
        for (ptr row = Scar(output); row != Snil; row = Scdr(row)) {
            ptr field = Scar(row);
            sink(context, (const char *)Sbytevector_data(field), (size_t)Sbytevector_length(field));
        }
    }
    return 1;
}

int sb_call_vectors(void *entry, int32_t n, const double (*rows)[6], size_t count,
                    double (*result)[2], char *message, size_t size) {
    ptr items = Snil;
    for (size_t i = count; i > 0; i--) {
        ptr record = Snil;
        for (size_t field = 6; field > 0; field--) {
            record = Scons(Sflonum(rows[i - 1][field - 1]), record);
        }
        items = Scons(record, items);
    }
    ptr output;
    ptr response = Scall3(((struct program *)entry)->entry, Sinteger32(n), items, Strue);
    if (!unwrap(response, &output, message, size)) return 0;
    for (size_t i = 0; i < count; i++) {
        if (!Spairp(output)) goto wrong_shape;
        ptr row = Scar(output);
        for (size_t j = 0; j < 2; j++) {
            if (!Spairp(row)) goto wrong_shape;
            ptr field = Scar(row);
            if (Sflonump(field)) result[i][j] = Sflonum_value(field);
            else if (Sfixnump(field)) result[i][j] = (double)Sfixnum_value(field);
            else goto wrong_shape;
            row = Scdr(row);
        }
        if (row != Snil) goto wrong_shape;
        output = Scdr(output);
    }
    if (output == Snil) return 1;
wrong_shape:
    snprintf(message, size, "expected one two-component vector per input row");
    return 0;
}

void sb_release(void *entry) {
    struct program *program = entry;
    Sunlock_object(program->entry);
    free(program);
}
