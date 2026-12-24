// Answers in softwareupdated's place, which every install switches off: an Apple update would overwrite
// the recompiled system.
//
// With nobody behind com.apple.softwareupdated, SoftwareUpdate.framework asks about 10 times a second how far its scan
// is, for as long as the program is open: from Safari's first window on, and from System Settings > Software Update,
// which never gets past "Checking for updates". An empty reply (as ../btstub sends) doesn't end that, because the
// framework reads it as an error; it stops on a proper answer. A program asks first whether it should look for updates
// at all: Safari is told no, as on a Mac that has looked before; System Settings is told yes, and its scan ends with
// an error. "No updates" would have the page say "Your Mac is up to date", which isn't known here. With the error it
// shows the two lines the installer puts there (software_update_strings in anathema-rootapply): updates come with Anathema.
//
// This program can't start an update: it knows the calls below and nothing else, downloads nothing, opens no files,
// starts nothing and runs as nobody. A call it doesn't know is refused by NSXPCConnection. Two lists of calls, one for
// each name; they are those that Safari, System Settings, App Store, `softwareupdate -l` and the accessory updater
// were seen to send. com.apple.sumaccontroller, softwareupdated's third name, stays without an owner: nobody asked.
//
// No SDK needed: the few declarations are written out here, and the .tbd files list the symbols (build.sh).
typedef signed char BOOL;
typedef unsigned long NSUInteger;
typedef long NSInteger;
#define nil ((id)0)

@class NSString, NSURL, NSData, NSDate, Protocol;
__attribute__((objc_root_class)) @interface NSObject { Class isa; }
+ (id)alloc;
- (id)init;
@end
@interface NSArray : NSObject
+ (id)array;
@end
@interface NSDictionary : NSObject
+ (id)dictionaryWithObject:(id)o forKey:(id)k;
@end
@interface NSError : NSObject
+ (id)errorWithDomain:(NSString *)d code:(NSInteger)c userInfo:(NSDictionary *)u;
@end
@interface NSXPCInterface : NSObject
+ (NSXPCInterface *)interfaceWithProtocol:(Protocol *)p;
@end
@interface NSXPCConnection : NSObject
- (void)setExportedInterface:(NSXPCInterface *)i;
- (void)setExportedObject:(id)o;
- (void)resume;
@end
@interface NSXPCListener : NSObject
- (id)initWithMachServiceName:(NSString *)name;
- (void)setDelegate:(id)d;
- (void)resume;
@end
void dispatch_main(void) __attribute__((noreturn));
unsigned long long dispatch_time(unsigned long long when, long long ns);
struct dispatch_queue_s *dispatch_get_global_queue(long priority, unsigned long flags);
void dispatch_after(unsigned long long when, struct dispatch_queue_s *q, void (^b)(void));

@protocol NSCoding
- (id)initWithCoder:(id)c;
- (void)encodeWithCoder:(id)c;
@end
@protocol NSSecureCoding <NSCoding>
+ (BOOL)supportsSecureCoding;
@end
// Three classes of the framework that the calls name. Only the names matter: what a client puts into its options isn't
// read, and none of these is ever sent back.
@interface SUOSUScanOptions : NSObject <NSSecureCoding>
@end
@implementation SUOSUScanOptions
+ (BOOL)supportsSecureCoding { return 1; }
- (id)initWithCoder:(id)c { return [self init]; }
- (void)encodeWithCoder:(id)c {}
@end
@interface SUMacControllerDescriptor : SUOSUScanOptions
@end
@implementation SUMacControllerDescriptor
@end
@interface SUUpdateStatus : SUOSUScanOptions
@end
@implementation SUUpdateStatus
@end

@protocol Updates // com.apple.softwareupdated
- (void)availableUpdatesOfType:(NSInteger)t withState:(NSInteger)s filteredByState:(NSUInteger)f filterDeferred:(BOOL)d
	filterDuplicates:(BOOL)u reply:(void (^)(NSArray *, NSArray *, BOOL))r;
- (void)productsInActiveForegroundTransactions:(void (^)(NSArray *))r;
- (void)progressForRefreshOfAvailableUpdatesWithReply:(void (^)(double))r;
- (void)refreshAvailableUpdates:(BOOL)force preferredLocalizations:(NSArray *)l limitedToProductTypes:(NSArray *)t
	replyWhenDone:(void (^)(NSError *))r;
- (void)catalogInformationWithReply:(void (^)(NSString *, NSURL *, int, BOOL, BOOL))r;
- (void)combinedStatusForUpdatesWithProductKeys:(NSArray *)k reply:(void (^)(SUUpdateStatus *, NSDictionary *))r;
- (void)productKeysToAutomaticallyInstallLaterWithReply:(void (^)(NSArray *))r;
- (void)markRampedUpdatesAsSeenWithReply:(void (^)(void))r;
- (void)setPreferenceObject:(id)o forKey:(NSString *)k reply:(void (^)(BOOL, NSError *))r;
- (void)authorizeForUpdatingWithExternalFormData:(NSData *)d additionalTransactions:(NSUInteger)t reply:(void (^)(BOOL))r;
@end

@protocol OSUpdates // com.apple.softwareupdated.OSUpdate
- (void)shouldClientScanOnLaunchForClientType:(NSUInteger)t completion:(void (^)(BOOL))r;
- (void)updateTelemetryOverridesWithMetrics:(NSDictionary *)m;
- (void)scanForMobileSoftwareUpdateDescriptorsWithOptions:(SUOSUScanOptions *)o completion:(void (^)(NSArray *, NSError *))r;
- (void)availableMobileSoftwareUpdateDescriptors:(void (^)(NSArray *))r;
- (void)ddmDescriptorToUpdateWithCompletion:(void (^)(SUMacControllerDescriptor *))r;
- (void)cacheDeletePurgeableSpaceRemovingCriticalData:(BOOL)c completion:(void (^)(NSUInteger))r;
- (void)availableExternalUpdateInfos:(void (^)(NSArray *))r;
- (void)setAvailableExternalUpdates:(NSArray *)u;
- (void)mobileSoftwareUpdateToInstallLaterWithCompletion:(void (^)(SUMacControllerDescriptor *))r;
- (void)getLaterStateWithCompletion:(void (^)(BOOL, NSUInteger, NSDate *))r;
@end

enum { SYSTEM_SETTINGS = 1 }; // client types, as the framework logs them; Safari is 6

static NSError *not_from_apple(void) { // `softwareupdate -l` prints the text
	return [NSError errorWithDomain:@"com.anathema.sustub" code:1 userInfo:[NSDictionary
		dictionaryWithObject:@"macOS updates come with Anathema. Open the Anathema app to check for updates." forKey:@"NSLocalizedDescription"]];
}

@interface Nothing : NSObject <Updates, OSUpdates> {
@public
	Protocol *calls;
}
@end
@implementation Nothing
- (BOOL)listener:(NSXPCListener *)l shouldAcceptNewConnection:(NSXPCConnection *)c {
	[c setExportedInterface:[NSXPCInterface interfaceWithProtocol:calls]];
	[c setExportedObject:self];
	[c resume];
	return 1;
}

- (void)availableUpdatesOfType:(NSInteger)t withState:(NSInteger)s filteredByState:(NSUInteger)f filterDeferred:(BOOL)d
	filterDuplicates:(BOOL)u reply:(void (^)(NSArray *, NSArray *, BOOL))r { r([NSArray array], [NSArray array], 0); }
- (void)productsInActiveForegroundTransactions:(void (^)(NSArray *))r { r([NSArray array]); }
- (void)progressForRefreshOfAvailableUpdatesWithReply:(void (^)(double))r { r(1.0); } // done
- (void)refreshAvailableUpdates:(BOOL)force preferredLocalizations:(NSArray *)l limitedToProductTypes:(NSArray *)t
	replyWhenDone:(void (^)(NSError *))r { r(not_from_apple()); }
- (void)catalogInformationWithReply:(void (^)(NSString *, NSURL *, int, BOOL, BOOL))r { r(nil, nil, 0, 0, 0); }
- (void)combinedStatusForUpdatesWithProductKeys:(NSArray *)k reply:(void (^)(SUUpdateStatus *, NSDictionary *))r { r(nil, nil); }
- (void)productKeysToAutomaticallyInstallLaterWithReply:(void (^)(NSArray *))r { r([NSArray array]); }
- (void)markRampedUpdatesAsSeenWithReply:(void (^)(void))r { r(); }
- (void)setPreferenceObject:(id)o forKey:(NSString *)k reply:(void (^)(BOOL, NSError *))r { r(0, nil); } // not saved: the settings stay off
- (void)authorizeForUpdatingWithExternalFormData:(NSData *)d additionalTransactions:(NSUInteger)t reply:(void (^)(BOOL))r { r(0); } // never

- (void)shouldClientScanOnLaunchForClientType:(NSUInteger)t completion:(void (^)(BOOL))r { r(t == SYSTEM_SETTINGS); }
- (void)updateTelemetryOverridesWithMetrics:(NSDictionary *)m {}
- (void)scanForMobileSoftwareUpdateDescriptorsWithOptions:(SUOSUScanOptions *)o completion:(void (^)(NSArray *, NSError *))r {
	// Not at once: the page hears of a scan's end before its beginning then, and stays at "Checking for updates".
	dispatch_after(dispatch_time(0, 3000000000), dispatch_get_global_queue(0, 0), ^{ r([NSArray array], not_from_apple()); });
}
- (void)availableMobileSoftwareUpdateDescriptors:(void (^)(NSArray *))r { r([NSArray array]); }
- (void)ddmDescriptorToUpdateWithCompletion:(void (^)(SUMacControllerDescriptor *))r { r(nil); }
- (void)cacheDeletePurgeableSpaceRemovingCriticalData:(BOOL)c completion:(void (^)(NSUInteger))r { r(0); }
- (void)availableExternalUpdateInfos:(void (^)(NSArray *))r { r([NSArray array]); }
- (void)setAvailableExternalUpdates:(NSArray *)u {}
- (void)mobileSoftwareUpdateToInstallLaterWithCompletion:(void (^)(SUMacControllerDescriptor *))r { r(nil); }
- (void)getLaterStateWithCompletion:(void (^)(BOOL, NSUInteger, NSDate *))r { r(0, 0, nil); }
@end

static void hold(NSString *name, Protocol *calls) {
	Nothing *n = [[Nothing alloc] init];
	n->calls = calls;
	NSXPCListener *l = [[NSXPCListener alloc] initWithMachServiceName:name]; // both are kept for good
	[l setDelegate:n];
	[l resume];
}

int main(void) {
	hold(@"com.apple.softwareupdated", @protocol(Updates));
	hold(@"com.apple.softwareupdated.OSUpdate", @protocol(OSUpdates));
	dispatch_main();
}
