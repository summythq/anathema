/* What WindowServer does with a HID plug-in: load it, run it on a thread, unload it, and only then does the thread end.
 * argv: the library, and what to leave out: "key" (threads never run its code), "hook" (no thread hook is called), "none" */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <pthread.h>
#include <semaphore.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>

/* libpthread's hook, which only macOS has. It is called with the thread still running, as there. */
typedef void (*hook_t)(unsigned, pthread_t, void *, size_t);
static hook_t hook;
hook_t pthread_introspection_hook_install(hook_t h) { hook_t old = hook; hook = h; return old; }
int pthread_main_np(void) { return 0; }

static const char *without;
static void (*use)(void);
static sem_t used, unloaded;
static void *worker(void *a) {
    if (hook && strcmp(without, "hook")) hook(2 /* START */, pthread_self(), 0, 0);
    if (strcmp(without, "key")) use();
    sem_post(&used);
    sem_wait(&unloaded);
    if (hook && strcmp(without, "hook")) hook(3 /* TERMINATE */, pthread_self(), 0, 0);
    return 0; /* and now the destructor of the runtime's key */
}

int main(int argc, char **argv) {
    without = argv[2];
    void *h = dlopen(argv[1], RTLD_LAZY);
    if (!h || !(use = (void (*)(void))dlsym(h, "use"))) return printf("%s\n", dlerror()), 2;
    if (!hook) return printf("the runtime installed no thread hook\n"), 2;
    /* the runtime's report of a crash is not what this is about */
    signal(SIGSEGV, SIG_DFL), signal(SIGBUS, SIG_DFL), signal(SIGILL, SIG_DFL);
    sem_init(&used, 0, 0), sem_init(&unloaded, 0, 0);
    pthread_t t;
    pthread_create(&t, 0, worker, 0);
    sem_wait(&used);
    if (dlclose(h)) return printf("%s\n", dlerror()), 2;
    sem_post(&unloaded);
    pthread_join(t, 0);
    printf("ok\n");
    return 0;
}
