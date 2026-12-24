// Holds bluetoothd's service names while bluetoothd is switched off, and answers as it does on a Mac without a Bluetooth
// controller.
//
// general.xpc: with nobody behind it, ContextStoreAgent and sharingd look the name up again without a pause, thousands of
// times a second, and keep launchd and logd busy with it (about 3 cores). Given a connection, they ask once and stop.
// Every message that wants an answer gets an empty one at once, because clients wait for it synchronously (WindowServer
// too); anything else is dropped. The connection stays open: closing it would make the client start over.
//
// le.att.xpc and classic.xpc: CoreBluetooth. A manager tells its program nothing before the first state message, and
// IOBluetooth waits for that without a time limit (System Settings > Siri never drew). What a program's own CoreBluetooth
// is sent on macOS 27.3 (26C62) in a VM without a controller: the state "unsupported" after the check-in, 12 as the
// result of message 12, and a controller that is off, without address or name, for message 7. No device is ever named,
// so there is nothing for a program without the user's Bluetooth permission to learn here.
//
// Nothing from the messages is stored or logged. No SDK needed: the few declarations are written out here, and
// libSystem.tbd lists the symbols (build.sh).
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
xpc_object_t xpc_dictionary_create(const char *const *, const xpc_object_t *, unsigned long);
long long xpc_dictionary_get_int64(xpc_object_t, const char *);
void xpc_dictionary_set_int64(xpc_object_t, const char *, long long);
void xpc_dictionary_set_bool(xpc_object_t, const char *, _Bool);
void xpc_dictionary_set_string(xpc_object_t, const char *, const char *);
void xpc_dictionary_set_value(xpc_object_t, const char *, xpc_object_t);
enum { LISTENER = 1 }; // XPC_CONNECTION_MACH_SERVICE_LISTENER
enum { CHECK_IN = 1, STATE = 6, CONTROLLER = 7, QUERY = 12 }; // kCBMsgId
enum { UNSUPPORTED = 2 };                                    // CBManagerState

static void send_state(xpc_object_t peer) {
	xpc_object_t m = xpc_dictionary_create(0, 0, 0), a = xpc_dictionary_create(0, 0, 0);
	xpc_dictionary_set_int64(a, "kCBMsgArgState", UNSUPPORTED);
	xpc_dictionary_set_int64(m, "kCBMsgId", STATE);
	xpc_dictionary_set_value(m, "kCBMsgArgs", a);
	xpc_connection_send_message(peer, m);
	xpc_release(a);
	xpc_release(m);
}

static void fill(xpc_object_t r, long long id) {
	if (id == QUERY) xpc_dictionary_set_int64(r, "kCBMsgArgResult", 12);
	if (id != CONTROLLER) return;
	xpc_dictionary_set_bool(r, "kCBMsgArgConnectableState", 0);
	xpc_dictionary_set_bool(r, "kCBMsgArgDiscoverableState", 0);
	xpc_dictionary_set_bool(r, "kCBMsgArgInquiryState", 0);
	xpc_dictionary_set_int64(r, "kCBMsgArgBTPowerState", 0);
	xpc_dictionary_set_string(r, "kCBMsgArgAddressString", "00:00:00:00:00:00");
	xpc_dictionary_set_string(r, "kCBMsgArgName", "");
}

static void serve(const char *name, _Bool core_bluetooth) {
	xpc_object_t l = xpc_connection_create_mach_service(name, &_dispatch_main_q, LISTENER);
	xpc_connection_set_event_handler(l, ^(xpc_object_t peer) {
		if (xpc_get_type(peer) != &_xpc_type_connection) return;
		xpc_connection_set_event_handler(peer, ^(xpc_object_t m) {
			if (xpc_get_type(m) != &_xpc_type_dictionary) return;
			long long id = core_bluetooth ? xpc_dictionary_get_int64(m, "kCBMsgId") : 0;
			if (id == CHECK_IN) send_state(peer);
			xpc_object_t r = xpc_dictionary_create_reply(m);
			if (!r) return;
			fill(r, id);
			xpc_connection_send_message(peer, r);
			xpc_release(r);
		});
		xpc_connection_resume(peer);
	});
	xpc_connection_resume(l);
}

int main(void) {
	serve("com.apple.server.bluetooth.general.xpc", 0);
	serve("com.apple.server.bluetooth.le.att.xpc", 1);
	serve("com.apple.server.bluetooth.classic.xpc", 1);
	dispatch_main();
}
