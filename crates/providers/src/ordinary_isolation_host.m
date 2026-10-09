/* Read-only SDK observations. No VM/config/device object or launch API is used.
 * Values describe this current process, not a provider or a future signed app. */
#import <Foundation/Foundation.h>
#import <Security/SecTask.h>
#import <Virtualization/VZVirtualMachine.h>
#include <stdint.h>

struct cs_isolation_host_facts {
    uint32_t support;            /* 0 unknown, 1 supported, 2 no, 3 API absent */
    uint32_t entitlement_query;  /* 0 not queried, 1 no API error, 2 error */
    uint32_t entitlement_value;  /* 0 absent, 1 true, 2 false, 3 wrong CF type */
};

void codeswitch_continuity_isolation_host(struct cs_isolation_host_facts *facts) {
    if (facts == NULL) return;
    *facts = (struct cs_isolation_host_facts){0};
    @autoreleasepool {
        @try {
            if (@available(macOS 11.0, *)) {
                facts->support = [VZVirtualMachine isSupported] ? 1 : 2;
            } else {
                facts->support = 3;
            }
        } @catch (NSException *exception) {
            (void)exception;
            facts->support = 0;
        }
        SecTaskRef task = NULL;
        CFTypeRef value = NULL;
        CFErrorRef error = NULL;
        @try {
            task = SecTaskCreateFromSelf(kCFAllocatorDefault);
            if (task != NULL) {
                value = SecTaskCopyValueForEntitlement(task,
                    CFSTR("com.apple.security.virtualization"), &error);
                /* NULL without CFError means absent; error is never absence. */
                facts->entitlement_query = error == NULL ? 1 : 2;
                if (value != NULL) {
                    if (CFGetTypeID(value) != CFBooleanGetTypeID()) {
                        facts->entitlement_value = 3;
                    } else {
                        facts->entitlement_value = CFBooleanGetValue((CFBooleanRef)value) ? 1 : 2;
                    }
                }
            }
        } @catch (NSException *exception) {
            (void)exception;
            facts->entitlement_query = 2;
            facts->entitlement_value = 0;
        } @finally {
            if (value != NULL) CFRelease(value);
            if (error != NULL) CFRelease(error);
            if (task != NULL) CFRelease(task);
        }
    }
}
