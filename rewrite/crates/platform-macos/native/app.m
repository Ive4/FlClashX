#import <AppKit/AppKit.h>
#import <ServiceManagement/ServiceManagement.h>
#import <SystemConfiguration/SystemConfiguration.h>
#include "bridge.h"

static SMAppService *app_service(const char *daemon_plist) API_AVAILABLE(macos(13.0)) {
    if (daemon_plist == NULL) return SMAppService.mainAppService;
    NSString *plist = [NSString stringWithUTF8String:daemon_plist];
    return plist == nil ? nil : [SMAppService daemonServiceWithPlistName:plist];
}

static int32_t registration_status(SMAppService *service, int32_t *result) API_AVAILABLE(macos(13.0)) {
    if (service == nil) return FLC_INVALID;
    switch (service.status) {
        case SMAppServiceStatusNotRegistered: *result = FLC_NOT_REGISTERED; return FLC_OK;
        case SMAppServiceStatusEnabled: *result = FLC_ENABLED; return FLC_OK;
        case SMAppServiceStatusRequiresApproval: *result = FLC_REQUIRES_APPROVAL; return FLC_OK;
        case SMAppServiceStatusNotFound: *result = FLC_NOT_FOUND; return FLC_OK;
    }
    return FLC_UNAVAILABLE;
}

int32_t flc_mac_registration_status(const char *daemon_plist, int32_t *result) {
    @autoreleasepool {
        if (@available(macOS 13.0, *)) {
            return registration_status(app_service(daemon_plist), result);
        }
        return FLC_UNSUPPORTED;
    }
}

int32_t flc_mac_set_registered(const char *daemon_plist, bool enabled, int32_t *result) {
    @autoreleasepool {
        if (@available(macOS 13.0, *)) {
            SMAppService *service = app_service(daemon_plist);
            int32_t code = registration_status(service, result);
            if (code != FLC_OK) return code;
            if (enabled && (*result == FLC_ENABLED || *result == FLC_REQUIRES_APPROVAL)) return FLC_OK;
            if (!enabled && *result == FLC_NOT_REGISTERED) return FLC_OK;

            NSError *error = nil;
            BOOL changed = enabled ? [service registerAndReturnError:&error] : [service unregisterAndReturnError:&error];
            code = registration_status(service, result);
            if (code != FLC_OK || changed) return code;
            if (enabled && (*result == FLC_ENABLED || *result == FLC_REQUIRES_APPROVAL)) return FLC_OK;
            if (!enabled && *result == FLC_NOT_REGISTERED) return FLC_OK;
            switch (error.code) {
                case kSMErrorAuthorizationFailure:
                case kSMErrorLaunchDeniedByUser: return FLC_DENIED;
                case kSMErrorInvalidPlist: return FLC_INVALID;
                case kSMErrorInvalidSignature: return FLC_SIGNATURE_INVALID;
                default: return FLC_UNAVAILABLE;
            }
        }
        return FLC_UNSUPPORTED;
    }
}

int32_t flc_mac_open_login_items(void) {
    @autoreleasepool {
        if (!NSThread.isMainThread) return FLC_INVALID;
        if (@available(macOS 13.0, *)) {
            [SMAppService openSystemSettingsLoginItems];
            return FLC_OK;
        }
        return FLC_UNSUPPORTED;
    }
}

@interface FlcMacObserver : NSObject
@property(nonatomic) FlcMacCallback callback;
@property(nonatomic) void *context;
@property(nonatomic) SCDynamicStoreRef store;
@property(nonatomic) CFRunLoopSourceRef source;
@property(nonatomic, strong) NSNotificationCenter *center;
@property(nonatomic, strong) id sleep_token;
@property(nonatomic, strong) id wake_token;
- (void)emit:(uint32_t)event;
- (void)invalidate;
@end

@implementation FlcMacObserver
- (void)emit:(uint32_t)event {
    if (_callback != NULL) _callback(_context, event);
}

- (void)invalidate {
    _callback = NULL;
    if (_source != NULL) {
        CFRunLoopSourceInvalidate(_source);
        CFRelease(_source);
        _source = NULL;
    }
    if (_store != NULL) {
        CFRelease(_store);
        _store = NULL;
    }
    if (_sleep_token != nil) [_center removeObserver:_sleep_token];
    if (_wake_token != nil) [_center removeObserver:_wake_token];
}
@end

static void network_changed(SCDynamicStoreRef store, CFArrayRef keys, void *context) {
    (void)store;
    (void)keys;
    [(__bridge FlcMacObserver *)context emit:FLC_NETWORK_CHANGED];
}

void *flc_mac_observe(FlcMacCallback callback, void *context) {
    @autoreleasepool {
        if (!NSThread.isMainThread) return NULL;
        FlcMacObserver *observer = [FlcMacObserver new];
        observer.callback = callback;
        observer.context = context;
        SCDynamicStoreContext store_context = {0, (__bridge void *)observer, NULL, NULL, NULL};
        observer.store = SCDynamicStoreCreate(NULL, CFSTR("FlClashX"), network_changed, &store_context);
        if (observer.store == NULL) return NULL;
        NSArray *keys = @[
            (__bridge NSString *)flc_mac_primary_ipv4_key(),
            (__bridge NSString *)flc_mac_primary_ipv6_key(),
            @"Setup:/Network/Global/IPv4",
            @"Setup:/Network/Global/IPv6",
        ];
        if (SCDynamicStoreSetNotificationKeys(observer.store, (__bridge CFArrayRef)keys, NULL)) {
            observer.source = SCDynamicStoreCreateRunLoopSource(NULL, observer.store, 0);
        }
        if (observer.source == NULL) {
            [observer invalidate];
            return NULL;
        }
        CFRunLoopAddSource(CFRunLoopGetMain(), observer.source, kCFRunLoopCommonModes);

        NSWorkspace *workspace = NSWorkspace.sharedWorkspace;
        observer.center = workspace.notificationCenter;
        __weak FlcMacObserver *weak_observer = observer;
        observer.sleep_token = [observer.center addObserverForName:NSWorkspaceWillSleepNotification
                                                            object:workspace queue:NSOperationQueue.mainQueue
                                                        usingBlock:^(__unused NSNotification *note) {
            [weak_observer emit:FLC_WILL_SLEEP];
        }];
        observer.wake_token = [observer.center addObserverForName:NSWorkspaceDidWakeNotification
                                                           object:workspace queue:NSOperationQueue.mainQueue
                                                       usingBlock:^(__unused NSNotification *note) {
            [weak_observer emit:FLC_DID_WAKE];
        }];
        return (__bridge_retained void *)observer;
    }
}

void flc_mac_stop_observing(void *handle) {
    @autoreleasepool {
        FlcMacObserver *observer = (__bridge_transfer FlcMacObserver *)handle;
        [observer invalidate];
    }
}

@interface FlcMacMenu : NSObject
@property(nonatomic, strong) NSStatusItem *item;
@property(nonatomic) FlcMacCallback callback;
@property(nonatomic) void *context;
- (void)sendAction:(NSMenuItem *)sender;
@end

@implementation FlcMacMenu
- (void)sendAction:(NSMenuItem *)sender {
    if (_callback != NULL) _callback(_context, [sender.representedObject unsignedIntValue]);
}
@end

void *flc_mac_menu_bar_item(FlcMacCallback callback, void *context) {
    @autoreleasepool {
        if (!NSThread.isMainThread) return NULL;
        FlcMacMenu *menu = [FlcMacMenu new];
        menu.item = [NSStatusBar.systemStatusBar statusItemWithLength:NSVariableStatusItemLength];
        if (menu.item.button == nil) {
            if (menu.item != nil) [NSStatusBar.systemStatusBar removeStatusItem:menu.item];
            return NULL;
        }
        menu.callback = callback;
        menu.context = context;
        return (__bridge_retained void *)menu;
    }
}

bool flc_mac_update_menu_bar_item(void *handle, const char *title, const uint8_t *entries_bytes, size_t entries_len) {
    @autoreleasepool {
        FlcMacMenu *owner = (__bridge FlcMacMenu *)handle;
        NSData *data = [NSData dataWithBytes:entries_bytes length:entries_len];
        NSArray *entries = [NSPropertyListSerialization propertyListWithData:data options:NSPropertyListImmutable
                                                                       format:NULL error:NULL];
        NSString *label = [NSString stringWithUTF8String:title];
        if (![entries isKindOfClass:NSArray.class] || label == nil || owner.item.button == nil) return false;
        NSMenu *menu = [NSMenu new];
        menu.autoenablesItems = NO;
        for (NSDictionary *entry in entries) {
            NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:entry[@"label"] action:@selector(sendAction:)
                                                  keyEquivalent:@""];
            item.representedObject = entry[@"id"];
            item.target = owner;
            item.enabled = [entry[@"enabled"] boolValue];
            [menu addItem:item];
        }
        owner.item.button.title = label;
        owner.item.menu = menu;
        return true;
    }
}

void flc_mac_remove_menu_bar_item(void *handle) {
    @autoreleasepool {
        FlcMacMenu *owner = (__bridge_transfer FlcMacMenu *)handle;
        owner.callback = NULL;
        owner.item.menu = nil;
        [NSStatusBar.systemStatusBar removeStatusItem:owner.item];
    }
}
