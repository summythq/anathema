/* libpthread introspection hook: events CREATE 1, START 2, TERMINATE 3, DESTROY 4. */
#include "../pthread.h"
#ifndef SDKFREE_PTHREAD_INTROSPECTION_H
#define SDKFREE_PTHREAD_INTROSPECTION_H
#define PTHREAD_INTROSPECTION_THREAD_CREATE 1
#define PTHREAD_INTROSPECTION_THREAD_START 2
#define PTHREAD_INTROSPECTION_THREAD_TERMINATE 3
#define PTHREAD_INTROSPECTION_THREAD_DESTROY 4
typedef void (*pthread_introspection_hook_t)(unsigned int event, pthread_t thread, void *addr, size_t size);
pthread_introspection_hook_t pthread_introspection_hook_install(pthread_introspection_hook_t hook);
#endif
