// On some macOS versions Finder exposes the content and window through AX
// but omits AXDocument. Read only the target URL of that exact Finder window.
#import <Cocoa/Cocoa.h>
#import <ApplicationServices/ApplicationServices.h>
#import <CoreServices/CoreServices.h>

typedef NSAppleEventDescriptor Descriptor;

// Run off the main thread, separately from the time-limited drop operation.
void tetituts_request_finder_read(void) {
    @autoreleasepool {
        Descriptor *finder = [Descriptor descriptorWithBundleIdentifier:@"com.apple.finder"];
        if (finder && AEDeterminePermissionToAutomateTarget(finder.aeDesc,
                kAECoreSuite, kAEGetData, false) == errAEEventWouldRequireUserConsent) {
            AEDeterminePermissionToAutomateTarget(finder.aeDesc, kAECoreSuite, kAEGetData, true);
        }
    }
}

static bool readGeometry(AXUIElementRef window, CFStringRef name, AXValueType type, void *out) {
    CFTypeRef value = NULL;
    if (AXUIElementCopyAttributeValue(window, name, &value) != kAXErrorSuccess || !value)
        return false;
    bool ok = CFGetTypeID(value) == AXValueGetTypeID() &&
              AXValueGetValue((AXValueRef)value, type, out);
    CFRelease(value);
    return ok;
}

static CGWindowID exactWindow(AXUIElementRef window, pid_t pid) {
    CGRect frame;
    if (!readGeometry(window, kAXPositionAttribute, kAXValueCGPointType, &frame.origin) ||
        !readGeometry(window, kAXSizeAttribute, kAXValueCGSizeType, &frame.size) ||
        CGRectIsEmpty(frame)) return 0;
    NSArray *windows = CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
    CGWindowID match = 0;
    for (NSDictionary *entry in windows) {
        if ([entry[(id)kCGWindowOwnerPID] intValue] != pid ||
            [entry[(id)kCGWindowLayer] intValue] != 0) continue;
        CGRect bounds;
        NSDictionary *dict = entry[(id)kCGWindowBounds];
        if (!dict || !CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)dict, &bounds)
            || !CGRectEqualToRect(bounds, frame)) continue;
        if (match) return 0;
        match = [entry[(id)kCGWindowNumber] unsignedIntValue];
        if (!match || match > INT32_MAX) return 0;
    }
    return match;
}

static Descriptor *specifier(DescType cls, Descriptor *container, DescType form, Descriptor *key) {
    if (!container || !key) return nil;
    Descriptor *record = [Descriptor recordDescriptor];
    [record setDescriptor:[Descriptor descriptorWithTypeCode:cls] forKeyword:keyAEDesiredClass];
    [record setDescriptor:container forKeyword:keyAEContainer];
    [record setDescriptor:[Descriptor descriptorWithEnumCode:form] forKeyword:keyAEKeyForm];
    [record setDescriptor:key forKeyword:keyAEKeyData];
    return [record coerceToDescriptorType:typeObjectSpecifier];
}

static NSString *folderURL(Descriptor *finder, CGWindowID number) {
    Descriptor *win = specifier('brow', [Descriptor nullDescriptor], formUniqueID,
                                [Descriptor descriptorWithInt32:(int32_t)number]);
    Descriptor *folder = specifier(cProperty, win, formPropertyID,
                                   [Descriptor descriptorWithTypeCode:'fvtg']);
    Descriptor *url = specifier(cProperty, folder, formPropertyID,
                                [Descriptor descriptorWithTypeCode:'pURL']);
    if (!url) return nil;
    Descriptor *request = [Descriptor appleEventWithEventClass:kAECoreSuite eventID:kAEGetData
        targetDescriptor:finder returnID:kAutoGenerateReturnID transactionID:kAnyTransactionID];
    if (!request) return nil;
    [request setParamDescriptor:url forKeyword:keyDirectObject];
    AppleEvent reply = {typeNull, NULL};
    if (AESendMessage(request.aeDesc, &reply, kAEWaitReply | kAENeverInteract, 36) != noErr) {
        AEDisposeDesc(&reply);
        return nil;
    }
    Descriptor *answer = [[Descriptor alloc] initWithAEDescNoCopy:&reply];
    if ([[answer paramDescriptorForKeyword:keyErrorNumber] int32Value]) return nil;
    NSString *value = [[answer paramDescriptorForKeyword:keyDirectObject] stringValue];
    return [value hasPrefix:@"file:"] ? value : nil;
}

// Returned string has +1 ownership. The Rust caller validates local
// directories and checks the same hit again after this function returns.
CFStringRef tetituts_copy_finder_url(AXUIElementRef window) {
    @autoreleasepool {
        pid_t pid = 0;
        if (!window || AXUIElementGetPid(window, &pid) != kAXErrorSuccess || pid <= 0) return NULL;
        NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
        if (![app.bundleIdentifier isEqualToString:@"com.apple.finder"]) return NULL;
        CGWindowID number = exactWindow(window, pid);
        if (!number) return NULL;
        Descriptor *finder = [Descriptor descriptorWithProcessIdentifier:pid];
        if (!finder || AEDeterminePermissionToAutomateTarget(finder.aeDesc,
                kAECoreSuite, kAEGetData, false) != noErr) return NULL;
        NSString *first = folderURL(finder, number);
        if (!first || exactWindow(window, pid) != number ||
            ![first isEqualToString:folderURL(finder, number)]) return NULL;
        return CFBridgingRetain(first);
    }
}
