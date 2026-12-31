// The foreground application owns the local-network request. Observe only
// Bonjour state, never service names, addresses or endpoints. An advertised
// source is still selected and opened exclusively by the NDI helper.
#import <Foundation/Foundation.h>
#import <Network/Network.h>
#import <dns_sd.h>

@interface VCNDIAccess : NSObject
@property(nonatomic, strong) nw_browser_t browser;
@property(atomic) int status;
@end
@implementation VCNDIAccess
@end

// The Rust supervisor holds the opaque object until discovery ends. No
// callback references Rust memory; late cancellation is safe under ARC.
void *vc_ndi_access_start(void) {
    @autoreleasepool {
        if (@available(macOS 15.0, *)) {
            nw_browse_descriptor_t description =
                nw_browse_descriptor_create_bonjour_service("_ndi._tcp", "local.");
            if (!description) return NULL;
            nw_browser_t browser = nw_browser_create(description, NULL);
            if (!browser) return NULL;
            VCNDIAccess *request = [VCNDIAccess new];
            request.browser = browser;
            __weak VCNDIAccess *owner = request;
            nw_browser_set_queue(browser, dispatch_queue_create("io.voidcast.ndi.privacy", NULL));
            nw_browser_set_state_changed_handler(browser, ^(nw_browser_state_t state, nw_error_t error) {
                if (state == nw_browser_state_ready) {
                    owner.status = 1;
                } else if (state == nw_browser_state_waiting || state == nw_browser_state_failed) {
                    BOOL policy = error && nw_error_get_error_domain(error) == nw_error_domain_dns
                                  && nw_error_get_error_code(error) == kDNSServiceErr_PolicyDenied;
                    owner.status = policy ? 2 : 3;
                }
            });
            nw_browser_set_browse_results_changed_handler(browser,
                ^(nw_browse_result_t previous, nw_browse_result_t current, bool complete) {
                    // No second directory, no access to any endpoints.
                    (void)previous;
                    (void)current;
                    (void)complete;
                });
            nw_browser_start(browser);
            return (__bridge_retained void *)request;
        }
        return NULL;
    }
}

int vc_ndi_access_status(void *request) {
    return ((__bridge VCNDIAccess *)request).status;
}

void vc_ndi_access_cancel(void *request) {
    @autoreleasepool {
        VCNDIAccess *owner = (__bridge_transfer VCNDIAccess *)request;
        nw_browser_cancel(owner.browser);
    }
}
