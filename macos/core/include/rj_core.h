// C ABI of the RJ Clipboard core (macos/core/src/lib.rs).
#ifndef RJ_CORE_H
#define RJ_CORE_H

typedef struct RjCore RjCore;

// Returns NULL when the history in `dir` cannot be opened.
RjCore *rj_open(const char *dir);
void rj_close(RjCore *core);
// Answers one JSON request. Free the result with rj_free.
char *rj_call(RjCore *core, const char *request);
void rj_free(char *text);

#endif
