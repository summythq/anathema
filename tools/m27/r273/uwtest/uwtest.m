// uwtest: throw an ObjC exception ("unrecognized selector"), optionally through a libdispatch frame.
//  a = uncaught, through dispatch_sync_f   -> want SIGABRT with the reason (rc 134); broken cache: SIGSEGV (rc 139)
//  b = @catch above dispatch_sync_f        -> want "caught (through dispatch)", rc 0; broken cache: SIGSEGV
//  c = @catch without dispatch (control)   -> "caught (no dispatch)", rc 0
// Declarations by hand so it builds without an SDK (build.sh).
typedef struct dispatch_queue_s *dispatch_queue_t;
extern dispatch_queue_t dispatch_queue_create(const char *, void *);
extern void dispatch_sync_f(dispatch_queue_t, void *, void (*)(void *));
extern id objc_getClass(const char *);
extern void *sel_registerName(const char *);
extern id objc_msgSend(id, void *, ...);
extern int printf(const char *, ...);
extern int fflush(void *);
extern int strcmp(const char *, const char *);
extern double CFAbsoluteTimeGetCurrent(void);

static void boom(void *ctx) {
    id o = objc_msgSend(objc_getClass("NSObject"), sel_registerName("new"));
    printf("throwing...\n"); fflush(0);
    objc_msgSend(o, sel_registerName("noSuchSelector"));  // doesNotRecognizeSelector -> objc_exception_throw
    printf("ERROR: not thrown\n");
}

int main(int argc, char **argv) {
    CFAbsoluteTimeGetCurrent();  // load CoreFoundation (its forwarding handler raises the exception)
    const char *m = argc > 1 ? argv[1] : "a";
    dispatch_queue_t q = dispatch_queue_create("uwtest", 0);
    if (!strcmp(m, "a")) { dispatch_sync_f(q, 0, boom); return 3; }
    if (!strcmp(m, "b")) {
        @try { dispatch_sync_f(q, 0, boom); } @catch (id e) { printf("caught (through dispatch)\n"); return 0; }
        return 4;
    }
    @try { boom(0); } @catch (id e) { printf("caught (no dispatch)\n"); return 0; }
    return 5;
}
