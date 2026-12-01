#import <Foundation/Foundation.h>
#import <SystemConfiguration/SystemConfiguration.h>
#include "bridge.h"

static int32_t preference_error(int error) {
    switch (error) {
        case kSCStatusAccessError: return FLC_DENIED;
        case kSCStatusInvalidArgument: return FLC_INVALID;
        case kSCStatusStale: return FLC_CONFLICT;
        default: return FLC_UNAVAILABLE;
    }
}

CFStringRef flc_mac_primary_ipv4_key(void) {
    return CFSTR("State:/Network/Global/IPv4");
}

CFStringRef flc_mac_primary_ipv6_key(void) {
    return CFSTR("State:/Network/Global/IPv6");
}

static int32_t copy_plist(id value, CFDataRef *result) {
    NSData *data = [NSPropertyListSerialization dataWithPropertyList:value
                                                              format:NSPropertyListBinaryFormat_v1_0
                                                             options:0 error:NULL];
    if (data == nil) return FLC_INVALID;
    *result = (__bridge_retained CFDataRef)data;
    return FLC_OK;
}

int32_t flc_mac_copy_active_services(CFDataRef *result) {
    @autoreleasepool {
        SCDynamicStoreRef store = SCDynamicStoreCreate(NULL, CFSTR("FlClashX"), NULL, NULL);
        if (store == NULL) return preference_error(SCError());
        NSArray<NSString *> *keys = @[
            (__bridge NSString *)flc_mac_primary_ipv4_key(),
            (__bridge NSString *)flc_mac_primary_ipv6_key(),
        ];
        NSDictionary *state = CFBridgingRelease(SCDynamicStoreCopyMultiple(store, (__bridge CFArrayRef)keys, NULL));
        CFRelease(store);
        if (state == nil) return preference_error(SCError());

        SCPreferencesRef prefs = SCPreferencesCreate(NULL, CFSTR("FlClashX"), NULL);
        if (prefs == NULL) return preference_error(SCError());
        NSMutableArray<NSString *> *active = [NSMutableArray array];
        for (NSString *key in keys) {
            id entry = state[key];
            if (![entry isKindOfClass:NSDictionary.class]) continue;
            NSString *service_id = entry[(__bridge NSString *)kSCDynamicStorePropNetPrimaryService];
            if (![service_id isKindOfClass:NSString.class] || service_id.length == 0 || [active containsObject:service_id]) continue;
            SCNetworkServiceRef service = SCNetworkServiceCopy(prefs, (__bridge CFStringRef)service_id);
            if (service == NULL) {
                int error = SCError();
                if (error == kSCStatusNoKey) continue;
                CFRelease(prefs);
                return preference_error(error);
            }
            if (SCNetworkServiceGetEnabled(service)) [active addObject:service_id];
            CFRelease(service);
        }
        CFRelease(prefs);
        return copy_plist(active, result);
    }
}

static int32_t copy_protocol(SCPreferencesRef prefs, const char *id_bytes, int32_t protocol_type,
                             SCNetworkProtocolRef *result) {
    NSString *service_id = [NSString stringWithUTF8String:id_bytes];
    if (service_id == nil || service_id.length == 0) return FLC_INVALID;
    CFStringRef type = NULL;
    switch (protocol_type) {
        case FLC_PROXIES: type = kSCNetworkProtocolTypeProxies; break;
        case FLC_DNS: type = kSCNetworkProtocolTypeDNS; break;
        default: return FLC_INVALID;
    }
    SCNetworkServiceRef service = SCNetworkServiceCopy(prefs, (__bridge CFStringRef)service_id);
    if (service == NULL) {
        int error = SCError();
        return error == kSCStatusNoKey ? FLC_MISSING : preference_error(error);
    }
    *result = SCNetworkServiceCopyProtocol(service, type);
    int error = SCError();
    CFRelease(service);
    if (*result != NULL) return FLC_OK;
    return error == kSCStatusNoKey ? FLC_MISSING : preference_error(error);
}

static NSDictionary *protocol_config(SCNetworkProtocolRef protocol) {
    return (__bridge NSDictionary *)SCNetworkProtocolGetConfiguration(protocol) ?: @{};
}

int32_t flc_mac_copy_network_config(const char *service_id, int32_t protocol_type, CFDataRef *result) {
    @autoreleasepool {
        SCPreferencesRef prefs = SCPreferencesCreate(NULL, CFSTR("FlClashX"), NULL);
        if (prefs == NULL) return preference_error(SCError());
        SCNetworkProtocolRef protocol = NULL;
        int32_t status = copy_protocol(prefs, service_id, protocol_type, &protocol);
        if (status == FLC_OK) {
            status = copy_plist(protocol_config(protocol), result);
            CFRelease(protocol);
        }
        CFRelease(prefs);
        return status;
    }
}

static NSDictionary *decode_dictionary(const uint8_t *bytes, size_t length) {
    NSData *data = [NSData dataWithBytes:bytes length:length];
    id decoded = [NSPropertyListSerialization propertyListWithData:data options:NSPropertyListImmutable
                                                            format:NULL error:NULL];
    return [decoded isKindOfClass:NSDictionary.class] ? decoded : nil;
}

int32_t flc_mac_network_write_access(void) {
    SCPreferencesRef prefs = SCPreferencesCreate(NULL, CFSTR("FlClashX"), NULL);
    if (prefs == NULL) return preference_error(SCError());
    int32_t status = FLC_OK;
    if (SCPreferencesLock(prefs, false)) {
        SCPreferencesUnlock(prefs);
    } else {
        status = preference_error(SCError());
    }
    CFRelease(prefs);
    return status;
}

static int32_t replace_config(SCPreferencesRef prefs, SCNetworkProtocolRef protocol,
                              NSDictionary *expected, NSDictionary *replacement, bool *activation_pending) {
    if (![protocol_config(protocol) isEqualToDictionary:expected]) return FLC_CONFLICT;
    if (![expected isEqualToDictionary:replacement]) {
        if (!SCNetworkProtocolSetConfiguration(protocol, (__bridge CFDictionaryRef)replacement)) {
            return preference_error(SCError());
        }
        if (!SCPreferencesCommitChanges(prefs)) {
            int32_t status = preference_error(SCError());
            *activation_pending = status == FLC_UNAVAILABLE;
            return status;
        }
    }
    if (!SCPreferencesApplyChanges(prefs)) {
        *activation_pending = true;
        return preference_error(SCError());
    }
    return FLC_OK;
}

int32_t flc_mac_replace_network_config(const char *service_id, int32_t protocol_type,
                                      const uint8_t *expected_bytes, size_t expected_len,
                                      const uint8_t *replacement_bytes, size_t replacement_len,
                                      bool *activation_pending) {
    @autoreleasepool {
        *activation_pending = false;
        NSDictionary *expected = decode_dictionary(expected_bytes, expected_len);
        NSDictionary *replacement = decode_dictionary(replacement_bytes, replacement_len);
        if (expected == nil || replacement == nil) return FLC_INVALID;
        SCPreferencesRef prefs = SCPreferencesCreate(NULL, CFSTR("FlClashX"), NULL);
        if (prefs == NULL) return preference_error(SCError());
        if (!SCPreferencesLock(prefs, false)) {
            int32_t status = preference_error(SCError());
            CFRelease(prefs);
            return status;
        }

        SCNetworkProtocolRef protocol = NULL;
        int32_t status = copy_protocol(prefs, service_id, protocol_type, &protocol);
        if (status == FLC_OK) {
            status = replace_config(prefs, protocol, expected, replacement, activation_pending);
            CFRelease(protocol);
        }
        SCPreferencesUnlock(prefs);
        CFRelease(prefs);
        return status;
    }
}
