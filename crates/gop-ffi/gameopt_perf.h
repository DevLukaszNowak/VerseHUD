#ifndef GAMEOPT_PERF_H
#define GAMEOPT_PERF_H
#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif
typedef struct GopSession GopSession;
uint32_t gop_abi_version(void);
GopSession *gop_open(const char *path);
// concurrent readers must finish before close
void gop_close(GopSession *session);
char *gop_metrics(const GopSession *session, uint64_t start_ns, uint64_t end_ns, double factor, double excess_ms);
char *gop_chart(const GopSession *session, uint64_t start_ns, uint64_t end_ns, size_t columns);
char *gop_compare(const GopSession *const *a, size_t na, const GopSession *const *b, size_t nb);
int gop_export(const GopSession *session, const char *format, const char *path);
int gop_render(const GopSession *session, const char *scene, const char *path, uint32_t width, const char *title, const char *subtitle, const char *author);
void gop_free(char *result);
// borrowed thread-local message, valid until the next error in this thread
const char *gop_last_error(void);
#ifdef __cplusplus
}
#endif
#endif
