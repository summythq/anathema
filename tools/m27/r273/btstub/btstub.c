// Holds bluetoothd's service name while bluetoothd is switched off, and answers "nothing here".
//
// With nobody behind com.apple.server.bluetooth.general.xpc, ContextStoreAgent and sharingd look the name up again
// without a pause, thousands of times a second, and keep launchd and logd busy with it (about 3 cores). Given a
// connection, they ask once and stop. Every message that wants an answer gets an empty one at once, because clients
// wait for it synchronously (WindowServer too); anything else is dropped. The connection stays open: closing it would
// make the client start over. Nothing is read from the messages, stored or logged.
//
// No SDK needed: the few declarations are written out here, and libSystem.tbd lists the symbols (build.sh).
typedef void *xpc_object_t;
struct _xpc_type_s;
extern const struct _xpc_type_s _xpc_type_connection, _xpc_type_dictionary;
extern struct dispatch_queue_s _dispatch_main_q;
const struct _xpc_type_s *xpc_get_type(xpc_object_t);
xpc_object_t xpc_connection_create_mach_service(const char *, struct dispatch_queue_s *, unsigned long long);
void xpc_connection_set_event_handler(xpc_object_t, void (^)(xpc_object_t));
void xpc_connection_resume(xpc_object_t);
void xpc_connection_send_message(xpc_object_t, xpc_object_t);
xpc_object_t xpc_dictionary_create_reply(xpc_object_t);
void xpc_release(xpc_object_t);
void dispatch_main(void) __attribute__((noreturn));
enum { LISTENER = 1 }; // XPC_CONNECTION_MACH_SERVICE_LISTENER

int main(void) {
	xpc_object_t l = xpc_connection_create_mach_service("com.apple.server.bluetooth.general.xpc", &_dispatch_main_q, LISTENER);
	xpc_connection_set_event_handler(l, ^(xpc_object_t peer) {
		if (xpc_get_type(peer) != &_xpc_type_connection) return;
		xpc_connection_set_event_handler(peer, ^(xpc_object_t m) {
			if (xpc_get_type(m) != &_xpc_type_dictionary) return;
			xpc_object_t r = xpc_dictionary_create_reply(m);
			if (!r) return;
			xpc_connection_send_message(peer, r);
			xpc_release(r);
		});
		xpc_connection_resume(peer);
	});
	xpc_connection_resume(l);
	dispatch_main();
}
