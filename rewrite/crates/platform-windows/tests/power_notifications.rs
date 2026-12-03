#![cfg(windows)]

use flclash_platform_windows::PowerNotifications;

#[test]
fn releases_the_native_subscription_on_drop() {
    let subscription = PowerNotifications::register(|_| {}).unwrap();
    drop(subscription);
    let _replacement = PowerNotifications::register(|_| {}).unwrap();
}
