#pragma once

#include <CoreFoundation/CoreFoundation.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

enum FlcMacResult {
    FLC_OK,
    FLC_MISSING,
    FLC_CONFLICT,
    FLC_DENIED,
    FLC_UNSUPPORTED,
    FLC_INVALID,
    FLC_UNAVAILABLE,
    FLC_SIGNATURE_INVALID,
};

enum FlcMacProtocol { FLC_PROXIES, FLC_DNS };
enum FlcMacRegistration { FLC_NOT_REGISTERED, FLC_ENABLED, FLC_REQUIRES_APPROVAL, FLC_NOT_FOUND };
enum FlcMacEvent { FLC_NETWORK_CHANGED, FLC_WILL_SLEEP, FLC_DID_WAKE };
typedef void (*FlcMacCallback)(void *context, uint32_t event);

CFStringRef flc_mac_primary_ipv4_key(void);
CFStringRef flc_mac_primary_ipv6_key(void);
int32_t flc_mac_copy_active_services(CFDataRef *result);
int32_t flc_mac_copy_network_config(const char *service_id, int32_t protocol, CFDataRef *result);
int32_t flc_mac_network_write_access(void);
int32_t flc_mac_replace_network_config(const char *service_id, int32_t protocol,
                                      const uint8_t *expected, size_t expected_len,
                                      const uint8_t *replacement, size_t replacement_len,
                                      bool *activation_pending);

int32_t flc_mac_registration_status(const char *daemon_plist, int32_t *status);
int32_t flc_mac_set_registered(const char *daemon_plist, bool enabled, int32_t *status);
int32_t flc_mac_open_login_items(void);

void *flc_mac_observe(FlcMacCallback callback, void *context);
void flc_mac_stop_observing(void *observer);
void *flc_mac_menu_bar_item(FlcMacCallback callback, void *context);
bool flc_mac_update_menu_bar_item(void *item, const char *title, const uint8_t *entries, size_t entries_len);
void flc_mac_remove_menu_bar_item(void *item);
