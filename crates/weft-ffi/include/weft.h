/* SPDX-License-Identifier: MIT OR Apache-2.0 */
/* Weft C ABI. JSON in, JSON out; no callbacks, no I/O. */
#ifndef WEFT_H
#define WEFT_H
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif

/* Calls the named Weft operation with a NUL-terminated UTF-8 JSON input.
 * Returns a NUL-terminated UTF-8 JSON string owned by Weft; release it with
 * weft_free. Never returns NULL. Invalid arguments and internal panics yield
 * an error envelope {"outcome":"error",...} when unwinding is enabled.
 * WebAssembly builds abort on panic and trap instead; the host must close that
 * instance after a trap. */
char *weft_call(const char *name, const char *input);

/* Reserve and release `size` bytes for callers that cannot pass native
 * pointers. Release with the same size. Both functions accept a zero size. */
unsigned char *weft_alloc(size_t size);
void weft_dealloc(unsigned char *ptr, size_t size);

/* Releases a string returned by weft_call. Accepts NULL. */
void weft_free(char *output);

/* Returns the truss-host protocol string, e.g. "truss-host/0.3".
 * Static storage; do not free. */
const char *weft_truss_host_protocol(void);

#ifdef __cplusplus
}
#endif
#endif
