/* Load the cairn_sim shared library with dlopen(), as a host process would, and call
 * `version` and a `seek` on a fixture tape through the C ABI (src/ffi.rs).
 *
 *   cc -o dlopen_check dlopen_check.c -ldl
 *   ./dlopen_check /full/path/libcairn_sim.so tests/fixtures/first-floors.jsonl 6 v0.114.0
 *
 * Exits 0 when both calls return 0 and the seek answers with a save. */
#include <dlfcn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef int32_t (*call_fn)(const char *, const uint8_t *, size_t, uint8_t **, size_t *);
typedef void (*free_fn)(uint8_t *, size_t);

static call_fn call;
static free_fn release;

/* One call; prints the code and the first bytes of the response; returns the code (-1 if no response). */
static int run(const char *method, const char *req, const char *must_contain) {
    uint8_t *resp = NULL;
    size_t len = 0;
    int32_t code = call(method, (const uint8_t *)req, strlen(req), &resp, &len);
    if (!resp) { fprintf(stderr, "%s: no response buffer\n", method); return -1; }
    char *text = malloc(len + 1);
    memcpy(text, resp, len);
    text[len] = 0;
    release(resp, len);
    printf("%s -> %d, %zu bytes: %.300s%s\n", method, code, len, text, len > 300 ? "..." : "");
    if (code == 0 && must_contain && !strstr(text, must_contain)) {
        fprintf(stderr, "%s: response lacks %s\n", method, must_contain);
        code = -1;
    }
    free(text);
    return code;
}

int main(int argc, char **argv) {
    if (argc != 5) {
        fprintf(stderr, "usage: %s LIBRARY TAPE.jsonl FLOOR GAME_VERSION\n", argv[0]);
        return 2;
    }
    void *lib = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!lib) { fprintf(stderr, "dlopen: %s\n", dlerror()); return 1; }
    call = (call_fn)dlsym(lib, "cairn_sim_call");
    release = (free_fn)dlsym(lib, "cairn_sim_free");
    if (!call || !release) { fprintf(stderr, "dlsym: %s\n", dlerror()); return 1; }

    if (run("version", "{}", "\"engine_commit\"") != 0) return 1;

    FILE *f = fopen(argv[2], "rb");
    if (!f) { perror(argv[2]); return 1; }
    fseek(f, 0, SEEK_END);
    long n = ftell(f);
    fseek(f, 0, SEEK_SET);
    char *rows = malloc((size_t)n);
    if (fread(rows, 1, (size_t)n, f) != (size_t)n) { perror("read"); return 1; }
    fclose(f);

    /* {"rows": "<JSON-escaped JSONL>", "floor": N, "game_version": "..."} */
    char *req = malloc((size_t)n * 6 + 256);
    char *p = req + sprintf(req, "{\"rows\":\"");
    for (long i = 0; i < n; i++) {
        unsigned char c = (unsigned char)rows[i];
        /* 0x5c is the backslash, spelled as a number so no escaping layer can eat it. */
        if (c == '"' || c == 0x5c) { *p++ = 0x5c; *p++ = (char)c; }
        else if (c == 0x0a) { *p++ = 0x5c; *p++ = 'n'; }
        else if (c == 0x0d) { *p++ = 0x5c; *p++ = 'r'; }
        else if (c == 0x09) { *p++ = 0x5c; *p++ = 't'; }
        else if (c < 0x20) { *p++ = 0x5c; p += sprintf(p, "u%04x", c); }
        else *p++ = (char)c;
    }
    sprintf(p, "\",\"floor\":%d,\"game_version\":\"%s\"}", atoi(argv[3]), argv[4]);
    int code = run("seek", req, "\"save\"");
    free(req);
    free(rows);
    if (code != 0) return 1;
    puts("ok");
    return 0;
}
